//! The viewer: a window of its own for one picture or PDF, and the arrows to
//! the others of its folder. It reads with what quick look reads with, and
//! `viewer_draw` draws it.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use eframe::egui::{self, Context, Key, Modifiers, Vec2, ViewportCommand, vec2};

use super::model::{self, Event, Listing, Request, Sort};
use super::quick_load::{Found, Shelf, Wish, classify};
use super::viewer_math::{Item, ZOOM_STEP, counts, place, step, title};
use super::{preferences, watch};
use crate::catalog::{Entry, Kind};
use crate::file_ops::Operation;

/// The longest side that is kept of a picture, if the screen's card takes it.
const DETAIL: usize = 4096;
/// How far a key moves a picture that is larger than the window.
const PAN: f32 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Command {
    Step(isize),
    Page(isize),
    Pan(Vec2),
    Zoom(f32),
    Fit,
    Real,
    Turn(u8),
    Full,
    Back,
    Folder,
    Open,
    Trash,
}

/// A key with Shift or Ctrl comes before the same key alone, which would
/// otherwise take it.
const KEYS: [(Modifiers, Key, Command); 27] = [
    (Modifiers::SHIFT, Key::Space, Command::Step(-1)),
    (Modifiers::SHIFT, Key::R, Command::Turn(3)),
    (
        Modifiers::CTRL,
        Key::ArrowLeft,
        Command::Pan(vec2(PAN, 0.0)),
    ),
    (
        Modifiers::CTRL,
        Key::ArrowRight,
        Command::Pan(vec2(-PAN, 0.0)),
    ),
    (Modifiers::CTRL, Key::E, Command::Folder),
    (Modifiers::CTRL, Key::Num0, Command::Fit),
    (Modifiers::CTRL, Key::Plus, Command::Zoom(ZOOM_STEP)),
    (Modifiers::CTRL, Key::Equals, Command::Zoom(ZOOM_STEP)),
    (Modifiers::CTRL, Key::Minus, Command::Zoom(1.0 / ZOOM_STEP)),
    (Modifiers::NONE, Key::Plus, Command::Zoom(ZOOM_STEP)),
    (Modifiers::NONE, Key::Equals, Command::Zoom(ZOOM_STEP)),
    (Modifiers::NONE, Key::Minus, Command::Zoom(1.0 / ZOOM_STEP)),
    (Modifiers::NONE, Key::Num0, Command::Fit),
    (Modifiers::NONE, Key::Num1, Command::Real),
    (Modifiers::NONE, Key::ArrowLeft, Command::Step(-1)),
    (Modifiers::NONE, Key::ArrowRight, Command::Step(1)),
    (Modifiers::NONE, Key::Home, Command::Step(isize::MIN)),
    (Modifiers::NONE, Key::End, Command::Step(isize::MAX)),
    (Modifiers::NONE, Key::PageUp, Command::Page(-1)),
    (Modifiers::NONE, Key::PageDown, Command::Page(1)),
    (Modifiers::NONE, Key::ArrowUp, Command::Pan(vec2(0.0, PAN))),
    (
        Modifiers::NONE,
        Key::ArrowDown,
        Command::Pan(vec2(0.0, -PAN)),
    ),
    (Modifiers::NONE, Key::R, Command::Turn(1)),
    (Modifiers::NONE, Key::F, Command::Full),
    (Modifiers::NONE, Key::F11, Command::Full),
    (Modifiers::NONE, Key::Escape, Command::Back),
    (Modifiers::NONE, Key::Delete, Command::Trash),
];
/// Keys that press the button that has the keyboard, when one has it.
const PRESSING: [(Modifiers, Key, Command); 2] = [
    (Modifiers::NONE, Key::Space, Command::Step(1)),
    (Modifiers::NONE, Key::Enter, Command::Open),
];

pub(super) struct Viewer {
    pub(super) files: Vec<Item>,
    pub(super) at: usize,
    pub(super) shelf: Shelf,
    pub(super) page: u32,
    pub(super) pages: Option<u32>,
    /// Points for one pixel of the picture, or `None` while it fits.
    pub(super) zoom: Option<f32>,
    pub(super) pan: Vec2,
    pub(super) turns: u8,
    pub(super) full: bool,
    /// The question for the Trash is open.
    pub(super) asking: bool,
    /// What is on its way to the Trash.
    trashing: Option<PathBuf>,
    /// The shown file was deleted or moved by somebody else.
    pub(super) gone: bool,
    /// The last file of the folder went to the Trash.
    pub(super) empty: bool,
    /// A short message and until when it stays.
    pub(super) said: Option<(String, f64)>,
    pub(super) last_move: f64,
    /// A button had the keyboard in the frame before.
    had_focus: bool,
    hidden: bool,
    revision: u64,
    listing: bool,
    titled: String,
    requests: Sender<Request>,
    events: Receiver<Event>,
    watcher: Option<watch::Watcher>,
}

impl Viewer {
    pub(super) fn new(
        path: PathBuf,
        owner: isize,
        ctx: &Context,
        show_hidden: bool,
    ) -> std::io::Result<Self> {
        let (requests, events) = model::worker(owner, ctx, None)?;
        let dotted = title(&path).starts_with('.');
        let mut viewer = Self {
            files: vec![Item::new(path)],
            at: 0,
            shelf: Shelf::new(ctx.clone()),
            page: 1,
            pages: None,
            zoom: None,
            pan: Vec2::ZERO,
            turns: 0,
            full: false,
            asking: false,
            trashing: None,
            gone: false,
            empty: false,
            said: None,
            last_move: ctx.input(|input| input.time),
            had_focus: false,
            hidden: show_hidden || dotted,
            revision: 0,
            listing: false,
            titled: String::new(),
            requests,
            events,
            watcher: watch::Watcher::spawn(ctx).ok(),
        };
        viewer.list();
        Ok(viewer)
    }

    pub(super) fn path(&self) -> &Path {
        &self.files[self.at].path
    }

    fn folder(&self) -> PathBuf {
        self.path().parent().unwrap_or(self.path()).to_owned()
    }

    fn list(&mut self) {
        self.revision += 1;
        let request = Request::List {
            tab: 0,
            revision: self.revision,
            path: self.folder(),
            show_hidden: self.hidden,
        };
        self.listing = self.requests.send(request).is_ok();
    }

    /// Takes the files of a new listing and sees what happened to the shown one.
    fn listed(&mut self, result: Result<Listing, String>) {
        let shown = self.files[self.at].clone();
        let (mut files, limited) = match result {
            Ok(mut listing) => {
                listing.sort(Sort::default());
                let files: Vec<Item> = listing
                    .rows
                    .iter()
                    .filter(|row| counts(&row.entry.path, row.entry.kind == Kind::Folder))
                    .map(|row| Item {
                        path: row.entry.path.clone(),
                        key: row.search_name.clone(),
                        stamp: Some((row.modified, row.bytes)),
                    })
                    .collect();
                (files, listing.limited)
            }
            // A folder that could be read before is gone now.
            Err(_) => (Vec::new(), shown.stamp.is_none()),
        };
        if self.empty {
            self.empty = files.is_empty();
        }
        if self.empty {
            return;
        }
        match files.iter().find(|item| item.path == shown.path) {
            Some(now) => {
                if self.gone || shown.stamp.is_some_and(|stamp| now.stamp != Some(stamp)) {
                    self.shelf.forget(&shown.path);
                }
                self.gone = false;
            }
            // A long folder is cut off, and a file can be left out that way.
            None => self.gone = !limited && counts(&shown.path, false),
        }
        self.at = place(&mut files, &shown);
        self.files = files;
    }

    fn poll(&mut self, ctx: &Context) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Listed {
                    revision, result, ..
                } if revision == self.revision => {
                    self.listing = false;
                    self.listed(result);
                }
                Event::Opened(Err(message)) => self.say(ctx, message),
                Event::Operated { result, .. } => {
                    let trashed = self.trashing.take();
                    match result {
                        Ok(_) => {
                            if let Some(path) = trashed {
                                self.remove(&path);
                            }
                        }
                        Err(message) => self.say(ctx, message),
                    }
                }
                _ => {}
            }
        }
        if let Some(watcher) = &self.watcher {
            watcher.follow(&self.folder());
            if !self.listing && watcher.take_change() {
                self.list();
            }
        }
    }

    /// Leaves out a file that went to the Trash and shows the one after it.
    fn remove(&mut self, path: &Path) {
        let Some(found) = self.files.iter().position(|item| item.path == path) else {
            return;
        };
        self.shelf.forget(path);
        if self.files.len() == 1 {
            self.empty = true;
            return;
        }
        let shown = found == self.at;
        self.files.remove(found);
        if found < self.at || self.at == self.files.len() {
            self.at -= 1;
        }
        if shown {
            self.gone = false;
            self.reset();
        }
    }

    /// A new file is shown from its first page, fitted and as it was stored.
    fn reset(&mut self) {
        self.page = 1;
        self.pages = None;
        self.zoom = None;
        self.pan = Vec2::ZERO;
        self.turns = 0;
        self.said = None;
    }

    pub(super) fn say(&mut self, ctx: &Context, message: impl Into<String>) {
        let now = ctx.input(|input| input.time);
        self.said = Some((message.into(), now + 2.5));
        ctx.request_repaint();
    }

    fn go(&mut self, ctx: &Context, by: isize) {
        if self.empty {
            return;
        }
        match step(self.files.len(), self.at, by) {
            Some(to) => {
                // What was deleted is not in the folder to come back to.
                if std::mem::take(&mut self.gone) {
                    self.files.remove(self.at);
                    self.at = if to > self.at { to - 1 } else { to };
                } else {
                    self.at = to;
                }
                self.reset();
            }
            None if by < 0 => self.say(ctx, "This is the first one in the folder."),
            None => self.say(ctx, "This is the last one in the folder."),
        }
    }

    pub(super) fn found(&self) -> Option<&Found<egui::TextureHandle>> {
        self.shelf.found(self.path(), self.page)
    }

    /// What has to be read now: the shown file, then the one after and before.
    fn wishes(&self, detail: u32) -> (Wish, Vec<Wish>) {
        let wish = |item: &Item, page| Wish {
            path: item.path.clone(),
            class: classify(&item.path, false),
            page,
            hidden: false,
            detail,
        };
        let beside = [1, -1]
            .into_iter()
            .filter_map(|by| step(self.files.len(), self.at, by))
            .map(|other| wish(&self.files[other], 1))
            .collect();
        (wish(&self.files[self.at], self.page), beside)
    }

    fn read(&mut self, ctx: &Context) {
        if self.gone || self.empty {
            return;
        }
        let largest = ctx.input(|input| input.max_texture_side);
        let (current, beside) = self.wishes(DETAIL.min(largest) as u32);
        if self.shelf.read(ctx, current, beside) {
            self.page = self.page.saturating_sub(1).max(1);
            self.pages = Some(self.page);
            ctx.request_repaint();
        }
        if let Some(Found::Page(_, Some(pages))) = self.found() {
            self.pages = Some(*pages);
        }
    }

    fn turn_page(&mut self, by: isize) {
        let page = self.page.saturating_add_signed(by as i32).max(1);
        let page = page.min(self.pages.unwrap_or(u32::MAX));
        if page != self.page {
            self.page = page;
            self.zoom = None;
            self.pan = Vec2::ZERO;
        }
    }

    pub(super) fn run(&mut self, ctx: &Context, command: Command) {
        ctx.request_repaint();
        let there = !self.gone && !self.empty;
        match command {
            Command::Step(by) => self.go(ctx, by),
            Command::Page(by) => {
                if matches!(self.found(), Some(Found::Page(..)) | None) {
                    self.turn_page(by);
                }
            }
            Command::Pan(by) => self.pan += by,
            Command::Zoom(factor) => self.zoom_by(ctx, factor, None),
            Command::Fit => {
                self.zoom = None;
                self.pan = Vec2::ZERO;
            }
            Command::Real => self.real_size(ctx, None),
            Command::Turn(quarters) => {
                self.turns = (self.turns + quarters) % 4;
                self.zoom = None;
                self.pan = Vec2::ZERO;
            }
            Command::Full => self.full_screen(ctx, !self.full),
            Command::Back if self.full => self.full_screen(ctx, false),
            Command::Back => ctx.send_viewport_cmd(ViewportCommand::Close),
            Command::Folder => {
                let args = ["--files".into(), self.folder().into_os_string()];
                if let Err(error) = start_again(args) {
                    self.say(ctx, format!("The folder could not be shown ({error})."));
                }
            }
            Command::Open => {
                let entry = Entry {
                    label: title(self.path()),
                    path: self.path().to_owned(),
                    kind: Kind::File,
                };
                if there && self.requests.send(Request::Open(entry)).is_err() {
                    self.say(ctx, "The file could not be opened.");
                }
            }
            Command::Trash => self.asking = there && self.trashing.is_none(),
        }
    }

    fn full_screen(&mut self, ctx: &Context, full: bool) {
        self.full = full;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(full));
    }

    pub(super) fn trash(&mut self, ctx: &Context) {
        let path = self.path().to_owned();
        let request = Request::Operate {
            operation: Operation::Recycle {
                paths: vec![path.clone()],
            },
            progress: crate::Progress::default(),
            refresh: false,
        };
        if self.requests.send(request).is_ok() {
            self.trashing = Some(path);
        } else {
            self.say(ctx, "The file could not be moved.");
        }
    }

    fn keys(&mut self, ctx: &Context) {
        let focused = ctx.memory(|memory| memory.focused().is_some());
        // egui lets go of a button on Escape before this is asked.
        let let_go = std::mem::replace(&mut self.had_focus, focused);
        if self.asking {
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Tab)) {
            self.last_move = ctx.input(|input| input.time);
        }
        let pressing = PRESSING.iter().filter(|_| !focused);
        for &(modifiers, key, command) in KEYS.iter().chain(pressing) {
            if ctx.input_mut(|input| input.consume_key(modifiers, key))
                && !(command == Command::Back && let_go && !focused)
            {
                self.run(ctx, command);
            }
        }
    }

    /// Closing would cut a move to the Trash off.
    fn keep_open_while_busy(&self, ctx: &Context) {
        if self.trashing.is_some() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    pub(super) fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.keys(&ctx);
        self.keep_open_while_busy(&ctx);
        self.read(&ctx);
        let name = title(self.path());
        if name != self.titled {
            ctx.send_viewport_cmd(ViewportCommand::Title(name.clone()));
            self.titled = name;
        }
        self.draw(ui);
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }
}

/// Starts this program once more, for another window.
pub(super) fn start_again<const N: usize>(args: [std::ffi::OsString; N]) -> std::io::Result<()> {
    let child =
        std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(args).spawn());
    // Collect the exit status, so a closed window leaves no zombie behind.
    #[cfg(target_os = "linux")]
    let child = child.map(|mut child| {
        std::thread::spawn(move || child.wait());
    });
    child.map(drop)
}

/// Opens one file in a window of its own and waits until it is closed.
pub fn view(path: PathBuf) -> Result<(), String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let options = eframe::NativeOptions {
        viewport: wiz_ui::frameless(egui::ViewportBuilder::default())
            .with_app_id("filewiz-view")
            .with_title(title(&path))
            .with_resizable(true)
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size([480.0, 320.0])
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
            // Plus and minus zoom the picture here, not the whole window.
            cc.egui_ctx
                .options_mut(|options| options.zoom_with_keyboard = false);
            let hidden = preferences::Preferences::load(false).show_hidden;
            let owner = crate::native::hwnd(cc);
            Ok(Box::new(Viewer::new(path, owner, &cc.egui_ctx, hidden)?))
        }),
    )
    .map_err(|error| format!("The window could not be opened ({error})."))
}

#[cfg(test)]
#[path = "viewer_tests.rs"]
mod tests;
