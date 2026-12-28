mod answers;
mod archive_dialogs;
mod archive_ui;
#[cfg(target_os = "linux")]
mod choose;
#[cfg(target_os = "linux")]
mod choose_ui;
#[cfg_attr(target_os = "linux", path = "linux/clipboard_keys.rs")]
mod clipboard_keys;
mod commands;
mod file_drag;
mod history;
mod in_use_ui;
mod model;
#[cfg(windows)]
mod native_drag;
mod navigation;
mod panes;
mod preferences;
mod preview;
mod probe;
#[cfg(target_os = "linux")]
#[path = "linux/properties.rs"]
pub mod properties;
mod quick;
mod quick_load;
mod quick_view;
mod sidebar;
mod tools;
mod transfers;
#[cfg(target_os = "linux")]
mod trash_ui;
mod ui;
mod upright;
mod viewer;
mod viewer_draw;
mod viewer_math;
mod views;
#[cfg_attr(target_os = "linux", path = "linux/watch.rs")]
mod watch;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use crate::catalog::{Entry, Kind};
use crate::file_ops::Operation;
use eframe::egui::{self, Key, Modifiers};
use model::{Event, Request, Sort, Tab};
use probe::Probe;

const MAX_TABS: usize = 24;
/// What this system calls the place deleted files go.
const TRASH: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};
/// Whether this folder stands for the Trash. Windows has its own.
fn is_trash(path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    return crate::file_ops::trash::root().is_some_and(|root| root == path);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

const ADDRESS_ID: &str = "filewiz-address";
const FILTER_ID: &str = "filewiz-filter";
/// The name under which the window for other apps saves.
const NAME_ID: &str = "filewiz-name";

/// What the keys for the file clipboard ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardKey {
    Copy,
    Cut,
    Paste,
}

/// Reads the clipboard keys of this frame for another program that shows files.
/// egui itself only reports a paste when there is text on the clipboard.
pub fn clipboard_key(ctx: &egui::Context) -> Option<ClipboardKey> {
    match clipboard_keys::take(ctx)? {
        Action::Copy => Some(ClipboardKey::Copy),
        Action::Cut => Some(ClipboardKey::Cut),
        Action::Paste => Some(ClipboardKey::Paste),
        _ => None,
    }
}

/// The folder or file that an address means: `trash:///` for the Trash, and
/// `file:///...` as other programs pass it. Anything else is a path already.
#[cfg(target_os = "linux")]
pub fn addressed(path: PathBuf) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let text = path.as_os_str().as_bytes();
    let found = if text.starts_with(b"trash:") {
        crate::file_ops::trash::root()
    } else {
        crate::file_ops::parse_uri(text)
    };
    found.unwrap_or(path)
}

#[cfg(target_os = "linux")]
pub use choose::choose;
pub use viewer::view;

pub fn run(path: PathBuf) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let path = addressed(path);
    let verify = std::env::args_os()
        .skip(2)
        .any(|arg| arg == "--verify-files");
    let path = std::path::absolute(path).map_err(|error| {
        if verify {
            "Files verification could not resolve the starting folder.".to_owned()
        } else {
            error.to_string()
        }
    })?;
    let (probe, verdict) = if verify {
        let (sender, receiver) = std::sync::mpsc::channel();
        (Some(Probe::new(path.clone(), sender)), Some(receiver))
    } else {
        (None, None)
    };
    let options = eframe::NativeOptions {
        viewport: wiz_ui::frameless(egui::ViewportBuilder::default())
            .with_app_id("filewiz")
            .with_resizable(true)
            .with_inner_size([1080.0, 670.0])
            .with_min_inner_size([750.0, 440.0])
            .with_icon(crate::art::icon()),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    wiz_ui::start::open(
        "FileWiz",
        options,
        Box::new(move |cc| {
            let fixture = std::env::args_os().skip(2).any(|a| a == "--attach-fixture");
            crate::configure_ui(&cc.egui_ctx, verify || fixture);
            let mut browser = Browser::new(
                path,
                crate::native::hwnd(cc),
                &cc.egui_ctx,
                verify || fixture,
            )?;
            browser.probe = probe;
            Ok(Box::new(browser))
        }),
    )
    .map_err(|error| {
        if verify {
            "Files verification could not run the native window.".to_owned()
        } else {
            error
        }
    })?;
    crate::archive::jobs::clean_up();
    if let Some(verdict) = verdict {
        verdict
            .try_recv()
            .map_err(|_| "Files verification closed before completion.")??;
        crate::log(
            "Files verification passed: source listing, filename filter, sort, tabs, Back, Forward, and evidence/filewiz.png.",
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    NewFolder,
    Cut,
    Copy,
    Paste,
    Rename,
    Recycle,
    Properties,
}

impl Action {
    const TOOLBAR: [Self; 7] = [
        Self::NewFolder,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::Rename,
        Self::Recycle,
        Self::Properties,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::NewFolder => "New folder",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Rename => "Rename",
            Self::Recycle if cfg!(windows) => "Recycle",
            Self::Recycle => TRASH,
            Self::Properties => "Properties",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::Open => "Enter",
            Self::NewFolder => "Ctrl+Shift+N",
            Self::Cut => "Ctrl+X",
            Self::Copy => "Ctrl+C",
            Self::Paste => "Ctrl+V",
            Self::Rename => "F2",
            Self::Recycle => "Delete",
            Self::Properties => "Alt+Enter",
        }
    }

    fn enabled(self, count: usize, available: bool) -> bool {
        available
            && match self {
                Self::Open | Self::Rename | Self::Properties => count == 1,
                Self::Cut | Self::Copy | Self::Recycle => count > 0,
                Self::NewFolder | Self::Paste => true,
            }
    }
}

enum Prompt {
    New {
        parent: PathBuf,
        name: String,
    },
    Rename {
        path: PathBuf,
        name: String,
    },
    Recycle {
        paths: Vec<PathBuf>,
        label: String,
    },
    CopyDrop {
        paths: Vec<PathBuf>,
        destination: PathBuf,
    },
}

struct Browser {
    commands: commands::Commands,
    history: history::History,
    panes: panes::Panes,
    tools: tools::Tools,
    transfers: transfers::Transfers,
    views: views::Views,
    gesture: file_drag::Gesture,
    sidebar: sidebar::Sidebar,
    owner: isize,
    #[cfg(windows)]
    drag_release: Option<egui::Pos2>,
    tabs: Vec<Tab>,
    prefs: preferences::Preferences,
    preview: preview::Preview,
    watcher: Option<watch::Watcher>,
    active: usize,
    next_tab: u64,
    places: Vec<Entry>,
    drives: Vec<Entry>,
    operating: bool,
    copying: crate::Card,
    opening: bool,
    prompt: Option<Prompt>,
    prompt_focus: bool,
    status: Option<(String, bool)>,
    settings_open: bool,
    settings: wiz_ui::settings::SettingsState,
    requests: Sender<Request>,
    events: Receiver<Event>,
    captured: Option<bool>,
    probe: Option<Probe>,
    archives: archive_ui::Archives,
    used_by: in_use_ui::UsedBy,
    /// What the running operation is about, and what was last cut.
    touched: Vec<PathBuf>,
    cut: Vec<PathBuf>,
    quick: Option<quick::Quick>,
    /// Where the row of the item in quick look was drawn.
    row_at: Option<egui::Rect>,
    #[cfg(target_os = "linux")]
    forever: Option<trash_ui::Forever>,
    #[cfg(target_os = "linux")]
    properties: Option<properties::Properties>,
    /// Set when this window only picks files for another app.
    #[cfg(target_os = "linux")]
    choosing: Option<Box<choose::Choosing>>,
}

impl Browser {
    fn new(
        path: PathBuf,
        owner: isize,
        ctx: &egui::Context,
        verify: bool,
    ) -> std::io::Result<Self> {
        let (requests, events) = model::worker(owner, ctx, verify.then(|| path.clone()))?;
        clipboard_keys::attach(owner);
        let prefs = preferences::Preferences::load(verify);
        Ok(Self {
            sidebar: sidebar::Sidebar::new(verify),
            commands: commands::Commands::new(verify),
            history: Default::default(),
            panes: panes::Panes::new(verify),
            tools: Default::default(),
            transfers: Default::default(),
            views: Default::default(),
            gesture: Default::default(),
            owner,
            #[cfg(windows)]
            drag_release: None,
            tabs: vec![Tab::new(0, path, prefs.show_hidden, Sort::default())],
            prefs,
            preview: preview::Preview::default(),
            watcher: if verify {
                None
            } else {
                watch::Watcher::spawn(ctx).ok()
            },
            active: 0,
            next_tab: 1,
            places: Vec::new(),
            drives: Vec::new(),
            operating: false,
            copying: crate::Card::default(),
            opening: false,
            prompt: None,
            prompt_focus: false,
            status: None,
            settings_open: false,
            settings: wiz_ui::settings::SettingsState::default(),
            requests,
            events,
            captured: None,
            probe: None,
            archives: archive_ui::Archives::default(),
            used_by: in_use_ui::UsedBy::default(),
            touched: Vec::new(),
            cut: Vec::new(),
            quick: None,
            row_at: None,
            #[cfg(target_os = "linux")]
            forever: None,
            #[cfg(target_os = "linux")]
            properties: None,
            #[cfg(target_os = "linux")]
            choosing: None,
        })
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn dialog_open(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.properties.is_some() || self.forever.is_some() {
            return true;
        }
        #[cfg(target_os = "linux")]
        if self.choosing.as_ref().is_some_and(|choose| choose.asking()) {
            return true;
        }
        self.history.open()
            || self.commands.open()
            || self.tools.open()
            || self.sidebar.dialog_open()
            || self.prompt.is_some()
            || self.archives.dialog_open()
            || self.used_by.dialog_open()
    }

    /// Whether this window only picks files for another app. Then nothing is
    /// cut, deleted or opened, and there is one tab.
    fn choosing(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.choosing.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    fn available(&self) -> bool {
        self.tab().listing.is_some() && !self.tab().busy && !self.operating
    }

    fn switch_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.status = None;
        }
    }

    fn new_tab(&mut self, path: PathBuf) {
        if self.tabs.len() == MAX_TABS {
            return;
        }
        let tab = self.tab();
        let new = Tab::new(self.next_tab, path, self.prefs.show_hidden, tab.sort);
        self.next_tab += 1;
        self.tabs.push(new);
        self.switch_tab(self.tabs.len() - 1);
    }

    fn close_tab(&mut self, index: usize) {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if index < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
        self.status = None;
    }

    fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Places { places, drives } => {
                    self.places = places;
                    self.drives = drives;
                }
                Event::Listed {
                    tab,
                    revision,
                    result,
                } => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|candidate| candidate.id == tab && candidate.revision == revision)
                    {
                        tab.apply_listing(result);
                        self.commands.tag_rows(tab);
                        #[cfg(target_os = "linux")]
                        if let Some(choose) = &self.choosing {
                            choose.hide_unfit(tab);
                        }
                    }
                }
                Event::Opened(result) => {
                    // Another operation can be running by now, so leave its state alone.
                    self.opening = false;
                    if let Err(message) = result {
                        self.status = Some((message, true));
                    }
                }
                Event::Operated { result, refresh } => {
                    self.operating = false;
                    self.status = Some(match result {
                        Ok(message) => (message, false),
                        Err(error) => (error, true),
                    });
                    if let Some((error, true)) = self.status.clone() {
                        self.look_if_busy(&error);
                    }
                    if refresh {
                        self.sidebar.refresh();
                        self.tabs.iter_mut().for_each(Tab::refresh);
                    }
                }
                Event::Archive(done) => self.archive_done(done),
                Event::InUse(items, users) => self.show_users(&items, users),
                Event::Asked(result) => {
                    self.status = Some(match result {
                        Ok(message) => (message, false),
                        Err(error) => (error, true),
                    });
                }
                Event::Captured(success) => self.captured = Some(success),
            }
        }
    }

    fn dispatch(&mut self) {
        // Each listing runs on its own, so a folder that hangs holds up no other.
        for tab in self.tabs.iter_mut().filter(|tab| tab.queued) {
            tab.queued = false;
            let request = Request::List {
                tab: tab.id,
                revision: tab.revision,
                path: tab.path.clone(),
                show_hidden: tab.show_hidden,
            };
            if self.requests.send(request).is_err() {
                tab.apply_listing(Err("The FileWiz worker stopped.".into()));
            }
        }
    }

    fn refresh_external_changes(&mut self, ctx: &egui::Context, editing_before: bool) {
        let Some(watcher) = &self.watcher else { return };
        watcher.follow(&self.tab().path);
        if !self.operating
            && self.prompt.is_none()
            && !self.tab().busy
            && !editing_before
            && !Self::text_focused(ctx)
            && !ctx.input(|input| input.pointer.any_down())
            && watcher.take_change()
        {
            // This read can reuse the revision since no older active-tab read is pending.
            // Keeping the revision also preserves the listing's scroll state.
            let tab = self.tab_mut();
            tab.queued = true;
            tab.busy = true;
            tab.error = None;
        }
    }

    fn activate(&mut self, entry: Entry) {
        #[cfg(target_os = "linux")]
        if self.choosing() && entry.kind != Kind::Folder {
            return self.choose_file(entry);
        }
        if !self.choosing() && self.enter(&entry) {
        } else if entry.kind == Kind::Folder {
            self.status = None;
            self.tab_mut().navigate(entry.path);
        } else if !self.operating && !self.opening {
            self.opening = self.requests.send(Request::Open(entry)).is_ok();
            self.status = (!self.opening).then(|| ("The FileWiz worker stopped.".into(), true));
        }
    }

    fn send(&mut self, request: Request) {
        self.operating = self.requests.send(request).is_ok();
        self.status = (!self.operating).then(|| ("The FileWiz worker stopped.".into(), true));
    }

    fn operate(&mut self, operation: Operation, refresh: bool) {
        if !self.operating {
            self.touch(&operation);
            if matches!(operation, Operation::Transfer { cut: false, .. }) {
                self.status = self
                    .transfers
                    .start(self.owner, operation)
                    .err()
                    .map(|message| (message, true));
                return;
            }
            if self.history.track(&operation) {
                self.operating = true;
                self.status = None;
                return;
            }
            let progress = self.copying.follow();
            self.send(Request::Operate {
                operation,
                refresh,
                progress,
            });
        }
    }

    fn action(&mut self, action: Action) {
        let tab = self.tab();
        if !action.enabled(tab.selection.len(), self.available()) {
            return;
        }
        if self.choosing() && !matches!(action, Action::Open | Action::NewFolder) {
            return;
        }
        // An archive is only looked at: nothing in it can be changed.
        if self.inside().is_some() && !matches!(action, Action::Open) {
            return;
        }
        // In the Trash, Delete means for good, and nothing is moved or renamed.
        #[cfg(target_os = "linux")]
        if is_trash(&tab.path) {
            if matches!(action, Action::Recycle) {
                return self.ask_forever();
            }
            if !matches!(action, Action::Open | Action::Copy | Action::Properties) {
                return;
            }
        }
        let entries = tab.listing.as_ref().map_or_else(Vec::new, |listing| {
            listing
                .rows
                .iter()
                .filter(|row| tab.selection.contains(&row.entry.path))
                .map(|row| row.entry.clone())
                .collect::<Vec<_>>()
        });
        let paths = || entries.iter().map(|entry| entry.path.clone()).collect();
        match action {
            Action::Open => {
                if let Some(entry) = entries.first() {
                    self.activate(entry.clone());
                }
            }
            Action::NewFolder => {
                self.prompt = Some(Prompt::New {
                    parent: tab.path.clone(),
                    name: String::new(),
                });
                self.prompt_focus = true;
            }
            Action::Cut | Action::Copy => self.operate(
                Operation::Clipboard {
                    paths: paths(),
                    cut: matches!(action, Action::Cut),
                },
                false,
            ),
            Action::Paste => self.operate(
                Operation::Paste {
                    destination: tab.path.clone(),
                },
                true,
            ),
            Action::Rename => {
                if let Some(entry) = entries.first() {
                    self.prompt = Some(Prompt::Rename {
                        path: entry.path.clone(),
                        name: entry.label.clone(),
                    });
                    self.prompt_focus = true;
                }
            }
            Action::Recycle => {
                if let Some(first) = entries.first() {
                    let label = if entries.len() == 1 {
                        format!("Move “{}” to the {TRASH}?", first.label)
                    } else {
                        format!("Move {} items to the {TRASH}?", entries.len())
                    };
                    self.prompt = Some(Prompt::Recycle {
                        paths: paths(),
                        label,
                    });
                }
            }
            Action::Properties => {
                #[cfg(windows)]
                if let Some(entry) = entries.first() {
                    self.operate(
                        Operation::Properties {
                            path: entry.path.clone(),
                        },
                        false,
                    );
                }
                // There is no system dialog on Linux, so FileWiz has its own.
                #[cfg(target_os = "linux")]
                if let Some(entry) = entries.first() {
                    self.properties = Some(properties::Properties::open(entry.path.clone()));
                }
            }
        }
    }

    fn up(&mut self) {
        if let Some(parent) = self.tab().path.parent().map(Path::to_path_buf) {
            self.status = None;
            self.tab_mut().navigate(parent);
        }
    }

    fn new_window(&mut self) {
        let result = std::env::current_exe().and_then(|exe| {
            let mut command = std::process::Command::new(exe);
            if std::env::args_os()
                .nth(1)
                .is_some_and(|arg| arg == "--files")
            {
                command.arg("--files");
            }
            command.arg(&self.tab().path).spawn()
        });
        // Collect the exit status, so a closed window leaves no zombie behind.
        #[cfg(target_os = "linux")]
        let result = result.map(|mut child| {
            std::thread::spawn(move || child.wait());
        });
        if let Err(error) = result {
            self.status = Some((
                format!("Could not open a new FileWiz window ({error})."),
                true,
            ));
        }
    }

    /// Shows a picture or a PDF in a window of the viewer.
    fn view(&mut self, path: PathBuf) {
        let args = ["--view".into(), path.into_os_string()];
        if let Err(error) = viewer::start_again(args) {
            self.status = Some((format!("Could not open the viewer ({error})."), true));
        }
    }

    /// The one selected file that the viewer can show, in a real folder.
    fn viewable(&self) -> Option<PathBuf> {
        let tab = self.tab();
        let path = tab
            .selection
            .iter()
            .next()
            .filter(|_| tab.selection.len() == 1)?;
        let listed = tab.listing.as_ref()?.rows.iter();
        let folder = listed
            .filter(|row| row.entry.path == *path)
            .any(|row| row.entry.kind == Kind::Folder);
        let real = self.inside().is_none() && !is_trash(&tab.path);
        (real && viewer_math::counts(path, folder)).then(|| path.clone())
    }

    fn preserve_preferences(&mut self) {
        if let Err(error) = self.prefs.save() {
            self.status = Some((error, true));
        }
    }

    fn toggle_preview(&mut self) {
        self.prefs.show_preview = !self.prefs.show_preview;
        self.preserve_preferences();
    }

    fn update_hidden(&mut self) {
        for tab in &mut self.tabs {
            tab.show_hidden = self.prefs.show_hidden;
            tab.clear_selection();
            tab.refresh();
        }
        self.preserve_preferences();
    }

    fn toggle_favorite(&mut self, path: &Path) {
        if let Err(error) = self.prefs.toggle_favorite(path) {
            self.status = Some((error, true));
        }
    }

    /// Closing would cut a running copy or move off and leave it half done.
    fn keep_open_while_busy(&mut self, ctx: &egui::Context) {
        if (self.operating || self.transfers.busy())
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status = Some((
                "A file operation is still running. Close FileWiz when it has finished.".into(),
                true,
            ));
        }
    }

    fn select_path(&mut self, path: PathBuf, ctrl: bool, shift: bool) {
        #[cfg(target_os = "linux")]
        let (ctrl, shift) = self.choose_select(&path, ctrl, shift);
        let tab = self.tab_mut();
        let range = if shift {
            let anchor = tab.anchor.as_ref().or(tab.cursor.as_ref()).unwrap_or(&path);
            tab.listing.as_ref().map_or_else(Vec::new, |listing| {
                let rows = listing.filtered(&tab.filter);
                let from = rows.iter().position(|row| row.entry.path == *anchor);
                let to = rows.iter().position(|row| row.entry.path == path);
                match (from, to) {
                    (Some(from), Some(to)) => rows[from.min(to)..=from.max(to)]
                        .iter()
                        .map(|row| row.entry.path.clone())
                        .collect(),
                    _ => Vec::new(),
                }
            })
        } else {
            Vec::new()
        };
        tab.select(path, &range, ctrl, shift);
    }

    fn step_selection(&mut self, key: Key, mods: Modifiers) {
        let tab = self.tab();
        let Some(listing) = &tab.listing else { return };
        let visible = listing.filtered(&tab.filter);
        if visible.is_empty() {
            return;
        }
        let current = tab
            .cursor
            .as_ref()
            .and_then(|path| visible.iter().position(|row| &row.entry.path == path));
        let stride = self.views.stride();
        let next = match key {
            Key::ArrowUp => current.map_or(0, |index| index.saturating_sub(stride)),
            Key::ArrowDown => current.map_or(0, |index| (index + stride).min(visible.len() - 1)),
            Key::ArrowLeft => current.map_or(0, |index| index.saturating_sub(1)),
            Key::ArrowRight => current.map_or(0, |index| (index + 1).min(visible.len() - 1)),
            Key::End => visible.len() - 1,
            _ => 0,
        };
        let path = visible[next].entry.path.clone();
        if mods.ctrl && !mods.shift {
            self.tab_mut().cursor = Some(path);
        } else {
            self.select_path(path, mods.ctrl, mods.shift);
        }
        self.tab_mut().reveal = Some(next);
    }

    fn text_focused(ctx: &egui::Context) -> bool {
        ctx.memory(|memory| memory.focused()).is_some_and(|id| {
            [ADDRESS_ID, FILTER_ID, NAME_ID]
                .map(egui::Id::new)
                .contains(&id)
                || egui::TextEdit::load_state(ctx, id).is_some()
        })
    }

    fn keyboard(&mut self, ctx: &egui::Context, editing_before: bool) {
        #[cfg(target_os = "linux")]
        if self.choosing.is_some() {
            return self.choose_keys(ctx, editing_before);
        }
        let clipboard_shortcut = clipboard_keys::take(ctx);
        let address = egui::Id::new(ADDRESS_ID);
        let filter = egui::Id::new(FILTER_ID);
        if self.quick_is_open() {
            // Only its own keys work while it covers the list.
            self.quick_keys(ctx);
            return;
        }
        if !self.dialog_open()
            && !self.settings_open
            && ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::Comma))
        {
            self.settings_open = true;
            ctx.request_repaint();
            return;
        }
        if self.dialog_open() || self.settings_open || editing_before || Self::text_focused(ctx) {
            return;
        }
        let press = |mods, key| {
            let pressed = ctx.input_mut(|input| input.consume_key(mods, key));
            if pressed {
                ctx.request_repaint();
            }
            pressed
        };
        if press(Modifiers::CTRL | Modifiers::SHIFT, Key::P) {
            self.command_palette();
        } else if press(Modifiers::CTRL | Modifiers::SHIFT, Key::T) {
            self.tag_selection();
        } else if press(Modifiers::CTRL, Key::Z) {
            self.undo();
        } else if press(Modifiers::NONE, Key::F3) {
            self.search_files();
        } else if press(Modifiers::CTRL, Key::J) {
            self.transfer_center();
        } else if press(Modifiers::CTRL, Key::L) {
            ctx.memory_mut(|memory| memory.request_focus(address));
        } else if press(Modifiers::CTRL, Key::F) {
            ctx.memory_mut(|memory| memory.request_focus(filter));
        } else if press(Modifiers::CTRL, Key::T) {
            self.new_tab(self.tab().path.clone());
        // egui lets Ctrl+N match Ctrl+Shift+N, which is New folder.
        } else if !ctx.input(|input| input.modifiers.shift) && press(Modifiers::CTRL, Key::N) {
            self.new_window();
        } else if press(Modifiers::CTRL, Key::W) {
            self.close_tab(self.active);
        } else if press(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
            self.switch_tab((self.active + self.tabs.len() - 1) % self.tabs.len());
        } else if press(Modifiers::CTRL, Key::Tab) {
            self.switch_tab((self.active + 1) % self.tabs.len());
        } else if press(Modifiers::ALT, Key::ArrowLeft) {
            self.tab_mut().go_back();
        } else if press(Modifiers::ALT, Key::ArrowRight) {
            self.tab_mut().go_forward();
        } else if press(Modifiers::ALT, Key::ArrowUp) {
            self.up();
        } else if press(Modifiers::ALT, Key::P) {
            self.toggle_preview();
        } else if press(Modifiers::NONE, Key::F5) {
            self.sidebar.refresh();
            self.tab_mut().refresh();
        } else if press(Modifiers::CTRL | Modifiers::SHIFT, Key::N) {
            self.action(Action::NewFolder);
        } else if let Some(action) = clipboard_shortcut {
            self.action(action);
            ctx.request_repaint();
        } else if press(Modifiers::CTRL, Key::C) {
            self.action(Action::Copy);
        } else if press(Modifiers::CTRL, Key::X) {
            self.action(Action::Cut);
        } else if press(Modifiers::CTRL, Key::V) {
            self.action(Action::Paste);
        } else if press(Modifiers::CTRL, Key::Enter) {
            if let Some(path) = self.viewable() {
                self.view(path);
            }
        } else if press(Modifiers::ALT, Key::Enter) {
            self.action(Action::Properties);
        } else if press(Modifiers::NONE, Key::F2) {
            if self.tab().selection.len() > 1 {
                self.batch_rename();
            } else {
                self.action(Action::Rename);
            }
        } else if press(Modifiers::NONE, Key::Delete) || press(Modifiers::SHIFT, Key::Delete) {
            self.action(Action::Recycle);
        } else if press(Modifiers::NONE, Key::Enter) {
            self.action(Action::Open);
        } else if press(Modifiers::CTRL, Key::A) {
            let tab = self.tab_mut();
            if let Some(listing) = &tab.listing {
                tab.selection = listing
                    .filtered(&tab.filter)
                    .iter()
                    .map(|row| row.entry.path.clone())
                    .collect();
            }
        } else if press(Modifiers::CTRL, Key::Space) {
            if let Some(path) = self.tab().cursor.clone() {
                self.select_path(path, true, false);
            }
        } else if press(Modifiers::NONE, Key::Space) {
            self.quick_open(ctx);
        } else if press(Modifiers::NONE, Key::Escape) {
            self.tab_mut().clear_selection();
        } else {
            let mods = ctx.input(|input| input.modifiers);
            if !mods.alt && !mods.mac_cmd {
                for key in [
                    Key::ArrowUp,
                    Key::ArrowDown,
                    Key::ArrowLeft,
                    Key::ArrowRight,
                    Key::Home,
                    Key::End,
                ] {
                    if matches!(key, Key::ArrowLeft | Key::ArrowRight) && !self.views.grid() {
                        continue;
                    }
                    if press(mods, key) {
                        self.step_selection(key, mods);
                        break;
                    }
                }
            }
        }
    }
}

impl eframe::App for Browser {
    #[cfg(windows)]
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        self.release_drag(raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.panes_tick(ui.ctx());
        self.commands.update_tags(&mut self.tabs);
        self.prepare_drop(ui.ctx());
        #[cfg(target_os = "linux")]
        self.choose_poll(ui.ctx());
        // A popup can consume a shortcut and close during render. The Windows
        // clipboard hook also sees the key, so suppress the second dispatch.
        let editing = Self::text_focused(ui.ctx())
            || self.dialog_open()
            || self.settings_open
            || egui::Popup::is_any_open(ui.ctx());
        self.keep_open_while_busy(ui.ctx());
        self.render(ui);
        contextwiz::dialogs(ui.ctx());
        let dragging = egui::DragAndDrop::has_any_payload(ui.ctx());
        self.finish_drop(ui.ctx());
        if !dragging {
            self.keyboard(ui.ctx(), editing);
        }
        if let Some(mut probe) = self.probe.take() {
            match probe.advance(self, ui.ctx()) {
                Ok(false) => self.probe = Some(probe),
                result => {
                    probe.finish(result.map(|_| ()));
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.refresh_external_changes(ui.ctx(), editing);
        self.dispatch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_is_refused_while_an_operation_runs() {
        let ctx = egui::Context::default();
        let mut browser = Browser::new(std::env::temp_dir(), 0, &ctx, true).unwrap();
        for operating in [true, false] {
            browser.operating = operating;
            let mut input = egui::RawInput::default();
            let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
            let output = ctx.run_ui(input, |ui| browser.keep_open_while_busy(ui.ctx()));
            let refused = output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose);
            assert_eq!(refused, operating);
        }
    }

    #[test]
    fn a_late_open_result_leaves_a_running_operation_alone() {
        let ctx = egui::Context::default();
        let mut browser = Browser::new(std::env::temp_dir(), 0, &ctx, true).unwrap();
        let (updates, events) = std::sync::mpsc::channel();
        browser.events = events;
        browser.opening = true;
        browser.operating = true;
        browser.status = Some(("Working".into(), false));

        updates.send(Event::Opened(Ok(()))).unwrap();
        browser.poll();
        assert!(browser.operating && !browser.opening);
        assert_eq!(browser.status, Some(("Working".into(), false)));

        updates.send(Event::Opened(Err("Failed".into()))).unwrap();
        browser.poll();
        assert!(browser.operating);
        assert_eq!(browser.status, Some(("Failed".into(), true)));
    }
}
