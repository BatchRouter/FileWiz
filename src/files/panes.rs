//! A split view is a pair of existing tabs. Their IDs survive closing other
//! tabs, and toolbar commands still operate on the focused tab.
use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Context, Key, Modifiers, Ui, UiBuilder, vec2};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wiz_base::folders::{self, Base};

use super::model::{Column, Sort, Tab};
use super::{Browser, MAX_TABS, file_drag, is_trash, ui::path_label, watch};

const MAX_LAYOUTS: usize = 200;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Workspace {
    // Turning an option off removes its stored paths from the next save.
    session: Option<Session>,
    folders: Option<Vec<Folder>>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Session {
    tabs: Vec<PathBuf>,
    active: usize,
    pair: Option<[usize; 2]>,
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|s| !s.contains('\0'))
}

impl Session {
    fn valid(&self) -> bool {
        self.active < self.tabs.len()
            && self.tabs.len() <= MAX_TABS
            && self.tabs.iter().all(|p| valid_path(p))
            && self.pair.is_none_or(|[left, right]| {
                left != right
                    && left < self.tabs.len()
                    && right < self.tabs.len()
                    && [left, right].contains(&self.active)
            })
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Folder {
    path: PathBuf,
    column: String,
    ascending: bool,
    layout: Value,
}

impl Folder {
    fn sort(&self) -> Sort {
        Sort {
            column: Column::ALL
                .into_iter()
                .find(|c| c.label() == self.column)
                .unwrap_or(Column::Name),
            ascending: self.ascending,
        }
    }
}

#[derive(Default)]
pub(super) struct Panes {
    profile: Option<PathBuf>,
    saved: Workspace,
    stored: Workspace,
    started: bool,
    // Ctrl+N and "show in folder" windows leave the startup session alone.
    session_owner: bool,
    pair: Option<[u64; 2]>,
    focus: u64,
    displayed: Option<(u64, PathBuf)>,
    pending: bool,
    watcher: Option<watch::Watcher>,
}

impl Panes {
    pub fn new(verify: bool) -> Self {
        if verify {
            return Self::default();
        }
        let profile = folders::base(Base::Local).map(|p| p.join("FileWiz/workspace.json"));
        let saved = profile.as_deref().map(Workspace::read).unwrap_or_default();
        Self {
            profile,
            stored: saved.clone(),
            saved,
            session_owner: std::env::args_os().skip(1).all(|arg| arg == "--files"),
            ..Self::default()
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.pending = false;
        let Some(profile) = &self.profile else {
            return Ok(());
        };
        let parent = profile.parent().ok_or("Missing FileWiz settings folder.")?;
        // A second window can change its own views or disable restoration.
        // Merge only this window's edits to avoid reviving cleared paths.
        let mut latest = Workspace::read(profile);
        latest.merge(&self.stored, &self.saved);
        let bytes = serde_json::to_vec(&latest).map_err(|error| error.to_string())?;
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        wiz_base::save::replace(profile, &bytes).map_err(|error| error.to_string())?;
        self.saved = latest;
        self.stored = self.saved.clone();
        Ok(())
    }
}

impl Workspace {
    fn merge(&mut self, before: &Self, edited: &Self) {
        let toggle = before.session.is_some() != edited.session.is_some();
        if toggle || self.session.is_some() && before.session != edited.session {
            self.session = edited.session.clone();
        }
        if before.folders.is_some() != edited.folders.is_some() {
            self.folders.clone_from(&edited.folders);
        } else if let Some(changes) = &edited.folders
            && self.folders.is_some()
        {
            for folder in changes.iter().rev() {
                if before.folder(&folder.path) != Some(folder) {
                    self.remember(folder.clone());
                }
            }
        }
    }

    fn read(path: &Path) -> Self {
        let Some(mut profile) = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
        else {
            return Self::default();
        };
        profile.session = profile.session.filter(Session::valid);
        if let Some(folders) = &mut profile.folders {
            folders.retain(|f| valid_path(&f.path));
            folders.truncate(MAX_LAYOUTS);
        }
        profile
    }

    fn folder(&self, path: &Path) -> Option<&Folder> {
        self.folders.as_ref()?.iter().find(|f| f.path == path)
    }

    fn remember(&mut self, folder: Folder) -> bool {
        let Some(folders) = &mut self.folders else {
            return false;
        };
        if !valid_path(&folder.path) || folders.contains(&folder) {
            return false;
        }
        folders.retain(|f| f.path != folder.path);
        folders.insert(0, folder);
        folders.truncate(MAX_LAYOUTS);
        true
    }
}

impl Browser {
    fn restore_session(&mut self) {
        if !self.panes.session_owner {
            return;
        }
        let Some(session) = &self.panes.saved.session else {
            return;
        };
        // Loading goes through the normal listing workers, including offline shares.
        let mut tabs = Vec::new();
        for path in &session.tabs {
            tabs.push(Tab::new(
                self.next_tab,
                path.clone(),
                self.prefs.show_hidden,
                Sort::default(),
            ));
            self.next_tab += 1;
        }
        self.tabs = tabs;
        self.active = session.active;
        self.panes.pair = session.pair.map(|indices| indices.map(|i| self.tabs[i].id));
        self.panes.focus = self.tab().id;
    }

    fn session(&self) -> Session {
        Session {
            tabs: self.tabs.iter().map(|t| t.path.clone()).collect(),
            active: self.active,
            pair: self.pane_indices(),
        }
    }

    fn save_workspace(&mut self) {
        if let Err(message) = self.panes.save() {
            self.status = Some((
                format!("Could not save folder views and tabs. {message}"),
                true,
            ));
        }
    }

    fn pane_indices(&self) -> Option<[usize; 2]> {
        let [left, right] = self.panes.pair?;
        let index = |id| self.tabs.iter().position(|tab| tab.id == id);
        Some([index(left)?, index(right)?])
    }

    // Clicking an unrelated tab replaces only the focused side of the pair.
    fn sync_pair(&mut self) {
        let id = self.tab().id;
        if let Some(mut pair) = self.panes.pair {
            if !pair.contains(&id) {
                let slot = usize::from(pair[1] == self.panes.focus);
                pair[slot] = id;
                self.panes.pair = Some(pair);
            }
            if self.pane_indices().is_none() {
                self.panes.pair = None;
            }
        }
        self.panes.focus = id;
    }

    pub(super) fn split_enabled(&self) -> bool {
        self.panes.pair.is_some()
    }

    pub(super) fn toggle_split(&mut self) {
        if self.choosing() {
            return;
        }
        if self.panes.pair.take().is_some() {
            return;
        }
        let current = self.tab().id;
        let other = if self.tabs.len() == 1 {
            let index = self.active;
            self.new_tab(self.tab().path.clone());
            let other = self.tab().id;
            self.switch_tab(index);
            other
        } else {
            self.tabs[(self.active + 1) % self.tabs.len()].id
        };
        self.panes.pair = Some([current, other]);
        self.panes.focus = current;
    }

    pub(super) fn focus_other(&mut self) {
        if let Some([left, right]) = self.pane_indices() {
            self.switch_tab(if self.active == left { right } else { left });
            self.panes.focus = self.tab().id;
        }
    }

    pub(super) fn panes_menu(&mut self, ui: &mut Ui) {
        if self.choosing() {
            return;
        }
        let split = self.split_enabled();
        if ui
            .add(egui::Button::selectable(split, "Dual pane   Ctrl+Shift+S"))
            .clicked()
        {
            self.toggle_split();
            ui.close();
        }
        if split && ui.button("Focus other pane   F6").clicked() {
            self.focus_other();
            ui.close();
        }
        let restore = self.panes.saved.session.is_some();
        if ui
            .add(egui::Button::selectable(restore, "Restore tabs on startup"))
            .on_hover_text("Reopen tabs and panes when FileWiz starts without a folder.")
            .clicked()
        {
            self.panes.session_owner = true;
            self.panes.saved.session = (!restore).then(|| self.session());
            self.save_workspace();
        }
        let remember = self.panes.saved.folders.is_some();
        if ui
            .add(egui::Button::selectable(
                remember,
                "Remember views by folder",
            ))
            .on_hover_text(
                "Save the layout and sort order for each folder. Turn off to clear these views.",
            )
            .clicked()
        {
            self.panes.saved.folders = (!remember).then(Vec::new);
            self.panes.displayed = None;
            if !remember {
                self.remember_view();
            }
            self.save_workspace();
        }
        ui.separator();
    }

    pub(super) fn panes_tick(&mut self, ctx: &Context) {
        if self.choosing() {
            return;
        }
        if !self.panes.started {
            self.panes.started = true;
            self.restore_session();
        }
        self.sync_pair();
        if !self.settings_open
            && !self.dialog_open()
            && !self.quick_is_open()
            && !Self::text_focused(ctx)
            && !egui::Popup::is_any_open(ctx)
        {
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::S)) {
                self.toggle_split();
                ctx.request_repaint();
            } else if self.panes.pair.is_some()
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6))
            {
                self.focus_other();
                ctx.request_repaint();
            }
        }
        self.apply_folder();
        self.watch_other_pane(ctx);
        if self.panes.session_owner && self.panes.saved.session.is_some() {
            let snapshot = self.session();
            if snapshot.valid() && self.panes.saved.session.as_ref() != Some(&snapshot) {
                self.panes.saved.session = Some(snapshot);
                self.panes.pending = true;
            }
        }
        if self.panes.pending && !ctx.input(|i| i.pointer.any_down()) {
            self.save_workspace();
        }
    }

    fn watch_other_pane(&mut self, ctx: &Context) {
        let Some([a, b]) = self.pane_indices() else {
            self.panes.watcher = None;
            return;
        };
        let other = if self.active == a { b } else { a };
        let tab = &mut self.tabs[other];
        if self.watcher.is_none() {
            self.panes.watcher = None;
            return;
        }
        if self.panes.watcher.is_none() {
            self.panes.watcher = watch::Watcher::spawn(ctx).ok();
        }
        let Some(watcher) = &self.panes.watcher else {
            return;
        };
        watcher.follow(&tab.path);
        if !self.operating
            && self.prompt.is_none()
            && !tab.busy
            && !ctx.input(|i| i.pointer.any_down())
            && watcher.take_change()
        {
            tab.queued = true;
            tab.busy = true;
            tab.error = None;
        }
    }

    fn remember_view(&mut self) {
        if self.panes.saved.folders.is_none()
            || self.inside().is_some()
            || self.tab().error.is_some()
        {
            return;
        }
        let sort = self.tab().sort;
        let folder = Folder {
            path: self.tab().path.clone(),
            column: sort.column.label().to_owned(),
            ascending: sort.ascending,
            layout: self.views.layout(),
        };
        if self.panes.saved.remember(folder) {
            self.panes.pending = true;
        }
    }

    fn apply_folder(&mut self) {
        if self.panes.saved.folders.is_none()
            || self
                .panes
                .displayed
                .as_ref()
                .is_some_and(|(id, path)| *id == self.tab().id && *path == self.tab().path)
        {
            return;
        }
        let path = self.tab().path.clone();
        let saved = self.panes.saved.folder(&path);
        let sort = saved.map(Folder::sort).unwrap_or_default();
        self.views
            .apply_layout(saved.map(|f| &f.layout).unwrap_or(&Value::Null));
        let tab = self.tab_mut();
        if tab.sort != sort {
            tab.sort = sort;
            if let Some(listing) = &mut tab.listing {
                listing.sort(sort);
            }
        }
        self.panes.displayed = Some((self.tab().id, path));
    }

    pub(super) fn panes_listing(&mut self, ui: &mut Ui) {
        if self.choosing() {
            self.listing(ui);
            return;
        }
        self.sync_pair();
        self.apply_folder();
        if let Some(indices) = self.pane_indices() {
            self.split_listing(ui, indices);
        } else {
            self.draw_listing(ui);
        }
        if self.panes.pending && !ui.input(|i| i.pointer.any_down()) {
            ui.ctx().request_repaint();
        }
    }

    fn draw_listing(&mut self, ui: &mut Ui) {
        let path = self.tab().path.clone();
        self.listing(ui);
        // Opening a folder happens in listing(). Never save the old view under
        // the name of the folder the user just entered.
        if self.tab().path == path {
            self.remember_view();
        }
    }

    fn split_listing(&mut self, ui: &mut Ui, indices: [usize; 2]) {
        let bounds = ui.available_rect_before_wrap();
        let mut rects = [bounds; 2];
        let stroke = (
            1.0_f32,
            wiz_ui::theme::current(wiz_ui::Product::FileWiz).line,
        );
        if bounds.width() < 510.0 {
            rects[0].max.y = bounds.center().y - 6.0;
            rects[1].min.y = bounds.center().y + 6.0;
            ui.painter()
                .hline(bounds.x_range(), bounds.center().y, stroke);
        } else {
            rects[0].max.x = bounds.center().x - 6.0;
            rects[1].min.x = bounds.center().x + 6.0;
            ui.painter()
                .vline(bounds.center().x, bounds.y_range(), stroke);
        }
        // Focus the originating pane before handling a drag, even if the pointer
        // has already crossed the divider by the end of this frame.
        if !self.settings_open
            && !self.dialog_open()
            && !self.quick_is_open()
            && !egui::Popup::is_any_open(ui.ctx())
            && let Some(pos) = ui.input(|input| {
                input.raw.events.iter().find_map(|event| match event {
                    egui::Event::PointerButton {
                        pos, pressed: true, ..
                    } => Some(*pos),
                    _ => None,
                })
            })
            && let Some(side) = rects.iter().position(|r| r.contains(pos))
        {
            self.switch_tab(indices[side]);
            self.panes.focus = self.tab().id;
            self.apply_folder();
            ui.ctx().request_repaint();
        }
        let active = self.active;
        let other = usize::from(indices[0] == active);
        // Draw the focused pane last so its quick-look anchor survives.
        let focus_layout = self.views.layout();
        self.active = indices[other];
        self.apply_folder();
        self.draw_pane(ui, rects[other], false);
        self.active = active;
        self.views.apply_layout(&focus_layout);
        self.panes.displayed = Some((self.tab().id, self.tab().path.clone()));
        self.draw_pane(ui, rects[1 - other], true);
    }

    fn draw_pane(&mut self, parent: &mut Ui, rect: egui::Rect, focused: bool) {
        let mut ui = parent.new_child(
            UiBuilder::new()
                .id_salt(("filewiz-pane", self.tab().id))
                .max_rect(rect),
        );
        ui.shrink_clip_rect(rect);
        let tab = self.tab();
        let colors = wiz_ui::theme::current(wiz_ui::Product::FileWiz);
        let (header, response) =
            ui.allocate_exact_size(vec2(rect.width(), 27.0), egui::Sense::click());
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            if focused {
                (2.0_f32, colors.accent)
            } else {
                (1.0_f32, colors.line)
            },
        );
        let name = path_label(&tab.path);
        super::ui::cell_text(
            &ui,
            header,
            &name,
            7.0,
            if focused { colors.accent } else { colors.text },
            true,
        );
        if tab.listing.as_ref().is_some_and(|l| l.archive.is_none())
            && !is_trash(&tab.path)
            && !tab.busy
        {
            file_drag::target(&ui, &response, &tab.path);
            if !focused {
                let body = ui.interact(
                    ui.available_rect_before_wrap(),
                    ui.id().with("drop"),
                    egui::Sense::hover(),
                );
                file_drag::target(&ui, &body, &tab.path);
            }
        }
        response.on_hover_text(tab.path.to_string_lossy());
        ui.add_space(4.0);
        self.draw_listing(&mut ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_window_cannot_revive_cleared_layouts_or_tabs() {
        let root = std::env::temp_dir();
        let original = Workspace {
            session: Some(Session {
                tabs: vec![root.clone()],
                active: 0,
                pair: None,
            }),
            folders: Some(Vec::new()),
        };
        let mut other = original.clone();
        other.session.as_mut().unwrap().tabs.push(root.clone());
        other.remember(Folder {
            path: root,
            column: Column::Name.label().to_owned(),
            ascending: true,
            layout: Value::Null,
        });
        let mut cleared = Workspace::default();
        cleared.merge(&original, &other);
        assert!(cleared.session.is_none());
        assert!(cleared.folders.is_none());
    }

    #[test]
    fn dropping_on_the_other_pane_opens_confirmation_for_its_folder() {
        use super::super::{Prompt, model::Listing};
        let ctx = Context::default();
        crate::configure_ui(&ctx, true);
        let root = std::env::temp_dir();
        let other = root.join("destination");
        let mut browser = Browser::new(root.clone(), 0, &ctx, true).unwrap();
        browser.toggle_split();
        browser.tabs[1].navigate(other.clone());
        for tab in &mut browser.tabs {
            tab.apply_listing(Ok(Listing {
                rows: Vec::new(),
                folders: 0,
                limited: false,
                skipped: 0,
                archive: None,
            }));
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1080., 660.),
            )),
            events: vec![egui::Event::PointerMoved(egui::pos2(840., 170.))],
            dropped_files: vec![egui::DroppedFile {
                path: Some(root.join("example.txt")),
                ..Default::default()
            }],
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            browser.prepare_drop(ui.ctx());
            browser.panes_listing(ui);
            browser.finish_drop(ui.ctx());
        });
        assert_eq!(browser.active, 0);
        assert!(
            matches!(browser.prompt, Some(Prompt::CopyDrop{destination, ..}) if destination == other)
        );
    }

    #[test]
    fn closing_a_tab_preserves_only_valid_pairs() {
        let ctx = Context::default();
        let root = std::env::temp_dir();
        let mut browser = Browser::new(root.clone(), 0, &ctx, true).unwrap();
        browser.toggle_split();
        assert_eq!(browser.pane_indices(), Some([0, 1]));
        browser.focus_other();
        assert_eq!(browser.active, 1);
        browser.sync_pair();
        browser.new_tab(root.join("work"));
        browser.sync_pair();
        assert_eq!(browser.pane_indices(), Some([0, 2]));
        browser.close_tab(1);
        browser.sync_pair();
        assert_eq!(browser.pane_indices(), Some([0, 1]));
        browser.close_tab(0);
        browser.sync_pair();
        assert_eq!(browser.pane_indices(), None);
    }

    #[test]
    fn repeated_folders_keep_independent_views_and_restore_both_sides() {
        let ctx = Context::default();
        let root = std::env::temp_dir();
        let mut browser = Browser::new(root.clone(), 0, &ctx, true).unwrap();
        browser.toggle_split();
        browser.panes.saved.folders = Some(Vec::new());
        browser.panes.session_owner = true;
        browser.panes.saved.session = Some(browser.session());
        let saved = serde_json::to_vec(&browser.panes.saved).unwrap();
        browser.panes.saved = serde_json::from_slice(&saved).unwrap();
        browser.restore_session();
        assert_eq!(browser.pane_indices(), Some([0, 1]));
        assert_eq!(browser.tabs[0].path, browser.tabs[1].path);
        browser.apply_folder();
        browser.tab_mut().set_sort(Column::Size);
        browser
            .views
            .apply_layout(&serde_json::json!({"grid":true}));
        browser.remember_view();
        browser.tab_mut().navigate(root.join("elsewhere"));
        browser.apply_folder();
        assert!(!browser.views.grid());
        assert!(browser.tab().sort == Sort::default());
        browser.tab_mut().go_back();
        browser.apply_folder();
        assert!(browser.views.grid());
        assert!(browser.tab().sort.column == Column::Size);
        assert!(browser.panes.profile.is_none());
    }

    #[test]
    fn reject_invalid_session_indices_and_relative_paths() {
        let mut session = Session {
            tabs: vec![std::env::temp_dir(), std::env::temp_dir()],
            active: 0,
            pair: Some([0, 1]),
        };
        assert!(session.valid());
        session.pair = Some([0, 2]);
        assert!(!session.valid());
        session.pair = None;
        session.tabs[1] = "relative".into();
        assert!(!session.valid());
    }
}
