use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, Key, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use wiz_ui::{
    Button, Dialog, Empty, Header, Notice, Product, SearchField, fonts,
    icons::{self, Icon},
};

use super::model::{Column, Row};
use super::{ADDRESS_ID, Action, Browser, FILTER_ID, MAX_TABS, Prompt};
use super::{archive_ui, viewer_math};
use crate::catalog::{Entry, Kind};
use crate::file_ops::Operation;
use wiz_base::size::size;

fn colors() -> wiz_ui::Palette {
    wiz_ui::theme::current(Product::FileWiz)
}
const ROW_HEIGHT: f32 = 31.0;
const COMPACT_ROW_HEIGHT: f32 = 24.0;

impl Browser {
    pub(super) fn render(&mut self, ui: &mut Ui) {
        #[cfg(target_os = "linux")]
        let title = self.choosing.as_ref().map(|choose| choose.title.clone());
        #[cfg(not(target_os = "linux"))]
        let title: Option<String> = None;
        let header = Header::new(Product::FileWiz);
        let header = match &title {
            Some(title) => header.title(title),
            None => header,
        };
        header.window().show_inside(ui, |bar| {
            if title.is_some() {
                return;
            }
            bar.leading(|ui| self.tab_bar(ui));
            bar.trailing(|ui| {
                if ui
                    .add(Button::icon(Icon::Settings, "Settings (Ctrl+,)"))
                    .clicked()
                {
                    self.settings_open = true;
                }
            });
        });
        egui::Panel::top("filewiz-navigation")
            .frame(panel(colors().panel, 8))
            .show_inside(ui, |ui| self.navigation_bar(ui));
        egui::Panel::top("filewiz-actions")
            .frame(panel(colors().bg, 6))
            .show_inside(ui, |ui| self.actions_bar(ui));
        // Drawn first, so the buttons of the answer are lowest.
        #[cfg(target_os = "linux")]
        if self.choosing.is_some() {
            egui::Panel::bottom("filewiz-choose")
                .frame(panel(colors().panel, 9))
                .show_inside(ui, |ui| self.choose_row(ui));
        }
        egui::Panel::bottom("filewiz-status")
            .frame(panel(colors().bg, 7))
            .show_inside(ui, |ui| self.status_bar(ui));
        self.sidebar_panel(ui);
        if self.prefs.show_preview
            && (!self.split_enabled()
                || ui.available_width() >= 760.0
                || ui.available_height() >= 480.0)
        {
            if ui.available_width() >= 680.0 {
                let width = (ui.available_width() * 0.34).clamp(240.0, 320.0);
                egui::Panel::right("filewiz-preview")
                    .exact_size(width)
                    .frame(panel(colors().bg, 11))
                    .show_inside(ui, |ui| self.preview_pane(ui));
            } else {
                let height = (ui.available_height() * 0.42).clamp(95.0, 200.0);
                egui::Panel::bottom("filewiz-preview-bottom")
                    .exact_size(height)
                    .frame(panel(colors().bg, 9))
                    .show_inside(ui, |ui| self.preview_pane(ui));
            }
        } else {
            self.preview.hide();
        }
        egui::CentralPanel::default()
            .frame(panel(colors().panel, 13))
            .show_inside(ui, |ui| self.panes_listing(ui));
        if self.operating {
            // The worker can still be about to begin, so look again soon.
            ui.request_repaint_after(std::time::Duration::from_millis(100));
            if self.copying.visible(ui.ctx()) {
                self.copying.show_in_corner(ui.ctx());
            }
        }
        self.quick_layer(ui.ctx());
        self.ask_for_locked_list();
        self.show_archive_dialogs(ui.ctx());
        self.show_used_by(ui.ctx());
        self.show_prompt(ui.ctx());
        self.sidebar_dialog(ui.ctx());
        self.commands_ui(ui.ctx());
        self.history_ui(ui.ctx());
        self.tools_ui(ui.ctx());
        self.transfers_ui(ui.ctx());
        #[cfg(target_os = "linux")]
        self.show_trash_question(ui.ctx());
        #[cfg(target_os = "linux")]
        if let Some(properties) = &mut self.properties
            && !properties.show(ui.ctx())
        {
            self.properties = None;
        }
        #[cfg(target_os = "linux")]
        self.show_replace_question(ui.ctx());
        self.show_settings(ui.ctx());
    }

    fn preview_pane(&mut self, ui: &mut Ui) {
        let selection = &self.tab().selection;
        if self.inside().is_some() {
            self.preview.hide();
            ui.label("Press Space to look at a file in an archive.");
            return;
        }
        let path = if self.quick_is_open() {
            // Nothing new is read while quick look lies over this.
            self.preview.selected()
        } else if selection.len() == 1 {
            selection.iter().next().cloned()
        } else {
            None
        };
        self.preview.show(ui, path.as_deref());
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        let mut switch = None;
        let mut close = None;
        ui.horizontal(|ui| {
            let space = (ui.available_width() - 86.0).max(80.0);
            egui::ScrollArea::horizontal()
                .id_salt("filewiz-tab-strip")
                .max_width(space)
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, tab) in self.tabs.iter().enumerate() {
                            ui.push_id(tab.id, |ui| {
                                let (response, close_clicked) =
                                    folder_tab(ui, tab, index == self.active, self.tabs.len() > 1);
                                if tab.listing.as_ref().is_some_and(|l| l.archive.is_none())
                                    && !super::is_trash(&tab.path)
                                {
                                    super::file_drag::target(ui, &response, &tab.path);
                                }
                                if close_clicked || response.middle_clicked() {
                                    close = Some(index);
                                } else if response.clicked() {
                                    switch = Some(index);
                                }
                                response.on_hover_text(tab.path.to_string_lossy());
                            });
                        }
                    });
                });
            if ui
                .add_enabled(
                    self.tabs.len() < MAX_TABS,
                    Button::icon(Icon::Plus, "New tab (Ctrl+T)"),
                )
                .clicked()
            {
                self.new_tab(self.tab().path.clone());
            }
        });
        if let Some(index) = close {
            self.close_tab(index);
        } else if let Some(index) = switch {
            self.switch_tab(index);
        }
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        use wiz_ui::settings::{SettingsPage, SettingsWindow, settings_card, settings_view};

        if !self.settings_open {
            return;
        }
        let mut state = std::mem::take(&mut self.settings);
        const PAGES: &[SettingsPage<'_>] = &[
            SettingsPage {
                id: "appearance",
                title: "Appearance",
                keywords: &["preview pane", "compact rows", "density"],
            },
            SettingsPage {
                id: "folders",
                title: "Folders",
                keywords: &["hidden items", "hidden files", "new window"],
            },
        ];
        let close = SettingsWindow::new().size(610.0, 390.0).show(ctx, |ui| {
            settings_view(ui, &mut state, PAGES, |ui, id| match id {
                "appearance" => settings_card(ui, "Folder view", None, |ui| {
                    let preview =
                        wiz_ui::switch(ui, &mut self.prefs.show_preview, "Preview pane (Alt+P)");
                    let compact = wiz_ui::switch(ui, &mut self.prefs.compact, "Compact rows");
                    if preview.changed() || compact.changed() {
                        self.preserve_preferences();
                    }
                }),
                "folders" => settings_card(ui, "Browsing", None, |ui| {
                    if wiz_ui::switch(ui, &mut self.prefs.show_hidden, "Show hidden items")
                        .changed()
                    {
                        self.update_hidden();
                    }
                    if ui
                        .add(Button::secondary(Icon::Open, "New window (Ctrl+N)"))
                        .clicked()
                    {
                        self.new_window();
                    }
                }),
                _ => {}
            });
        });
        self.settings = state;
        self.settings_open = !close;
    }

    fn navigation_bar(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.horizontal(|ui| {
            if icon_button(
                ui,
                Icon::Back,
                "Back (Alt+Left)",
                !self.tab().back.is_empty(),
                31.0,
            )
            .clicked()
            {
                self.tab_mut().go_back();
            }
            if icon_button(
                ui,
                Icon::Forward,
                "Forward (Alt+Right)",
                !self.tab().forward.is_empty(),
                31.0,
            )
            .clicked()
            {
                self.tab_mut().go_forward();
            }
            if icon_button(
                ui,
                Icon::Up,
                "Up one folder (Alt+Up)",
                self.tab().path.parent().is_some(),
                31.0,
            )
            .clicked()
            {
                self.up();
            }
            if icon_button(ui, Icon::Refresh, "Refresh (F5)", true, 31.0).clicked() {
                self.sidebar.refresh();
                self.tab_mut().refresh();
            }

            ui.add_space(6.0);
            let filter_width = (ui.available_width() * 0.26).clamp(150.0, 218.0);
            let address_width = (ui.available_width() - filter_width - 12.0).max(100.0);
            let id = egui::Id::new(ADDRESS_ID);
            let shortcut = ui.data_mut(|data| data.remove_temp::<bool>(id).unwrap_or_default())
                || !self.dialog_open()
                    && !self.settings_open
                    && !self.quick_is_open()
                    && ui.memory(|memory| memory.allows_interaction(ui.layer_id()))
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::CTRL, Key::L)
                            || input.consume_key(egui::Modifiers::ALT, Key::D)
                    });
            let focused = ui.memory(|memory| memory.has_focus(id));
            // Render a portable fixture address in verification screenshots. Use the actual
            // path for navigation so the probe can still exercise the file browser.
            let mut fixture_address = String::new();
            if self.probe.is_some() {
                let part = path_label(&self.tab().path);
                fixture_address = if cfg!(windows) {
                    format!("C:\\Wiz Demo\\{part}")
                } else {
                    format!("/home/demo/{part}")
                };
            }
            if !focused && !shortcut {
                let current = if self.probe.is_some() {
                    Path::new(&fixture_address)
                } else {
                    &self.tab().path
                };
                if let Some(folder) = super::navigation::breadcrumbs(ui, address_width, current) {
                    if folder == current {
                        self.tab_mut().restore_address();
                        ui.data_mut(|data| data.insert_temp(id, true));
                        ui.ctx().request_repaint();
                    } else {
                        let destination = folder.to_owned();
                        self.status = None;
                        self.tab_mut().navigate(destination);
                    }
                }
            } else {
                if shortcut {
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                let value = if self.probe.is_some() {
                    &mut fixture_address
                } else {
                    &mut self.tab_mut().address
                };
                let address = ui.add_sized(
                    [address_width, wiz_ui::CONTROL_HEIGHT],
                    wiz_ui::text_edit(ui, value).id(id).hint_text("Folder path"),
                );
                if (shortcut || address.gained_focus())
                    && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
                {
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(value.chars().count()),
                        )));
                    state.store(ui.ctx(), id);
                    ui.ctx().request_repaint();
                }
                if address.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    #[cfg(windows)]
                    let path = PathBuf::from(self.tab().address.trim().trim_matches('"'));
                    #[cfg(target_os = "linux")]
                    let path = typed_path(&self.tab().path, &self.tab().address);
                    if path.is_absolute() {
                        self.status = None;
                        self.tab_mut().navigate(path);
                    } else {
                        let example = if cfg!(windows) { "C:\\Users" } else { "/home" };
                        let hint = format!("Enter an absolute path, such as {example}.");
                        self.status = Some((hint, true));
                        address.request_focus();
                    }
                } else if address.lost_focus() || ui.input(|input| input.key_pressed(Key::Escape)) {
                    address.surrender_focus();
                    self.tab_mut().restore_address();
                    ui.ctx().request_repaint();
                }
            }
            ui.add_space(2.0);
            let filter = SearchField::new(&mut self.tab_mut().filter, "Filename or #tag");
            if ui
                .add(filter.id(egui::Id::new(FILTER_ID)).width(filter_width))
                .on_hover_text("Filter this folder (Ctrl+F). Try #review or #review invoice.")
                .changed()
            {
                let tab = self.tab_mut();
                tab.clear_selection();
                tab.reveal = Some(0);
            }
        });
    }

    fn actions_bar(&mut self, ui: &mut Ui) {
        #[cfg(target_os = "linux")]
        if self.choosing.is_some() {
            return self.choose_actions(ui);
        }
        let mut clicked = None;
        let available = self.available();
        let count = self.tab().selection.len();
        let full = ui.available_width() >= 880.0;
        #[cfg(target_os = "linux")]
        if super::is_trash(&self.tab().path) {
            return self.trash_bar(ui);
        }
        if self.inside().is_some() {
            return self.archive_bar(ui);
        }
        ui.horizontal(|ui| {
            for action in Action::TOOLBAR {
                let enabled = action.enabled(count, available);
                let tooltip = format!("{} ({})", action.label(), action.shortcut());
                let response = if matches!(action, Action::NewFolder) || full {
                    ui.add_enabled(
                        enabled,
                        if matches!(action, Action::NewFolder) {
                            Button::primary(action_icon(action), action.label())
                        } else {
                            Button::quiet(action_icon(action), action.label())
                        },
                    )
                    .on_hover_text(&tooltip)
                    .on_disabled_hover_text(&tooltip)
                } else {
                    ui.add_enabled(enabled, Button::icon(action_icon(action), &tooltip))
                };
                if response.clicked() {
                    clicked = Some(action);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let path = self.tab().path.clone();
                let pinned = self.prefs.is_favorite(&path);
                let label = if pinned {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                };
                let icon = if pinned { Icon::Check } else { Icon::Plus };
                let enabled = pinned || (self.tab().listing.is_some() && !self.tab().busy);
                let pin = if full {
                    labeled_button(
                        ui,
                        icon,
                        if pinned { "Unpin folder" } else { "Pin folder" },
                        enabled,
                        pinned,
                    )
                    .on_hover_text(label)
                } else {
                    icon_button(ui, icon, label, enabled, 32.0)
                };
                if pin.clicked() {
                    self.toggle_favorite(&path);
                }
                self.view_menu(ui, full);
            });
        });
        if let Some(action) = clicked {
            self.action(action);
        }
    }

    pub(super) fn view_menu(&mut self, ui: &mut Ui, full: bool) {
        let button = Button::quiet(Icon::View, "View");
        let button = if full { button } else { button.icon_only() };
        let selected = !self.tab().selection.is_empty();
        let mut look = false;
        let mut pane = false;
        wiz_ui::button::menu(ui, button, |ui| {
            if !self.choosing() {
                self.views.menu(ui);
                self.panes_menu(ui);
                ui.separator();
                ui.menu_button("Tools", |ui| self.utilities_menu(ui));
                ui.separator();
            }
            look = ui
                .add_enabled(selected, egui::Button::new("Quick look   Space"))
                .clicked();
            pane = ui
                .add(egui::Button::selectable(
                    self.prefs.show_preview,
                    "Preview pane   Alt+P",
                ))
                .clicked();
            if look || pane {
                ui.close();
            }
        });
        if look {
            self.quick_open(ui.ctx());
        } else if pane {
            self.toggle_preview();
        }
    }

    fn utilities_menu(&mut self, ui: &mut Ui) {
        if contextwiz::item(ui, "Commands…", "Ctrl+Shift+P", true) {
            self.command_palette();
        }
        if contextwiz::item(ui, "Search files…", "F3", true) {
            self.search_files();
        }
        if contextwiz::item(ui, "Filter by tag…", "", true) {
            self.filter_tags();
        }
        if contextwiz::item(ui, "Transfers", "Ctrl+J", true) {
            self.transfer_center();
        }
        if contextwiz::item(ui, "Undo", "Ctrl+Z", !self.operating) {
            self.undo();
        }
        if !super::is_trash(&self.tab().path) && self.inside().is_none() {
            if contextwiz::item(ui, "Folder sizes", "", true) {
                self.folder_sizes();
            }
            if contextwiz::item(ui, "Open in TermWiz", "", true) {
                self.terminal_here();
            }
        }
    }

    fn background_menu(&mut self, ui: &mut Ui) {
        if self.choosing() {
            return;
        }
        contextwiz::menu(ui, |ui| {
            if self.inside().is_none() && !super::is_trash(&self.tab().path) {
                for action in [Action::NewFolder, Action::Paste] {
                    if contextwiz::item(ui, action.label(), action.shortcut(), self.available()) {
                        self.action(action);
                    }
                }
            }
            if contextwiz::item(ui, "Refresh", "F5", true) {
                self.tab_mut().refresh();
                self.sidebar.refresh();
            }
            contextwiz::separator(ui);
            self.utilities_menu(ui);
        });
    }

    fn row_menu(&self, response: &Response, row: &Row, intent: &mut Option<ListIntent>) {
        response.context_menu(|ui| {
            contextwiz::menu(ui, |ui| {
                let tab = self.tab();
                let path = &row.entry.path;
                let selected = tab.selection.contains(path);
                let inside = self.inside().is_some();
                let trash = super::is_trash(&tab.path);
                let available = self.available();
                let choosing = self.choosing();
                let folder = row.entry.kind == Kind::Folder;
                let count = if selected { tab.selection.len() } else { 1 };
                if contextwiz::item(ui, "Open", "Enter", available && count == 1) {
                    *intent = Some(ListIntent::Open(row.entry.clone()));
                }
                if folder
                    && !choosing
                    && contextwiz::item(
                        ui,
                        "Open in new tab",
                        "",
                        available && self.tabs.len() < MAX_TABS,
                    )
                {
                    *intent = Some(ListIntent::NewTab(path.clone()));
                }
                if contextwiz::item(ui, "Quick look", "Space", available) {
                    *intent = Some(ListIntent::Look(path.clone()));
                }
                if choosing {
                    return;
                }
                if !inside
                    && !trash
                    && viewer_math::counts(path, folder)
                    && contextwiz::item(ui, "View", "Ctrl+Enter", available)
                {
                    *intent = Some(ListIntent::View(path.clone()));
                }
                #[cfg(target_os = "linux")]
                if trash {
                    if contextwiz::item(ui, "Put back", "", available) {
                        *intent = Some(ListIntent::PutBack(path.clone()));
                    }
                    if contextwiz::item(ui, "Delete forever", "Delete", available) {
                        *intent = Some(ListIntent::Menu(path.clone(), Action::Recycle));
                    }
                }
                if !inside {
                    contextwiz::separator(ui);
                    for action in [
                        Action::Cut,
                        Action::Copy,
                        Action::Paste,
                        Action::Rename,
                        Action::Recycle,
                        Action::Properties,
                    ] {
                        if trash && !matches!(action, Action::Copy | Action::Properties) {
                            continue;
                        }
                        if matches!(action, Action::Rename) && count > 1 {
                            if contextwiz::item(ui, "Batch rename…", "F2", available) {
                                *intent =
                                    Some(ListIntent::Run(path.clone(), Browser::batch_rename));
                            }
                        } else if contextwiz::item(
                            ui,
                            action.label(),
                            action.shortcut(),
                            action.enabled(count, available),
                        ) {
                            *intent = Some(ListIntent::Menu(path.clone(), action));
                        }
                    }
                }
                if trash {
                    return;
                }
                let menu = archive_ui::Menu {
                    entry: &row.entry,
                    inside,
                    count,
                    available,
                };
                if let Some(extra) = archive_ui::menu(ui, &menu) {
                    *intent = Some(ListIntent::Extra(path.clone(), extra));
                }
                if inside {
                    return;
                }
                contextwiz::separator(ui);
                if contextwiz::item(ui, "Tag selection…", "Ctrl+Shift+T", available) {
                    *intent = Some(ListIntent::Run(path.clone(), Browser::tag_selection));
                }
                if folder && count == 1 {
                    if contextwiz::item(ui, "Folder sizes", "", available) {
                        *intent = Some(ListIntent::Run(path.clone(), Browser::folder_sizes));
                    }
                    if contextwiz::item(ui, "Open in TermWiz", "", available) {
                        *intent = Some(ListIntent::Run(path.clone(), Browser::terminal_here));
                    }
                }
                if available {
                    let paths = if selected {
                        let mut v = tab.selection.iter().cloned().collect::<Vec<_>>();
                        v.sort();
                        v
                    } else {
                        vec![path.clone()]
                    };
                    #[cfg(windows)]
                    let owner = self.owner;
                    #[cfg(not(windows))]
                    let owner = 0;
                    if let Some(result) = contextwiz::native_menu(ui, &paths, owner) {
                        *intent = Some(ListIntent::Native(result));
                    }
                }
            })
        });
    }

    pub(super) fn listing(&mut self, ui: &mut Ui) {
        let row_height = if self.prefs.compact {
            COMPACT_ROW_HEIGHT
        } else {
            ROW_HEIGHT
        };
        let reveal = self.tab_mut().reveal.take();
        let tab = &self.tabs[self.active];
        if let Some(error) = &tab.error {
            let _ = Notice::error(error).show(ui);
            self.archive_failed(ui);
            return;
        }
        let Some(listing) = &tab.listing else {
            ui.label(egui::RichText::new("Loading folder…").color(colors().muted));
            return;
        };
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
        let mut views = std::mem::take(&mut self.views);
        let geo = views.geometry(ui, row_height, tab.id);
        let trash = super::is_trash(&tab.path);
        let header = views.header(ui, &geo, tab.sort, trash);
        views.pictures.poll(ui.ctx());
        let mut selected_paths = None;
        let mut clear = false;
        let multi = !self.choosing() && self.available();
        let body = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let background = ui.interact(
            body,
            ui.id().with(("filewiz-blank", tab.id)),
            Sense::click(),
        );
        let looked_at = self.quick.as_ref().map(|quick| quick.at.as_path());
        let mut row_at = None;
        let mut intent = None;
        let visible = listing.filtered(&tab.filter);
        let available = self.available();
        let draggable = self.can_drag();
        if visible.is_empty() {
            let (icon, message) = match (tab.filter.trim().is_empty(), trash) {
                (false, _) => (Icon::Search, "No items match this filter."),
                (true, true) => (Icon::Trash, "The trash is empty."),
                (true, false) => (Icon::Folder, "This folder has no visible items."),
            };
            let _ = Empty::new(icon, message, "").show(ui);
        } else {
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("filewiz-rows", tab.id, tab.revision, geo.tile))
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: false,
                    ..Default::default()
                })
                .auto_shrink([false, false]);
            let pitch = geo.height + ui.spacing().item_spacing.y;
            if let Some(index) = reveal {
                let top = ((index / geo.stride) as f32 * pitch
                    - (ui.available_height() - pitch) * 0.5)
                    .max(0.0);
                scroll = scroll.vertical_scroll_offset(top);
            }
            scroll.show_rows(
                ui,
                geo.height,
                visible.len().div_ceil(geo.stride),
                |ui, range| {
                    let origin = ui.max_rect().min - vec2(0.0, range.start as f32 * pitch);
                    let first = range.start * geo.stride;
                    let limit = (range.end * geo.stride).min(visible.len());
                    if multi {
                        views.area.start(
                            ui,
                            self.gesture.origin,
                            &geo,
                            origin,
                            visible.len(),
                            &tab.selection,
                        );
                    }
                    for (index, &row) in visible.iter().enumerate().take(limit).skip(first) {
                        let selected = tab.selection.contains(&row.entry.path);
                        let cursor = tab.cursor.as_ref() == Some(&row.entry.path);
                        let rect = geo.cell(origin, index, pitch);
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let image = views.pictures.get(
                            ui.ctx(),
                            row,
                            geo.tile && listing.archive.is_none() && !trash,
                        );
                        let tag = self.commands.tag_color(&row.entry.path);
                        let response = file_row(ui, row, &geo, rect, index, selected, cursor);
                        paint_entry(ui, rect, row, &geo, image.as_ref(), tag);
                        let response = if let Some(label) = self.commands.tag_label(&row.entry.path)
                        {
                            response.on_hover_text(format!("{} · {label}", row.entry.label))
                        } else {
                            response.on_hover_text(&row.entry.label)
                        };
                        if draggable && row.entry.kind == Kind::Folder {
                            super::file_drag::target(ui, &response, &row.entry.path);
                        }
                        if draggable
                            && self.gesture.origin.is_some_and(|p| {
                                response.rect.intersect(ui.clip_rect()).contains(p)
                            })
                        {
                            super::file_drag::begin(ui.ctx(), &row.entry.path, tab, &visible);
                            if !selected {
                                intent =
                                    Some(ListIntent::Select(row.entry.path.clone(), false, false));
                            }
                        }
                        if looked_at == Some(row.entry.path.as_path()) {
                            row_at = Some(response.rect);
                        }
                        if available && response.double_clicked() {
                            intent = Some(ListIntent::Open(row.entry.clone()));
                        } else if response.clicked() {
                            let mods = ui.input(|input| input.modifiers);
                            intent = Some(ListIntent::Select(
                                row.entry.path.clone(),
                                mods.ctrl,
                                mods.shift,
                            ));
                        } else if response.secondary_clicked() && !selected {
                            intent = Some(ListIntent::Select(row.entry.path.clone(), false, false));
                        }
                        self.row_menu(&response, row, &mut intent);
                    }
                    if multi {
                        selected_paths = views.area.select(
                            ui,
                            Rect::from_min_size(origin, ui.max_rect().size()),
                            &geo,
                            &visible,
                        );
                    }
                },
            );
        }
        if background.clicked() && !ui.input(|i| i.modifiers.ctrl || i.modifiers.shift) {
            clear = true;
        }
        self.views = views;
        if let Some(paths) = selected_paths {
            let last = visible
                .iter()
                .rev()
                .find(|row| paths.contains(&row.entry.path))
                .map(|row| row.entry.path.clone());
            let tab = self.tab_mut();
            if tab.selection != paths {
                tab.cursor = last;
                tab.anchor = tab.cursor.clone();
                tab.selection = paths;
                ui.ctx().request_repaint();
            }
        } else if clear {
            self.tab_mut().clear_selection();
        }
        background.context_menu(|ui| self.background_menu(ui));
        self.row_at = row_at;
        if let Some(column) = header {
            let tab = self.tab_mut();
            tab.set_sort(column);
            tab.reveal = Some(0);
        }
        if let Some(intent) = intent {
            ui.ctx().request_repaint();
            match intent {
                ListIntent::Run(path, callback) => {
                    if !self.tab().selection.contains(&path) {
                        self.select_path(path, false, false);
                    }
                    callback(self);
                }
                ListIntent::Native(result) => match result {
                    Ok(()) => self.tab_mut().refresh(),
                    Err(error) => self.status = Some((error, true)),
                },
                ListIntent::Select(path, ctrl, shift) => self.select_path(path, ctrl, shift),
                ListIntent::Open(entry) => self.activate(entry),
                ListIntent::NewTab(path) => self.new_tab(path),
                ListIntent::View(path) => self.view(path),
                ListIntent::Look(path) => {
                    if !self.tab().selection.contains(&path) {
                        self.select_path(path, false, false);
                    }
                    self.quick_open(ui.ctx());
                }
                #[cfg(target_os = "linux")]
                ListIntent::PutBack(path) => {
                    if !self.tab().selection.contains(&path) {
                        self.select_path(path, false, false);
                    }
                    self.put_back();
                }
                ListIntent::Extra(path, extra) => {
                    if !self.tab().selection.contains(&path) {
                        self.select_path(path.clone(), false, false);
                    }
                    self.extra(extra, Some(&path));
                }
                ListIntent::Menu(path, action) => {
                    if !self.tab().selection.contains(&path) {
                        self.select_path(path, false, false);
                    }
                    self.action(action);
                }
            }
        }
    }

    fn status_bar(&self, ui: &mut Ui) {
        let tab = self.tab();
        let summary = match &tab.listing {
            Some(listing) => {
                let mut summary = format!(
                    "{}  ·  {}",
                    counted(listing.folders, "folder"),
                    counted(listing.rows.len() - listing.folders, "file")
                );
                if !tab.selection.is_empty() {
                    let mut files = 0;
                    let mut bytes = 0_u64;
                    for row in &listing.rows {
                        if row.entry.kind != Kind::Folder && tab.selection.contains(&row.entry.path)
                        {
                            files += 1;
                            bytes = bytes.saturating_add(row.bytes);
                        }
                    }
                    let n = tab.selection.len();
                    summary.push_str(&format!("  ·  {n} selected"));
                    if files > 0 {
                        let amount = size(bytes);
                        if files == n {
                            summary.push_str(&format!(" ({amount})"));
                        } else {
                            summary.push_str(&format!(" ({amount} in files)"));
                        }
                    }
                }
                if let Some(free) = self.sidebar.free_space(&tab.path) {
                    summary.push_str(&format!("  ·  {} free", size(free)));
                }
                if !tab.filter.trim().is_empty() {
                    summary.push_str(&format!(
                        "  ·  {} matching",
                        listing.filtered(&tab.filter).len()
                    ));
                }
                if listing.limited {
                    summary.push_str("  ·  Listing limited");
                }
                if listing.skipped > 0 {
                    summary.push_str(&format!("  ·  {} unavailable", listing.skipped));
                }
                summary
            }
            None if tab.busy => "Reading folder…".into(),
            None => "Folder unavailable".into(),
        };
        ui.horizontal(|ui| {
            if tab.busy || self.operating {
                ui.add(egui::Spinner::new().size(12.0));
            }
            let width = if self.status.is_some() {
                ui.available_width() * 0.53
            } else {
                ui.available_width()
            };
            ui.add_sized(
                vec2(width, 16.0),
                egui::Label::new(
                    egui::RichText::new(&summary)
                        .size(12.0)
                        .color(colors().muted),
                )
                .halign(egui::Align::LEFT)
                .truncate(),
            )
            .on_hover_text(summary);
            if let Some((status, error)) = &self.status {
                let color = if *error {
                    colors().danger
                } else {
                    colors().accent
                };
                ui.separator();
                ui.add(
                    egui::Label::new(egui::RichText::new(status).size(12.0).color(color))
                        .truncate(),
                )
                .on_hover_text(status);
            }
        });
    }

    fn show_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.prompt.take() else {
            return;
        };
        let focus = std::mem::take(&mut self.prompt_focus);
        let (title, yes) = match &prompt {
            Prompt::New { .. } => ("New folder", "Create"),
            Prompt::Rename { .. } => ("Rename", "Rename"),
            Prompt::Recycle { .. } if cfg!(windows) => {
                ("Move to Recycle Bin", "Move to Recycle Bin")
            }
            Prompt::Recycle { .. } => ("Move to Trash", "Move to Trash"),
            Prompt::CopyDrop { .. } => ("Copy dropped items", "Copy here"),
        };
        let text = match &prompt {
            Prompt::Recycle { label, .. } => label.clone(),
            Prompt::CopyDrop { paths, .. } if paths.len() == 1 => {
                "Copy 1 dropped item to this folder?".to_owned()
            }
            Prompt::CopyDrop { paths, .. } => {
                format!("Copy {} dropped items to this folder?", paths.len())
            }
            _ => String::new(),
        };
        let dialog = Dialog::new(title, &text).yes(yes).width(374.0);
        let answer = match &mut prompt {
            Prompt::New { name, .. } | Prompt::Rename { name, .. } => {
                let ready = !name.trim().is_empty();
                dialog.ready(ready).show_with(ctx, |ui| {
                    let field = ui.add(
                        wiz_ui::text_edit(ui, name)
                            .hint_text("Name")
                            .desired_width(f32::INFINITY),
                    );
                    if focus {
                        field.request_focus();
                        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(name.chars().count()),
                                )));
                            state.store(ui.ctx(), field.id);
                        }
                    }
                })
            }
            Prompt::Recycle { .. } => dialog.danger().show(ctx),
            Prompt::CopyDrop { destination, .. } => dialog.show_with(ctx, |ui| {
                ui.label(
                    egui::RichText::new(destination.to_string_lossy())
                        .monospace()
                        .color(colors().muted),
                );
            }),
        };
        if answer == Some(false) {
            return;
        }
        // The name can have changed in the frame of the answer.
        let ready = match &prompt {
            Prompt::New { name, .. } | Prompt::Rename { name, .. } => !name.trim().is_empty(),
            _ => true,
        };
        let submit = ready && answer == Some(true);
        if submit {
            let operation = match prompt {
                Prompt::New { parent, name } => Operation::NewFolder { parent, name },
                Prompt::Rename { path, name } => Operation::Rename { path, name },
                Prompt::Recycle { paths, .. } => Operation::Recycle { paths },
                Prompt::CopyDrop { paths, destination } => Operation::Transfer {
                    paths,
                    destination,
                    cut: false,
                },
            };
            self.operate(operation, true);
        } else {
            self.prompt = Some(prompt);
        }
    }
}

enum ListIntent {
    Run(PathBuf, fn(&mut Browser)),
    Native(Result<(), String>),
    Select(PathBuf, bool, bool),
    Open(Entry),
    NewTab(PathBuf),
    Menu(PathBuf, Action),
    Extra(PathBuf, archive_ui::Extra),
    Look(PathBuf),
    View(PathBuf),
    #[cfg(target_os = "linux")]
    PutBack(PathBuf),
}

fn action_icon(action: Action) -> Icon {
    match action {
        Action::Open => Icon::Open,
        Action::NewFolder => Icon::Plus,
        Action::Cut => Icon::Extract,
        Action::Copy => Icon::Copy,
        Action::Paste => Icon::Add,
        Action::Rename => Icon::Edit,
        Action::Recycle => Icon::Trash,
        Action::Properties => Icon::Info,
    }
}

fn file_row(
    ui: &mut Ui,
    row: &Row,
    geo: &super::views::Geometry,
    rect: Rect,
    index: usize,
    selected: bool,
    cursor: bool,
) -> Response {
    let response = ui.interact(rect, ui.id().with(&row.entry.path), Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.entry.label)
    });
    let colors = colors();
    if selected || response.hovered() || (!geo.tile && index.is_multiple_of(2)) {
        let fill = if selected || response.hovered() {
            colors.active
        } else {
            colors.surface
        };
        ui.painter().rect_filled(rect, 5.0, fill);
    }
    if selected || cursor || response.has_focus() {
        if geo.tile {
            ui.painter()
                .rect_stroke(rect, 5.0, (1.5, colors.accent), egui::StrokeKind::Inside);
        } else {
            ui.painter().vline(
                rect.left() + 1.0,
                rect.top() + 5.0..=rect.bottom() - 5.0,
                Stroke::new(2.0_f32, colors.accent),
            );
        }
    }
    response
}

fn artwork(ui: &Ui, row: &Row, rect: Rect, image: Option<&egui::TextureHandle>) {
    if let Some(texture) = image {
        let dimensions = texture.size_vec2();
        // Do not magnify a 32 px association icon to the size of a photograph.
        let ratio = (rect.width() / dimensions.x)
            .min(rect.height() / dimensions.y)
            .min(1.25);
        let image = Rect::from_center_size(rect.center(), dimensions * ratio);
        ui.painter().image(
            texture.id(),
            image,
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        let icon = if row.entry.kind == Kind::Folder {
            Icon::Folder
        } else {
            file_icon(&row.entry.path)
        };
        let edge = rect.width().min(rect.height()).min(49.0);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), vec2(edge, edge)),
            icon,
            colors().accent,
            colors().accent,
        );
    }
}

fn paint_entry(
    ui: &Ui,
    rect: Rect,
    row: &Row,
    geo: &super::views::Geometry,
    image: Option<&egui::TextureHandle>,
    tag: Option<Color32>,
) {
    if geo.tile {
        let mut picture = rect.shrink(8.0);
        picture.max.y -= 27.0;
        artwork(ui, row, picture, image);
        let mut caption = rect;
        caption.min.y = rect.bottom() - 30.0;
        if let Some(color) = tag {
            ui.painter()
                .circle_filled(pos2(caption.left() + 10.0, caption.center().y), 4.0, color);
        }
        let inset: f32 = if tag.is_some() { 20.0 } else { 6.0 };
        let font = fonts::font(ui.ctx(), 12.0, fonts::REGULAR);
        let measured = ui
            .painter()
            .layout_no_wrap(row.entry.label.clone(), font, colors().text);
        cell_text(
            ui,
            caption,
            &row.entry.label,
            inset.max((caption.width() - measured.size().x) * 0.5),
            colors().text,
            false,
        );
        return;
    }
    for &(column, start, end) in &geo.columns {
        let cell = Rect::from_x_y_ranges(rect.left() + start..=rect.left() + end, rect.y_range());
        match column {
            Column::Name => {
                let icon = Rect::from_center_size(
                    pos2(cell.left() + 18.0, cell.center().y),
                    vec2(18.0, 18.0),
                );
                if icon.right() < cell.right() {
                    artwork(ui, row, icon, image);
                }
                if let Some(color) = tag {
                    ui.painter().circle_filled(
                        pos2(cell.left() + 36.0, cell.center().y),
                        4.0,
                        color,
                    );
                }
                cell_text(
                    ui,
                    cell,
                    &row.entry.label,
                    if tag.is_some() { 46.0 } else { 34.0 },
                    colors().text,
                    false,
                );
            }
            Column::Modified => {
                cell_text(ui, cell, &row.modified_label, 10.0, colors().muted, false)
            }
            Column::Kind => cell_text(ui, cell, &row.file_type, 10.0, colors().muted, false),
            Column::Size if row.entry.kind != Kind::Folder => {
                cell_text(ui, cell, &size(row.bytes), 10.0, colors().muted, false)
            }
            Column::Size => {}
        }
    }
}

pub(super) fn cell_text(
    ui: &Ui,
    cell: Rect,
    text: &str,
    inset: f32,
    color: Color32,
    heading: bool,
) {
    let clip = Rect::from_min_max(
        pos2(cell.left() + inset, cell.top()),
        pos2(cell.right() - 6.0, cell.bottom()),
    );
    if clip.width() <= 0.0 {
        return;
    }
    let font = fonts::font(
        ui.ctx(),
        12.0,
        if heading {
            fonts::LABEL
        } else {
            fonts::REGULAR
        },
    );
    let job = egui::text::LayoutJob {
        text: text.to_owned(),
        sections: vec![egui::text::LayoutSection {
            leading_space: 0.0,
            byte_range: 0..text.len(),
            format: egui::TextFormat {
                font_id: font,
                color,
                ..Default::default()
            },
        }],
        wrap: egui::text::TextWrapping {
            max_width: clip.width(),
            max_rows: 1,
            break_anywhere: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let painter = ui.painter().with_clip_rect(clip);
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(clip.left(), clip.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}

fn folder_tab(
    ui: &mut Ui,
    tab: &super::model::Tab,
    active: bool,
    closable: bool,
) -> (Response, bool) {
    let colors = colors();
    let title = path_label(&tab.path);
    let width = if closable { 152.0 } else { 128.0 };
    let (id, rect) = ui.allocate_space(vec2(width, 33.0));
    let mut body = rect;
    if closable {
        body.max.x -= 28.0;
    }
    let response = ui.interact(body, id, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            active,
            &title,
        )
    });
    let fill = if active {
        colors.active
    } else if response.hovered() || response.has_focus() {
        colors.hover
    } else {
        colors.surface
    };
    let painter = ui.painter();
    let corners = egui::CornerRadius {
        nw: 7,
        ne: 7,
        sw: 2,
        se: 2,
    };
    painter.rect_filled(rect, corners, fill);
    let border = if response.has_focus() {
        colors.accent
    } else {
        colors.line
    };
    painter.rect_stroke(rect, corners, (1.0, border), egui::StrokeKind::Inside);
    if active {
        painter.hline(
            rect.x_range().shrink(2.0),
            rect.bottom() - 1.0,
            (2.0, colors.accent),
        );
    }
    let icon = if super::is_trash(&tab.path) {
        Icon::Trash
    } else if tab.listing.as_ref().is_some_and(|l| l.archive.is_some()) {
        Icon::Archive
    } else {
        Icon::Folder
    };
    let tint = if active { colors.accent } else { colors.muted };
    paint_icon(ui, pos2(rect.left() + 17.0, rect.center().y), icon, tint);
    cell_text(ui, body, &title, 32.0, colors.text, active);
    let close_clicked = closable && {
        let center = pos2(rect.right() - 16.0, rect.center().y);
        let area = Rect::from_center_size(center, vec2(23.0, 23.0));
        let close = ui.interact(area, id.with("close"), Sense::click());
        let label = "Close tab (Ctrl+W)";
        close.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        let highlighted = close.hovered() || close.has_focus();
        if highlighted {
            painter.rect_filled(area, 5.0, colors.line);
        }
        paint_icon(
            ui,
            center,
            Icon::Close,
            if highlighted {
                colors.text
            } else {
                colors.muted
            },
        );
        close.on_hover_text(label).clicked()
    };
    (response, close_clicked)
}

pub(super) fn path_label(path: &Path) -> std::borrow::Cow<'_, str> {
    if super::is_trash(path) {
        return "Trash".into();
    }
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

pub(super) fn file_icon(path: &Path) -> Icon {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "rs" | "js" | "ts" | "py" | "ps1" | "json" | "toml" | "yml" | "html" | "css" => Icon::Code,
        "bmp" | "png" | "jpg" | "jpeg" | "webp" | "gif" => Icon::Image,
        "mp4" | "mkv" | "mov" => Icon::Video,
        "mp3" | "wav" | "flac" => Icon::Audio,
        "zip" | "7z" | "gz" | "tar" | "rar" => Icon::Archive,
        "exe" | "msi" => Icon::Application,
        "csv" | "xls" | "xlsx" => Icon::Table,
        "txt" | "md" | "pdf" | "doc" | "docx" => Icon::Document,
        _ => Icon::File,
    }
}

fn counted(count: usize, noun: &str) -> String {
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{end}")
}

/// Panels draw one line between each other, so the frame has none.
fn panel(fill: Color32, margin: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(egui::Margin::same(margin))
}

pub(super) fn paint_icon(ui: &Ui, at: egui::Pos2, icon: Icon, color: Color32) {
    icons::paint(
        ui.painter(),
        Rect::from_center_size(at, vec2(17.0, 17.0)),
        icon,
        color,
        color,
    );
}

fn click_area(ui: &mut Ui, size: egui::Vec2, label: &str, enabled: bool) -> Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (_, response) = ui.allocate_exact_size(size, Sense::click());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
        response
    })
    .inner
}

fn icon_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, size: f32) -> Response {
    let response = click_area(ui, vec2(size, size), label, enabled);
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(response.rect, 6.0, colors().active);
    }
    let color = if enabled {
        colors().text
    } else {
        colors().muted.gamma_multiply(0.55)
    };
    paint_icon(ui, response.rect.center(), icon, color);
    response.on_hover_text(label).on_disabled_hover_text(label)
}

fn labeled_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool, selected: bool) -> Response {
    let side = ui.layout().main_dir() == egui::Direction::TopDown;
    let font = fonts::font(ui.ctx(), 12.0, fonts::LABEL);
    let width = if side {
        ui.available_width()
    } else {
        ui.painter()
            .layout_no_wrap(label.to_string(), font.clone(), colors().text)
            .size()
            .x
            + 41.0
    };
    let response = click_area(ui, vec2(width, 31.0), label, enabled);
    if selected || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(response.rect, 6.0, colors().active);
    }
    let color = if enabled {
        colors().text
    } else {
        colors().muted.gamma_multiply(0.55)
    };
    let rect = response.rect;
    paint_icon(
        ui,
        pos2(rect.left() + 16.0, rect.center().y),
        icon,
        if side { colors().accent } else { color },
    );
    cell_text(ui, rect, label, 30.0, color, true);
    response
}

/// The folder an address means. An unedited address keeps the exact path, which
/// matters for names that are not UTF-8; spaces can be part of a real name.
#[cfg(target_os = "linux")]
fn typed_path(current: &Path, text: &str) -> PathBuf {
    if text == current.to_string_lossy() || (text == "Trash" && super::is_trash(current)) {
        return current.to_owned();
    }
    if text.trim_start().starts_with("trash:") || text.trim_start().starts_with("file://") {
        return super::addressed(PathBuf::from(text.trim()));
    }
    // Look on disk only when trimming would change something.
    let trimmed = text.trim().trim_matches('"');
    let text = if trimmed != text && Path::new(text).is_dir() {
        text
    } else {
        trimmed
    };
    if let Some(rest) = text.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
        && let Some(home) = crate::native::home()
    {
        return home.join(rest.trim_start_matches('/'));
    }
    PathBuf::from(text)
}
