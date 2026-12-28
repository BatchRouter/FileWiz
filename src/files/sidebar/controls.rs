use super::{
    Action, Browser, Device, MAX_TABS, Question, ResultItem, Tint, Tree, colors, network,
    path_label,
};
use std::path::Path;

use eframe::egui::{self, Ui};
use wiz_ui::{Dialog, icons::Icon};

impl Browser {
    pub(in crate::files) fn sidebar_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut question) = self.sidebar.prompt.take() else {
            return;
        };
        let answer = match &mut question {
            Question::Rename(pin) => {
                let folder = pin.path.to_string_lossy();
                Dialog::new("Customize favorite", &folder)
                    .yes("Save")
                    .width(408.0)
                    .show_with(ctx, |ui| {
                        ui.add(
                            wiz_ui::text_edit(ui, &mut pin.alias)
                                .hint_text(path_label(&pin.path))
                                .char_limit(64)
                                .desired_width(f32::INFINITY),
                        );
                        ui.horizontal(|ui| {
                            for (tint, name) in [
                                (Tint::Default, "Default"),
                                (Tint::Blue, "Blue"),
                                (Tint::Gold, "Gold"),
                                (Tint::Red, "Red"),
                            ] {
                                ui.selectable_value(
                                    &mut pin.tint,
                                    tint,
                                    egui::RichText::new(name).color(tint.color()),
                                );
                            }
                        });
                    })
            }
            Question::Connect(text, results) => {
                let browse = network::parse(text).is_ok_and(|address| address.share.is_none());
                let hint = "Enter a server to list shared folders or a share to open it. Uses your system credentials.";
                Dialog::new("Network folders", hint)
                    .yes(if browse { "Browse" } else { "Connect" })
                    .width(440.0)
                    .ready(!text.trim().is_empty())
                    .show_with(ctx, |ui| {
                        let edit = wiz_ui::text_edit(ui, text)
                            .hint_text("nas.local or nas.local/photos")
                            .char_limit(512)
                            .desired_width(f32::INFINITY);
                        if ui.add(edit).changed() {
                            results.clear();
                        }
                        if !results.is_empty() {
                            egui::ScrollArea::vertical()
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    for address in results.iter() {
                                        let row = egui::Button::selectable(
                                            text == address,
                                            address.as_str(),
                                        )
                                        .truncate();
                                        if ui.add(row).clicked() {
                                            text.clone_from(address);
                                        }
                                    }
                                });
                        }
                    })
            }
            Question::Eject(path) => {
                let body = format!(
                    "Ask the system to eject {}? Close any open files on this device first. Wait for the system to confirm before unplugging it.",
                    path.display()
                );
                Dialog::new("Eject drive", &body)
                    .yes("Eject")
                    .width(390.0)
                    .show(ctx)
            }
        };
        let Some(yes) = answer else {
            self.sidebar.prompt = Some(question);
            return;
        };
        if !yes {
            return;
        }
        match question {
            Question::Rename(mut pin) => {
                pin.alias = pin.alias.trim().to_owned();
                let mut pins = self.sidebar.places.favorites(&self.prefs.favorites);
                if let Some(slot) = pins.iter_mut().find(|p| p.path == pin.path) {
                    *slot = pin;
                    if let Err(message) = self.sidebar.change(|s| s.pins = pins) {
                        self.status = Some((message, true));
                    }
                }
            }
            Question::Connect(text, _) => {
                let address = text.trim().to_owned();
                if let Err(message) = network::parse(&address) {
                    self.status = Some((message, true));
                    return;
                }
                self.sidebar_job(ctx, format!("Connecting to {address}…"), move || {
                    network::connect(&address)
                });
            }
            Question::Eject(path) => {
                if self.operating
                    || self.transfers.busy()
                    || self
                        .sidebar
                        .storage
                        .get(&path)
                        .is_none_or(|d| d.device != Device::Removable)
                {
                    self.status = Some((
                        "Wait for transfers to finish and check the drive.".into(),
                        true,
                    ));
                    return;
                }
                self.sidebar_job(ctx, format!("Ejecting {}…", path.display()), move || {
                    if super::Drive::read(&path, |_| {}).device != Device::Removable {
                        return Err("The removable drive changed. Refresh and retry.".into());
                    }
                    network::eject(&path)
                });
            }
        }
    }

    fn sidebar_job(
        &mut self,
        ctx: &egui::Context,
        message: String,
        work: impl FnOnce() -> Result<ResultItem, String> + Send + 'static,
    ) {
        if self.sidebar.working || self.sidebar.verify || self.choosing() {
            return;
        }
        self.sidebar.working = self
            .sidebar
            .start(ctx, move || super::Update::Finished(work()));
        self.status = if self.sidebar.working {
            Some((message, false))
        } else {
            Some(("Couldn’t start a device operation. Try again.".into(), true))
        };
    }

    pub(super) fn sidebar_result(&mut self, result: Result<ResultItem, String>) {
        match result {
            Err(message) => self.status = Some((message, true)),
            Ok(ResultItem::Shares(list)) => {
                self.status = None;
                let host = list
                    .first()
                    .and_then(|share| share.split_once('/'))
                    .map(|(host, _)| host.to_owned())
                    .unwrap_or_default();
                self.sidebar.prompt = Some(Question::Connect(host, list));
            }
            Ok(ResultItem::Connected(address, path)) => {
                self.status = self
                    .sidebar
                    .change(|s| s.remember_share(address))
                    .err()
                    .map(|message| (message, true));
                if !self.choosing() && self.tabs.len() < MAX_TABS {
                    self.new_tab(path);
                } else {
                    self.tab_mut().navigate(path);
                }
            }
            Ok(ResultItem::Ejected(path)) => {
                self.status = Some((
                    format!(
                        "Eject requested for {}. Wait for the system to confirm removal.",
                        path.display()
                    ),
                    false,
                ));
            }
        }
    }
}

impl Tint {
    pub(super) fn color(self) -> egui::Color32 {
        let colors = colors();
        match self {
            Self::Default => colors.accent,
            Self::Blue => egui::Color32::from_rgb(79, 152, 235),
            Self::Gold => colors.warning,
            Self::Red => colors.danger,
        }
    }
}

// Use the same columns as the folder rows, including the 19px disclosure slot.
fn shortcut(
    ui: &mut Ui,
    title: &str,
    icon: Icon,
    open: Option<bool>,
    enabled: bool,
    compact: bool,
) -> egui::Response {
    let colors = colors();
    let height = if compact { 24.0 } else { 28.0 };
    let (row, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(row, 5.0, colors.hover);
    }
    let y = row.center().y;
    if let Some(expanded) = open {
        let glyph = if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let at = egui::pos2(row.left() + 10.0, y);
        wiz_ui::icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(at, egui::vec2(12.0, 12.0)),
            glyph,
            colors.muted,
            colors.muted,
        );
    }
    let color = if enabled { colors.accent } else { colors.muted };
    let at = egui::pos2(row.left() + 30.0, y);
    wiz_ui::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(at, egui::vec2(16.0, 16.0)),
        icon,
        color,
        color,
    );
    super::cell_text(
        ui,
        row,
        title,
        42.0,
        if enabled { colors.text } else { colors.muted },
        true,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, title));
    response
}

impl Tree<'_> {
    pub(super) fn shortcuts(&mut self, ui: &mut Ui) {
        ui.add_space(9.0);
        let busy = self.app.sidebar.working;
        let label = if busy {
            "Device busy…"
        } else {
            "Network folders"
        };
        let compact = self.app.prefs.compact;
        if shortcut(ui, label, Icon::Network, None, !busy, compact)
            .on_hover_text("Browse a server or reconnect a saved share")
            .clicked()
        {
            *self.action = Some(Action::Connect(String::new()));
        }
        let places = &self.app.sidebar.places;
        if !places.servers.is_empty() {
            if shortcut(
                ui,
                "Saved shares",
                Icon::Network,
                Some(self.app.sidebar.show_connections),
                true,
                compact,
            )
            .clicked()
            {
                *self.action = Some(Action::ShowConnections);
            }
            if self.app.sidebar.show_connections {
                for address in &places.servers {
                    let response = shortcut(ui, address, Icon::Folder, None, !busy, compact);
                    if response.clicked() {
                        *self.action = Some(Action::Connect(address.clone()));
                    }
                    response
                        .on_hover_text("Reconnect to this share")
                        .context_menu(|ui| {
                            contextwiz::menu(ui, |ui| {
                                if contextwiz::item(ui, "Forget share", "", true) {
                                    *self.action = Some(Action::Forget(address.clone()));
                                }
                            });
                        });
                }
            }
        }
        let response = shortcut(
            ui,
            "Recent folders",
            Icon::Folder,
            Some(self.app.sidebar.recent_open),
            true,
            compact,
        );
        if response.clicked() {
            *self.action = Some(Action::ShowRecent);
        }
        response.context_menu(|ui| {
            contextwiz::menu(ui, |ui| {
                let label = if places.pause {
                    "Resume history"
                } else {
                    "Pause history"
                };
                if contextwiz::item(ui, label, "", true) {
                    *self.action = Some(Action::PauseRecent);
                }
                if contextwiz::item(ui, "Clear history", "", !places.recent.is_empty()) {
                    *self.action = Some(Action::ClearRecent);
                }
            });
        });
        if self.app.sidebar.recent_open {
            if places.pause {
                ui.weak("History paused");
            }
            if places.recent.is_empty() {
                ui.weak("No recent folders");
            }
            for path in self.app.sidebar.recent() {
                self.row(ui, path, &path_label(path), Icon::Folder, 0, false);
            }
        }
    }

    pub(super) fn menu(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        favorite: bool,
        device: Option<Device>,
    ) {
        contextwiz::menu(ui, |ui| {
            if !self.app.choosing()
                && contextwiz::item(ui, "Open in new tab", "", self.app.tabs.len() < MAX_TABS)
            {
                *self.action = Some(Action::Tab(path.to_owned()));
            }
            if favorite {
                let mut pins = self.app.sidebar.places.favorites(&self.app.prefs.favorites);
                if let Some(at) = pins.iter().position(|pin| pin.path == path) {
                    if contextwiz::item(ui, "Customize favorite…", "", true) {
                        *self.action = Some(Action::Edit(pins[at].clone()));
                    }
                    if contextwiz::item(ui, "Move up", "", at > 0) {
                        pins.swap(at, at - 1);
                        *self.action = Some(Action::PinOrder(pins.clone()));
                    }
                    if contextwiz::item(ui, "Move down", "", at + 1 < pins.len()) {
                        pins.swap(at, at + 1);
                        *self.action = Some(Action::PinOrder(pins));
                    }
                }
                if contextwiz::item(ui, "Remove from favorites", "", true) {
                    *self.action = Some(Action::Unpin(path.to_owned()));
                }
            } else if !self.app.prefs.is_favorite(path)
                && !super::super::is_trash(path)
                && contextwiz::item(ui, "Pin folder", "", true)
            {
                *self.action = Some(Action::Pin(path.to_owned()));
            }
            if self.app.choosing() || self.app.sidebar.verify || super::super::is_trash(path) {
                return;
            }
            if device == Some(Device::Removable)
                && contextwiz::item(
                    ui,
                    "Eject safely…",
                    "",
                    !self.app.operating && !self.app.transfers.busy() && !self.app.sidebar.working,
                )
            {
                *self.action = Some(Action::Eject(path.to_owned()));
            }
            if device == Some(Device::Network)
                && contextwiz::item(ui, "Reconnect", "", !self.app.sidebar.working)
            {
                *self.action = Some(Action::Open(path.to_owned()));
            }
            contextwiz::separator(ui);
            if let Some(Err(message)) =
                contextwiz::native_menu(ui, &[path.to_owned()], self.app.owner)
            {
                *self.action = Some(Action::Error(message));
            }
        });
    }
}
