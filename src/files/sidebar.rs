//! One pending query per volume. A sleeping share must not hold up local disks.
mod controls;
mod network;
mod places;
mod storage;

use network::ResultItem;
use places::{Favorite, Places, Tint};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};
use wiz_base::size::size;
use wiz_ui::{
    fonts,
    icons::{self, Icon},
};

use super::ui::{cell_text, path_label};
use super::{Browser, MAX_TABS, file_drag, model};
use crate::catalog::{Entry, Kind};
use storage::{Device, Drive};

fn colors() -> wiz_ui::Palette {
    wiz_ui::theme::current(wiz_ui::Product::FileWiz)
}

const DEFAULT_WIDTH: u16 = 216;
const UPDATE: Duration = Duration::from_secs(30);

struct Children {
    folders: Vec<Entry>,
    limited: bool,
}

fn subfolders(path: &Path, hidden: bool) -> Result<Children, String> {
    let mut listing = model::list(path, hidden)?;
    listing.rows.retain(|row| row.entry.kind == Kind::Folder);
    listing.sort(model::Sort::default());
    Ok(Children {
        folders: listing.rows.into_iter().map(|row| row.entry).collect(),
        limited: listing.limited,
    })
}

#[cfg(windows)]
fn roots() -> Vec<Entry> {
    model::drives()
}

#[cfg(target_os = "linux")]
fn roots() -> Vec<Entry> {
    let mut entries = model::drives();
    for path in storage::mounted_shares() {
        if path.is_absolute() && !entries.iter().any(|entry| entry.path == path) {
            let label = network::share_label(&path);
            entries.push(Entry {
                label,
                path,
                kind: Kind::Folder,
            });
        }
    }
    entries
}

enum Update {
    Finished(Result<ResultItem, String>),
    Drive(PathBuf, Drive),
    Kind(PathBuf, Device),
    Roots(Vec<Entry>),
    Folders(PathBuf, bool, Result<Children, String>),
}

pub(super) struct Sidebar {
    verify: bool,
    places: Places,
    profile: Option<PathBuf>,
    last_path: Option<PathBuf>,
    recent_open: bool,
    show_connections: bool,
    prompt: Option<Question>,
    working: bool,
    divider: Divider,
    storage: HashMap<PathBuf, Drive>,
    next_check: Instant,
    expanded: HashMap<PathBuf, Option<Result<Children, String>>>,
    hidden: bool,
    refresh_pending: bool,
    jobs: usize,
    send: Sender<Update>,
    receive: Receiver<Update>,
}

impl Sidebar {
    pub fn new(verify: bool) -> Self {
        let (send, receive) = mpsc::channel();
        let profile = Places::path(verify);
        Self {
            verify,
            places: Places::load(profile.as_deref()),
            profile,
            last_path: None,
            recent_open: false,
            show_connections: false,
            prompt: None,
            working: false,
            divider: Divider::default(),
            storage: HashMap::new(),
            next_check: Instant::now() + UPDATE,
            expanded: HashMap::new(),
            hidden: false,
            refresh_pending: false,
            jobs: 0,
            send,
            receive,
        }
    }

    pub(super) fn free_space(&self, path: &Path) -> Option<u64> {
        self.storage
            .iter()
            .filter(|(root, _)| path.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())?
            .1
            .space
            .map(|space| space.free)
    }

    pub(super) fn recent(&self) -> &[PathBuf] {
        &self.places.recent
    }

    pub(super) fn network(&mut self) {
        if !self.working && !self.verify {
            self.prompt = Some(Question::Connect(String::new(), Vec::new()));
        }
    }

    pub(super) fn dialog_open(&self) -> bool {
        self.prompt.is_some()
    }

    fn change(&mut self, edit: impl FnOnce(&mut Places)) -> Result<(), String> {
        self.places.change(self.profile.as_deref(), edit)
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        read: impl FnOnce() -> Update + Send + 'static,
    ) -> bool {
        let send = self.send.clone();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("filewiz-sidebar".into())
            .spawn(move || {
                if send.send(read()).is_ok() {
                    ctx.request_repaint();
                }
            })
            .is_ok();
        self.jobs += usize::from(started);
        started
    }

    pub(super) fn refresh(&mut self) {
        self.refresh_pending = true;
        self.next_check = Instant::now();
        for drive in self.storage.values_mut() {
            drive.checked = None;
        }
    }

    fn update(
        &mut self,
        ctx: &egui::Context,
        drives: &mut Vec<Entry>,
        hidden: bool,
    ) -> Option<Result<ResultItem, String>> {
        let mut outcome = None;
        while let Ok(update) = self.receive.try_recv() {
            match update {
                Update::Finished(result) => {
                    self.working = false;
                    outcome = Some(result);
                    self.refresh();
                }
                Update::Kind(path, kind) => {
                    if let Some(info) = self.storage.get_mut(&path) {
                        info.device = kind;
                    }
                    continue;
                }
                Update::Drive(path, data) => {
                    if let Some(slot) = self.storage.get_mut(&path) {
                        *slot = data;
                    }
                }
                Update::Roots(entries) => {
                    self.storage
                        .retain(|path, _| entries.iter().any(|e| e.path == *path));
                    for old in drives
                        .iter()
                        .filter(|root| !entries.iter().any(|entry| entry.path == root.path))
                    {
                        self.expanded.retain(|path, _| !path.starts_with(&old.path));
                    }
                    *drives = entries;
                }
                Update::Folders(path, shown, children) => {
                    if shown == hidden
                        && let Some(slot) = self.expanded.get_mut(&path)
                    {
                        *slot = Some(children);
                    }
                }
            }
            self.jobs -= 1;
        }
        if self.hidden != hidden {
            self.hidden = hidden;
            self.expanded.clear();
        }
        if self.refresh_pending {
            self.refresh_pending = false;
            let open = self
                .expanded
                .iter()
                .filter(|(_, listing)| listing.is_some())
                .map(|(folder, _)| folder.clone())
                .collect::<Vec<_>>();
            for folder in open {
                self.read_children(ctx, folder);
            }
        }
        if self.verify {
            for entry in drives {
                self.storage
                    .entry(entry.path.clone())
                    .or_insert_with(|| Drive::example(&entry.label));
            }
            return outcome;
        }
        if Instant::now() >= self.next_check {
            self.start(ctx, || Update::Roots(roots()));
            self.next_check = Instant::now() + UPDATE;
        }
        ctx.request_repaint_after(UPDATE);
        for entry in drives {
            let drive = self.storage.entry(entry.path.clone()).or_default();
            if drive.pending || drive.checked.is_some_and(|last| last.elapsed() < UPDATE) {
                continue;
            }
            drive.pending = true;
            let path = entry.path.clone();
            let send = self.send.clone();
            let repaint = ctx.clone();
            if !self.start(ctx, move || {
                let info = Drive::read(&path, |kind| {
                    if send.send(Update::Kind(path.clone(), kind)).is_ok() {
                        repaint.request_repaint();
                    }
                });
                Update::Drive(path, info)
            }) {
                self.storage.remove(&entry.path);
            }
        }
        outcome
    }

    pub(super) fn expand(&mut self, ctx: &egui::Context, path: PathBuf) {
        if self.expanded.remove(&path).is_some() {
            self.expanded.retain(|item, _| !item.starts_with(&path));
            return;
        }
        self.read_children(ctx, path);
    }

    fn read_children(&mut self, ctx: &egui::Context, path: PathBuf) {
        let hidden = self.hidden;
        let folder = path.clone();
        if self.jobs >= 32
            || !self.start(ctx, move || {
                let children = subfolders(&folder, hidden);
                Update::Folders(folder, hidden, children)
            })
        {
            self.expanded
                .insert(path, Some(Err("Folder busy. Collapse and retry.".into())));
        } else {
            self.expanded.insert(path, None);
        }
    }
}

enum Question {
    Rename(Favorite),
    Connect(String, Vec<String>),
    Eject(PathBuf),
}

enum Action {
    Pin(PathBuf),
    PinOrder(Vec<Favorite>),
    Edit(Favorite),
    Connect(String),
    Forget(String),
    Eject(PathBuf),
    ShowRecent,
    ClearRecent,
    PauseRecent,
    ShowConnections,
    Error(String),
    Open(PathBuf),
    Tab(PathBuf),
    Toggle(PathBuf),
    Unpin(PathBuf),
}

// The OS can deliver press, motion and release together. Egui's hovered widget
// then belongs to the end of the drag, so capture the origin from the events.
#[derive(Default)]
struct Divider {
    origin: Option<(egui::Pos2, f32)>,
    last_click: Option<(egui::Pos2, f64)>,
    moved: bool,
    consumed: bool,
}

impl Divider {
    fn input(
        &mut self,
        events: &[egui::Event],
        time: f64,
        edge: Rect,
        max: f32,
        preferred: &mut Option<u16>,
    ) -> bool {
        use egui::{Event, PointerButton};
        let grip = Rect::from_center_size(edge.right_center(), vec2(12.0, edge.height()));
        self.consumed = self.origin.is_some();
        let mut save = false;
        for event in events {
            match *event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } => {
                    self.origin = grip.contains(pos).then_some((pos, edge.width()));
                    self.moved = false;
                    self.consumed |= self.origin.is_some();
                    if self.origin.is_none() {
                        self.last_click = None;
                    }
                }
                Event::PointerMoved(pos)
                | Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    let Some((origin, start)) = self.origin else {
                        continue;
                    };
                    self.moved |= (pos.x - origin.x).abs() >= 2.0;
                    if self.moved {
                        *preferred =
                            Some((start + pos.x - origin.x).clamp(164.0, max).round() as u16);
                    }
                    if matches!(event, Event::PointerButton { .. }) {
                        self.origin = None;
                        if self.moved {
                            self.last_click = None;
                            save = true;
                        } else if self
                            .last_click
                            .is_some_and(|(point, at)| time - at < 0.4 && point.distance(pos) < 6.0)
                        {
                            self.last_click = None;
                            *preferred = None;
                            save = true;
                        } else {
                            self.last_click = Some((pos, time));
                        }
                    }
                }
                Event::WindowFocused(false) => {
                    save |= self.origin.take().is_some() && self.moved;
                    self.last_click = None;
                }
                _ => {}
            }
        }
        save
    }
}

impl Browser {
    pub(super) fn sidebar_panel(&mut self, ui: &mut Ui) {
        let max = (ui.available_width() - 460.0).clamp(174.0, 440.0);
        let width = |requested: Option<u16>| {
            f32::from(requested.unwrap_or(DEFAULT_WIDTH)).clamp(164.0, max)
        };
        let mut bounds = ui.available_rect_before_wrap();
        bounds.set_width(width(self.prefs.sidebar_width));
        if self.dialog_open() || self.settings_open || !ui.is_enabled() {
            self.sidebar.divider = Divider::default();
        } else if ui.ctx().current_pass_index() == 0
            && ui.input(|input| {
                self.sidebar.divider.input(
                    &input.events,
                    input.time,
                    bounds,
                    max,
                    &mut self.prefs.sidebar_width,
                )
            })
        {
            self.preserve_preferences();
        }
        let edge = egui::Panel::left("filewiz-places")
            .exact_size(width(self.prefs.sidebar_width))
            .resizable(false)
            .frame(egui::Frame::new().fill(colors().bg).inner_margin(8))
            .show_inside(ui, |ui| self.sidebar(ui))
            .response
            .rect;
        let grip = Rect::from_center_size(edge.right_center(), vec2(12.0, edge.height()));
        let response = ui
            .interact(
                grip,
                ui.id().with("filewiz-divider"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text("Drag to resize the sidebar. Double-click to reset.");
        let active = self.sidebar.divider.origin.is_some() || response.hovered();
        if active {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            ui.painter()
                .vline(edge.right() - 1.0, edge.y_range(), (2.0, colors().accent));
        }
        let grip = Rect::from_center_size(edge.right_center() - vec2(2.5, 0.0), vec2(3.0, 36.0));
        ui.painter().rect_filled(
            grip,
            2.0,
            if active {
                colors().accent
            } else {
                colors().muted
            },
        );
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        if let Some(result) =
            self.sidebar
                .update(ui.ctx(), &mut self.drives, self.prefs.show_hidden)
        {
            self.sidebar_result(result);
        }
        let tab = self.tab();
        if !self.sidebar.verify
            && !self.choosing()
            && !tab.busy
            && tab.listing.as_ref().is_some_and(|l| l.archive.is_none())
            && !super::is_trash(&tab.path)
            && self.sidebar.last_path.as_ref() != Some(&tab.path)
        {
            let folder = tab.path.clone();
            self.sidebar.last_path = Some(folder.clone());
            if !self.sidebar.places.pause
                && let Err(message) = self.sidebar.change(|places| places.visit(folder))
            {
                self.status = Some((message, true));
            }
        }
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("filewiz-places-list")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut tree = Tree {
                    app: self,
                    action: &mut action,
                };
                if !self.prefs.favorites.is_empty() {
                    heading(ui, "Favorites");
                }
                for pin in self.sidebar.places.favorites(&self.prefs.favorites) {
                    let name = if pin.alias.is_empty() {
                        path_label(&pin.path).into_owned()
                    } else {
                        pin.alias
                    };
                    tree.row(ui, &pin.path, &name, Icon::Folder, 0, true);
                }
                heading(ui, "Places");
                for entry in &self.places {
                    let icon = match entry.label.as_str() {
                        "Documents" => Icon::Document,
                        "Pictures" => Icon::Image,
                        "Music" => Icon::Audio,
                        "Videos" => Icon::Video,
                        _ => Icon::Folder,
                    };
                    tree.row(ui, &entry.path, &entry.label, icon, 0, false);
                }
                #[cfg(target_os = "linux")]
                if !self.choosing()
                    && let Some(trash) = crate::file_ops::trash::root()
                {
                    tree.row(ui, &trash, "Trash", Icon::Trash, 0, false);
                }
                heading(ui, "Drives");
                for drive in &self.drives {
                    tree.row(ui, &drive.path, &drive.label, Icon::Drive, 0, false);
                }
                if !self.sidebar.verify && !self.choosing() {
                    tree.shortcuts(ui);
                }
            });
        if self.sidebar.divider.consumed {
            return;
        }
        let Some(action) = action else {
            return;
        };
        let change = match action {
            Action::ShowConnections => {
                self.sidebar.show_connections = !self.sidebar.show_connections;
                return;
            }
            Action::ShowRecent => {
                self.sidebar.recent_open = !self.sidebar.recent_open;
                return;
            }
            Action::ClearRecent => self.sidebar.change(|s| s.recent.clear()),
            Action::PauseRecent => self.sidebar.change(|s| s.pause = !s.pause),
            Action::Forget(address) => self.sidebar.change(|s| s.servers.retain(|a| *a != address)),
            Action::PinOrder(pins) => self.sidebar.change(|s| s.pins = pins),
            Action::Edit(pin) => {
                self.sidebar.prompt = Some(Question::Rename(pin));
                return;
            }
            Action::Connect(address) => {
                if address.is_empty() {
                    self.sidebar.network();
                } else {
                    self.sidebar.prompt = Some(Question::Connect(address, Vec::new()));
                }
                return;
            }
            Action::Eject(path) => {
                self.sidebar.prompt = Some(Question::Eject(path));
                return;
            }
            Action::Error(error) => Err(error),
            Action::Pin(path) => {
                self.toggle_favorite(&path);
                return;
            }
            Action::Unpin(path) => {
                self.toggle_favorite(&path);
                if self.prefs.is_favorite(&path) {
                    return;
                }
                self.sidebar
                    .change(|s| s.pins.retain(|pin| pin.path != path))
            }
            Action::Open(path) => {
                self.status = None;
                if path == self.tab().path {
                    self.tab_mut().refresh();
                } else {
                    self.tab_mut().navigate(path);
                }
                Ok(())
            }
            Action::Tab(path) => {
                self.new_tab(path);
                Ok(())
            }
            Action::Toggle(path) => {
                self.sidebar.expand(ui.ctx(), path);
                Ok(())
            }
        };
        if let Err(message) = change {
            self.status = Some((message, true));
        }
    }
}

fn heading(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(
        fonts::weight(ui.ctx(), title, fonts::LABEL)
            .size(12.0)
            .color(colors().muted),
    );
    ui.add_space(3.0);
}

struct Tree<'a> {
    app: &'a Browser,
    action: &'a mut Option<Action>,
}

const TREE_LABEL_INSET: f32 = 23.0;

fn tree_body(mut row: Rect, level: usize) -> Rect {
    let indent = (level as f32 * 14.0).min((row.width() - 100.0).max(0.0));
    row.min.x += indent + 19.0; // Reserve the disclosure arrow.
    row
}

fn tree_status(ui: &mut Ui, level: usize, label: &str) -> egui::Response {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
    cell_text(
        ui,
        tree_body(row, level),
        label,
        TREE_LABEL_INSET,
        colors().muted,
        false,
    );
    response
}

impl Tree<'_> {
    fn row(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        label: &str,
        icon: Icon,
        level: usize,
        favorite: bool,
    ) {
        let branch = self.app.sidebar.expanded.get(path);
        let drive = self.app.sidebar.storage.get(path);
        let demo_drive = self.app.sidebar.verify && drive.is_some();
        let height = if drive.is_some() {
            if self.app.prefs.compact { 29.0 } else { 34.0 }
        } else if self.app.prefs.compact {
            24.0
        } else {
            28.0
        };
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        if branch.is_none() && !ui.is_rect_visible(rect) {
            return;
        }
        let body = tree_body(rect, level);
        let active = self.app.tab().path == path;
        let colors = colors();
        // Keep the text, disclosure arrow and glyph at the exact same baseline
        // in folders and drives. Only the capacity bar extends the device row.
        let y = rect.top() + if self.app.prefs.compact { 12.0 } else { 14.0 };
        let navigate = ui.interact(
            body,
            ui.next_auto_id().with((path, favorite)),
            Sense::click(),
        );
        if active || navigate.hovered() || navigate.has_focus() {
            ui.painter()
                .rect_filled(rect, 5.0, if active { colors.active } else { colors.hover });
        }
        if active {
            ui.painter().vline(
                rect.left(),
                rect.top() + 4.0..=rect.bottom() - 4.0,
                (2.0, colors.accent),
            );
        }
        if !super::is_trash(path) {
            let chevron = Rect::from_center_size(pos2(body.left() - 9.0, y), vec2(18.0, 21.0));
            let expand = ui.interact(
                chevron,
                navigate.id.with("expand"),
                if demo_drive {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            let glyph = if branch.is_some() {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let stroke = if expand.hovered() {
                colors.accent
            } else {
                colors.muted
            };
            icons::paint(
                ui.painter(),
                Rect::from_center_size(chevron.center(), vec2(12.0, 12.0)),
                glyph,
                stroke,
                stroke,
            );
            if !demo_drive
                && expand
                    .on_hover_text(if branch.is_some() {
                        "Collapse folder"
                    } else {
                        "Expand folder"
                    })
                    .clicked()
            {
                *self.action = Some(Action::Toggle(path.to_owned()));
            }
            if !demo_drive {
                file_drag::target(ui, &navigate, path);
            }
        }
        let mut line = body;
        line.min.y = y - 12.0;
        line.max.y = y + 12.0;
        let at = pos2(body.left() + 11.0, y);
        let mut tooltip = format!("{label}\n{}", path.display());
        if let Some(drive) = drive {
            let kind = match drive.device {
                Device::Local => "Local disk",
                Device::Removable => "Removable",
                Device::Network => "Network",
            };
            let capacity = drive.space.map_or_else(
                || {
                    if drive.pending {
                        "Checking space…".into()
                    } else {
                        "Space unavailable".into()
                    }
                },
                |s| format!("{} free of {}", size(s.free), size(s.total)),
            );
            tooltip = format!("{}  {kind}\n{capacity}", path.display());
            paint_drive(ui, drive, body, at);
            let mut title = format!("{label}  {kind}");
            if let Some(space) = drive.space {
                let free = format!("{} free", size(space.free));
                let font = fonts::font(ui.ctx(), 11.0, fonts::REGULAR);
                let caption = ui.painter().layout_no_wrap(free, font, colors.muted);
                let start = line.right() - caption.size().x - 5.0;
                let width = start - line.left() - TREE_LABEL_INSET;
                if width >= 28.0 {
                    if ui
                        .painter()
                        .layout_no_wrap(
                            title.clone(),
                            fonts::font(ui.ctx(), 12.0, fonts::LABEL),
                            colors.text,
                        )
                        .size()
                        .x
                        > width - 6.0
                    {
                        title = label.to_owned();
                    }
                    line.max.x = start;
                    ui.painter().galley(
                        pos2(start, y - caption.size().y * 0.5),
                        caption,
                        colors.muted,
                    );
                }
            }
            cell_text(ui, line, &title, TREE_LABEL_INSET, colors.text, true);
        } else {
            let tint = self
                .app
                .sidebar
                .places
                .pins
                .iter()
                .find(|pin| favorite && pin.path == path)
                .map_or(colors.accent, |pin| pin.tint.color());
            icons::paint(
                ui.painter(),
                Rect::from_center_size(at, vec2(16.0, 16.0)),
                icon,
                tint,
                tint,
            );
            cell_text(ui, line, label, TREE_LABEL_INSET, colors.text, true);
        }
        navigate
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tooltip));
        if navigate.clicked() && !demo_drive {
            *self.action = Some(Action::Open(path.to_owned()));
        }
        let navigate = navigate.on_hover_text(tooltip);
        if !demo_drive {
            navigate.context_menu(|ui| {
                self.menu(ui, path, favorite, drive.map(|d| d.device));
            });
        }
        if let Some(branch) = branch {
            let child_level = level + 1;
            match branch {
                Some(Ok(children)) => {
                    for child in &children.folders {
                        self.row(
                            ui,
                            &child.path,
                            &child.label,
                            Icon::Folder,
                            child_level,
                            false,
                        );
                    }
                    if children.limited {
                        tree_status(ui, child_level, "Open to see more");
                    } else if children.folders.is_empty() {
                        tree_status(ui, child_level, "No subfolders");
                    }
                }
                Some(Err(error)) => {
                    tree_status(ui, child_level, "Unavailable").on_hover_text(error);
                }
                None => {
                    tree_status(ui, child_level, "Loading…");
                }
            }
        }
    }
}

fn paint_drive(ui: &Ui, drive: &Drive, body: Rect, at: egui::Pos2) {
    let colors = colors();
    let icon = |glyph| {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(at, vec2(16.0, 16.0)),
            glyph,
            colors.accent,
            colors.accent,
        )
    };
    match drive.device {
        Device::Local => icon(Icon::Drive),
        Device::Network => icon(Icon::Network),
        Device::Removable => {
            let painter = ui.painter();
            let stroke = (1.5, colors.accent);
            let case = Rect::from_center_size(at + vec2(0.0, 2.5), vec2(10.0, 11.0));
            painter.rect_stroke(case, 2.0, stroke, egui::StrokeKind::Inside);
            painter.rect_stroke(
                Rect::from_center_size(at - vec2(0.0, 5.0), vec2(6.0, 5.0)),
                0.5,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment([at + vec2(-1.0, 4.0), at + vec2(1.0, 4.0)], stroke);
        }
    }
    if let Some(space) = drive.space {
        let start = pos2(body.left() + TREE_LABEL_INSET, body.bottom() - 6.0);
        let bar = Rect::from_min_size(start, vec2((body.right() - 5.0 - start.x).max(1.0), 3.0));
        let used = space.used();
        let fill = if used >= 0.9 {
            colors.warning
        } else {
            colors.accent
        };
        ui.painter().rect_filled(bar, 1.5, colors.line);
        if used > 0.0 {
            ui.painter().rect_filled(
                Rect::from_min_size(start, vec2(bar.width() * used, bar.height())),
                1.5,
                fill,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_child_labels_indent_one_level_until_space_runs_out() {
        let label_x = |width, level| {
            let row = Rect::from_min_size(pos2(7.0, 0.0), vec2(width, 19.0));
            tree_body(row, level).left() + TREE_LABEL_INSET
        };
        assert_eq!(label_x(216.0, 5), label_x(216.0, 4) + 14.0);
        assert_eq!(label_x(156.0, 5), label_x(156.0, 4));
        assert_eq!(label_x(90.0, 5), label_x(90.0, 0));
    }

    #[test]
    fn divider_resizes_in_one_frame_and_ignores_a_drag_started_in_the_list() {
        let bounds = Rect::from_min_size(pos2(7.0, 100.0), vec2(200.0, 450.0));
        let button = |x, pressed| egui::Event::PointerButton {
            pos: pos2(x, 210.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut divider = Divider::default();
        let mut width = Some(200);
        assert!(divider.input(
            &[
                button(207.0, true),
                egui::Event::PointerMoved(pos2(290.0, 210.0)),
                button(335.0, false)
            ],
            0.0,
            bounds,
            400.0,
            &mut width
        ));
        assert_eq!(width, Some(328));
        assert!(divider.consumed);
        assert!(divider.origin.is_none());
        assert!(!divider.input(
            &[button(380.0, true), button(207.0, false)],
            1.0,
            bounds,
            400.0,
            &mut width
        ));
        assert_eq!(width, Some(328));
        assert!(!divider.consumed);
        let bounds = Rect::from_min_size(bounds.min, vec2(328.0, 450.0));
        let click = [button(335.0, true), button(335.0, false)];
        assert!(!divider.input(&click, 2.0, bounds, 400.0, &mut width));
        assert!(divider.input(&click, 2.2, bounds, 400.0, &mut width));
        assert_eq!(width, None);
    }
}
