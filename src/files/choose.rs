//! The file window as the open and save window of other apps: one request on
//! the standard input, one answer on the standard output.
use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::{self, Key, Modifiers};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, PropMode,
};
use x11rb::wrapper::ConnectionExt as _;

use super::model::{Sort, Tab};
use super::{ADDRESS_ID, Action, Browser, FILTER_ID};
use crate::catalog::{Entry, Kind};
use crate::choose::{self, Answer, Folder, Kinds, Mode, Request};
use crate::file_ops::file_uri;

/// The answer and the folder it was given from.
type Slot = Arc<Mutex<Option<(Answer, PathBuf)>>>;

/// What a look at the disk said about saving.
#[derive(Debug, PartialEq)]
pub(super) enum Verdict {
    Done(Vec<PathBuf>),
    Replace(String, Vec<PathBuf>),
    Enter(PathBuf),
    No(&'static str),
}

const NOT_WRITABLE: &str = "This folder cannot be written to.";

pub(super) struct Choosing {
    context: egui::Context,
    pub(super) request: Request,
    pub(super) title: String,
    pub(super) accept: String,
    kinds: Kinds,
    pub(super) kind: usize,
    pub(super) name: String,
    /// A name as shown and the bytes it stands for.
    given: Option<(String, OsString)>,
    pub(super) values: Vec<String>,
    /// The folder that was looked at, and what was found.
    pub(super) folder: Option<(PathBuf, Option<Folder>)>,
    looking: Option<Receiver<Folder>>,
    checking: Option<Receiver<Verdict>>,
    pub(super) question: Option<(String, Vec<PathBuf>)>,
    pub(super) message: Option<&'static str>,
    pub(super) focus_name: bool,
    /// Whether a dialog or a list was open when this frame began.
    covered: bool,
    answer: Slot,
    done: bool,
}

impl Choosing {
    fn new(context: egui::Context, request: Request, kinds: Kinds, answer: Slot) -> Self {
        let usual = match (request.mode, request.folder) {
            (Mode::Open, false) => "Open",
            (Mode::Open, true) => "Choose",
            _ => "Save",
        };
        let mut accept = choose::label(&request.accept);
        if accept.is_empty() {
            accept = usual.into();
        }
        let mut title = choose::clean(&request.title, 120);
        if title.is_empty() {
            title = accept.clone();
        }
        let given = Request::path(&request.current_file)
            .and_then(|file| file.file_name().map(ToOwned::to_owned))
            .map(|name| (crate::native::shown(&name), name));
        let name = given.as_ref().map_or_else(
            || {
                let asked = request.current_name.chars();
                asked.filter(|c| !c.is_control()).take(1024).collect()
            },
            |(shown, _)| shown.clone(),
        );
        Self {
            context,
            values: request
                .choices
                .iter()
                .map(|one| one.value.clone())
                .collect(),
            kind: request.filter,
            focus_name: request.mode == Mode::Save,
            request,
            title,
            accept,
            kinds,
            name,
            given,
            folder: None,
            looking: None,
            checking: None,
            question: None,
            message: None,
            covered: false,
            answer,
            done: false,
        }
    }

    pub(super) fn asking(&self) -> bool {
        self.question.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.checking.is_some()
    }

    /// Saving into a folder that is known to refuse it.
    pub(super) fn refused(&self) -> Option<&'static str> {
        let folder = self.folder.as_ref()?.1?;
        (self.request.mode != Mode::Open && !folder.writable).then_some(NOT_WRITABLE)
    }

    /// Takes away the files that the chosen kind does not fit. Folders stay.
    pub(super) fn hide_unfit(&self, tab: &mut Tab) {
        let Some(listing) = &mut tab.listing else {
            return;
        };
        listing.rows.retain(|row| {
            row.entry.kind == Kind::Folder
                || !self.request.folder && self.kinds.shows(self.kind, &row.entry.label)
        });
    }

    /// The typed name as bytes. An unchanged one keeps the exact bytes.
    fn typed(&self) -> Vec<u8> {
        match &self.given {
            Some((shown, real)) if *shown == self.name => real.as_bytes().to_vec(),
            _ => self.name.clone().into_bytes(),
        }
    }

    fn finish(&mut self, paths: &[PathBuf], folder: PathBuf) {
        let request = &self.request;
        let chosen = request.choices.iter().zip(&self.values);
        let answer = Answer {
            uris: paths.iter().map(|path| file_uri(path)).collect(),
            filter: (!request.filters.is_empty()).then_some(self.kind),
            choices: chosen
                .map(|(choice, value)| (choice.id.clone(), value.clone()))
                .collect(),
        };
        *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some((answer, folder));
        self.close();
    }

    fn close(&mut self) {
        self.done = true;
        self.context.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// Whether one name can be saved into `folder`.
fn judge_save(folder: &Path, name: &[u8]) -> Verdict {
    let found = choose::look(folder);
    if let Err(reason) = choose::check_name(name, found.name_max) {
        return Verdict::No(reason);
    }
    let path = folder.join(OsString::from_vec(name.to_vec()));
    match std::fs::metadata(&path) {
        Ok(data) if data.is_dir() => Verdict::Enter(path),
        _ if !found.writable => Verdict::No(NOT_WRITABLE),
        // A link that leads nowhere is replaced too.
        _ if path.symlink_metadata().is_ok() => {
            let shown = crate::native::shown(path.file_name().unwrap_or_default());
            let text = choose::clean(&shown, 120);
            Verdict::Replace(format!("Replace “{text}”?"), vec![path])
        }
        _ => Verdict::Done(vec![path]),
    }
}

/// Whether all these names can be saved into `folder`.
fn judge_into(folder: &Path, names: &[OsString]) -> Verdict {
    let found = choose::look(folder);
    if !found.writable {
        return Verdict::No(NOT_WRITABLE);
    }
    let mut taken = 0;
    let mut paths = Vec::new();
    for name in names {
        if let Err(reason) = choose::check_name(name.as_bytes(), found.name_max) {
            return Verdict::No(reason);
        }
        let path = folder.join(name);
        if path.is_dir() {
            return Verdict::No("A folder already has the name of one of the files.");
        }
        taken += usize::from(path.symlink_metadata().is_ok());
        paths.push(path);
    }
    match taken {
        0 => Verdict::Done(paths),
        1 => Verdict::Replace("Replace 1 file that is already there?".into(), paths),
        more => Verdict::Replace(
            format!("Replace {more} files that are already there?"),
            paths,
        ),
    }
}

/// Runs work on a thread of its own and wakes the window when it is done.
fn aside<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> Receiver<T> {
    let (sender, result) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = sender.send(work());
        ctx.request_repaint();
    });
    result
}

fn arrived<T>(waiting: &mut Option<Receiver<T>>) -> Option<T> {
    let result = waiting.as_ref()?.try_recv();
    if !matches!(result, Err(TryRecvError::Empty)) {
        *waiting = None;
    }
    result.ok()
}

impl Browser {
    /// The selected entries, in the order of the list.
    pub(super) fn selected(&self) -> Vec<Entry> {
        let tab = self.tab();
        let rows = tab.listing.iter().flat_map(|listing| &listing.rows);
        rows.filter(|row| tab.selection.contains(&row.entry.path))
            .map(|row| row.entry.clone())
            .collect()
    }

    /// What a click keeps of the keys for several items, and the name that a
    /// clicked file gives.
    pub(super) fn choose_select(&mut self, path: &Path, ctrl: bool, shift: bool) -> (bool, bool) {
        let entry = self.tab().listing.as_ref().and_then(|listing| {
            let rows = listing.rows.iter();
            rows.map(|row| &row.entry)
                .find(|entry| entry.path == path && entry.kind != Kind::Folder)
                .cloned()
        });
        let Some(choose) = &mut self.choosing else {
            return (ctrl, shift);
        };
        if choose.request.mode == Mode::Save
            && let Some(entry) = entry
            && let Some(name) = entry.path.file_name()
        {
            choose.name = entry.label.clone();
            choose.given = Some((entry.label, name.to_owned()));
            choose.message = None;
        }
        let several = choose.request.multiple;
        (ctrl && several, shift && several)
    }

    /// A file was opened: a double click or Enter.
    pub(super) fn choose_file(&mut self, entry: Entry) {
        let Some(mode) = self.choosing.as_ref().map(|choose| choose.request.mode) else {
            return;
        };
        match mode {
            Mode::Open => {
                if !self.tab().selection.contains(&entry.path) {
                    self.select_path(entry.path, false, false);
                }
            }
            Mode::Save => {
                self.choose_select(&entry.path, false, false);
            }
            Mode::SaveInto => return,
        }
        self.confirm();
    }

    /// The button of the answer.
    pub(super) fn confirm(&mut self) {
        let selected = self.selected();
        let here = self.tab().path.clone();
        let Some(choose) = &mut self.choosing else {
            return;
        };
        let ctx = choose.context.clone();
        if choose.done || choose.busy() || choose.asking() {
            return;
        }
        choose.message = None;
        let folders: Vec<PathBuf> = selected
            .iter()
            .filter(|entry| entry.kind == Kind::Folder)
            .map(|entry| entry.path.clone())
            .collect();
        match choose.request.mode {
            Mode::Open if choose.request.folder => {
                let paths = if folders.is_empty() {
                    vec![here.clone()]
                } else {
                    folders
                };
                choose.finish(&paths, here);
            }
            Mode::Open => {
                let files: Vec<PathBuf> = selected
                    .into_iter()
                    .filter(|entry| entry.kind != Kind::Folder)
                    .map(|entry| entry.path)
                    .collect();
                if !files.is_empty() {
                    choose.finish(&files, here);
                } else if let [folder] = folders.as_slice() {
                    let folder = folder.clone();
                    self.tab_mut().navigate(folder);
                } else {
                    choose.message = Some("Choose a file.");
                }
            }
            Mode::Save => {
                let name = choose.typed();
                choose.checking = Some(aside(&ctx, move || judge_save(&here, &name)));
            }
            Mode::SaveInto => {
                let folder = folders.into_iter().next().unwrap_or(here);
                let names = choose.request.file_names();
                choose.checking = Some(aside(&ctx, move || judge_into(&folder, &names)));
            }
        }
    }

    pub(super) fn cancel(&mut self) {
        if let Some(choose) = &mut self.choosing {
            choose.close();
        }
    }

    pub(super) fn replace(&mut self, yes: bool) {
        let here = self.tab().path.clone();
        let Some(choose) = &mut self.choosing else {
            return;
        };
        if let Some((_, paths)) = choose.question.take()
            && yes
        {
            choose.finish(&paths, here);
        }
    }

    /// Takes what the other threads found, and looks at a new folder.
    pub(super) fn choose_poll(&mut self, ctx: &egui::Context) {
        let here = self.tab().path.clone();
        let Some(choose) = &mut self.choosing else {
            return;
        };
        choose.covered = choose.question.is_some() || egui::Popup::is_any_open(ctx);
        if choose.folder.as_ref().is_none_or(|(path, _)| *path != here) {
            let path = here.clone();
            choose.folder = Some((here.clone(), None));
            choose.message = None;
            choose.looking = Some(aside(ctx, move || choose::look(&path)));
        }
        if let Some(found) = arrived(&mut choose.looking)
            && let Some((_, folder)) = &mut choose.folder
        {
            *folder = Some(found);
        }
        match arrived(&mut choose.checking) {
            Some(Verdict::Done(paths)) => {
                let folder = paths.first().and_then(|path| path.parent());
                let folder = folder.map_or(here, Path::to_path_buf);
                choose.finish(&paths, folder);
            }
            Some(Verdict::Replace(text, paths)) => choose.question = Some((text, paths)),
            Some(Verdict::Enter(folder)) => self.tab_mut().navigate(folder),
            Some(Verdict::No(reason)) => choose.message = Some(reason),
            None => {}
        }
    }

    pub(super) fn choose_keys(&mut self, ctx: &egui::Context, editing_before: bool) {
        if self.quick_is_open() {
            self.quick_keys(ctx);
            return;
        }
        let Some(choose) = &self.choosing else { return };
        let (covered, done, multiple) = (choose.covered, choose.done, choose.request.multiple);
        if done || self.dialog_open() {
            return;
        }
        let press = |mods, key| {
            let pressed = ctx.input_mut(|input| input.consume_key(mods, key));
            if pressed {
                ctx.request_repaint();
            }
            pressed
        };
        // A dialog or a list that this key just closed had it first.
        if !covered && press(Modifiers::NONE, Key::Escape) {
            return self.cancel();
        }
        if editing_before || Self::text_focused(ctx) || covered {
            return;
        }
        if press(Modifiers::CTRL, Key::L) {
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new(ADDRESS_ID)));
        } else if press(Modifiers::CTRL, Key::F) {
            ctx.memory_mut(|memory| memory.request_focus(egui::Id::new(FILTER_ID)));
        } else if press(Modifiers::ALT, Key::ArrowLeft) {
            self.tab_mut().go_back();
        } else if press(Modifiers::ALT, Key::ArrowRight) {
            self.tab_mut().go_forward();
        } else if press(Modifiers::ALT, Key::ArrowUp) {
            self.up();
        } else if press(Modifiers::ALT, Key::P) {
            self.toggle_preview();
        } else if press(Modifiers::NONE, Key::F5) {
            self.tab_mut().refresh();
        } else if press(Modifiers::CTRL | Modifiers::SHIFT, Key::N) {
            self.action(Action::NewFolder);
        } else if press(Modifiers::NONE, Key::Enter) {
            match self.selected().as_slice() {
                [one] if one.kind == Kind::Folder => self.tab_mut().navigate(one.path.clone()),
                _ => self.confirm(),
            }
        } else if multiple && press(Modifiers::CTRL, Key::A) {
            let tab = self.tab_mut();
            if let Some(listing) = &tab.listing {
                let rows = listing.filtered(&tab.filter);
                tab.selection = rows.iter().map(|row| row.entry.path.clone()).collect();
            }
        } else if multiple && press(Modifiers::CTRL, Key::Space) {
            if let Some(path) = self.tab().cursor.clone() {
                self.select_path(path, true, false);
            }
        } else if press(Modifiers::NONE, Key::Space) {
            self.quick_open(ctx);
        } else {
            let mods = ctx.input(|input| input.modifiers);
            for key in [Key::ArrowUp, Key::ArrowDown, Key::Home, Key::End] {
                if !mods.alt && press(mods, key) {
                    self.step_selection(key, mods);
                    break;
                }
            }
        }
    }
}

/// Makes this window belong to the window of the app, on X11, and lets it have
/// the keys: the person has just asked for it in that app.
fn belong_to(window: isize, parent: &str) {
    let parent = parent
        .strip_prefix("x11:")
        .and_then(|id| u32::from_str_radix(id, 16).ok());
    let Ok(window) = u32::try_from(window) else {
        return;
    };
    if window != 0
        && let Err(error) = mark(window, parent.filter(|&id| id != 0))
    {
        crate::log(&format!("Belonging to the app: {error}"));
    }
}

/// Window managers give the keys to a new window of another program only when
/// it says that the person wanted it now. The time of the server is told by a
/// change to a property.
fn mark(window: u32, parent: Option<u32>) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, _) = x11rb::connect(None)?;
    let changes = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    connection.change_window_attributes(window, &changes)?;
    let name = connection.intern_atom(false, b"_NET_WM_USER_TIME")?;
    let name = name.reply()?.atom;
    let number = AtomEnum::CARDINAL;
    connection.change_property32(PropMode::APPEND, window, name, number, &[])?;
    connection.flush()?;
    let time = loop {
        if let Event::PropertyNotify(change) = connection.wait_for_event()? {
            break change.time;
        }
    };
    // Each waits for the answer: a closed connection drops what was not read.
    connection
        .change_property32(PropMode::REPLACE, window, name, number, &[time])?
        .check()?;
    if let Some(parent) = parent {
        let (name, kind) = (AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW);
        connection
            .change_property32(PropMode::REPLACE, window, name, kind, &[parent])?
            .check()?;
    }
    Ok(())
}

fn data_dirs() -> Vec<PathBuf> {
    let own = crate::native::xdg("XDG_DATA_HOME", ".local/share");
    let shared = std::env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let shared = shared.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    own.into_iter()
        .chain(std::env::split_paths(&shared))
        .collect()
}

/// Reads one request from the standard input, shows the window and writes the
/// answer to the standard output: `null` when nothing was chosen.
pub fn choose() -> Result<(), String> {
    // The one who asked is gone: so is the window.
    // SAFETY: only asks the system for a signal to this process.
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) };
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(5 << 20)
        .read_until(b'\n', &mut line)
        .map_err(|error| error.to_string())?;
    let request = Request::read(&line)?;
    let answer = Slot::default();
    show(request.clone(), answer.clone())?;
    let given = answer.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((_, folder)) = &given
        && let Some(file) = kept()
    {
        choose::remember(&file, &request.app, folder);
    }
    let text = serde_json::to_string(&given.map(|(answer, _)| answer))
        .map_err(|error| error.to_string())?;
    writeln!(std::io::stdout(), "{text}").map_err(|error| error.to_string())
}

fn kept() -> Option<PathBuf> {
    let config = crate::native::xdg("XDG_CONFIG_HOME", ".config")?;
    Some(config.join("FileWiz/choose.json"))
}

fn start_folder(request: &Request) -> PathBuf {
    let asked = Request::path(&request.current_folder).or_else(|| {
        let file = Request::path(&request.current_file)?;
        file.parent().map(Path::to_path_buf)
    });
    let places = crate::catalog::places().into_iter();
    let documents = places.filter(|place| place.label == "Documents");
    let others = documents
        .map(|place| place.path)
        .chain(crate::native::home());
    match kept() {
        Some(file) => choose::start(asked, &file, &request.app, others),
        None => asked
            .into_iter()
            .chain(others)
            .find(|folder| folder.is_dir())
            .unwrap_or_else(|| "/".into()),
    }
}

fn show(request: Request, answer: Slot) -> Result<(), String> {
    let folder = start_folder(&request);
    let kinds = Kinds::read(&request.filters, &data_dirs());
    let title = choose::clean(&request.title, 120);
    let options = eframe::NativeOptions {
        viewport: wiz_ui::frameless(egui::ViewportBuilder::default())
            .with_app_id("filewiz")
            .with_title(&title)
            .with_resizable(true)
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([750.0, 440.0])
            .with_icon(crate::art::icon()),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "FileWiz",
        options,
        Box::new(move |cc| {
            crate::configure_ui(&cc.egui_ctx, false);
            let window = crate::native::hwnd(cc);
            belong_to(window, &request.parent);
            let choosing = Choosing::new(cc.egui_ctx.clone(), request, kinds, answer);
            let mut browser = Browser::new(folder.clone(), window, &cc.egui_ctx, false)?;
            browser.tabs = vec![Tab::new(
                0,
                folder,
                browser.prefs.show_hidden,
                Sort::default(),
            )];
            browser.choosing = Some(Box::new(choosing));
            Ok(Box::new(browser))
        }),
    )
    .map_err(|error| format!("Could not show the window ({error})."))
}

#[cfg(test)]
#[path = "choose_tests.rs"]
mod tests;
