use std::borrow::Cow;

use eframe::egui::{self, Key, Modifiers, Ui};
use wiz_ui::SearchField;

use super::super::{Action, Browser, MAX_TABS};
use super::title;

#[derive(Default)]
pub(super) struct Palette {
    query: String,
    selected: usize,
    focused: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Search,
    Network,
    Recent(usize),
    Tag,
    Filter,
    Transfers,
    FolderSizes,
    Terminal,
    Undo,
    Batch,
    Split,
    Preview,
    Quick,
    Hidden,
    Favorite,
    Back,
    Forward,
    Up,
    Refresh,
    NewTab,
    NewWindow,
    Address,
    FilterNames,
    SwitchPane,
    Thumbnails,
    Compact,
    CloseTab,
    SelectAll,
    ClearSelection,
    Settings,
    File(Action),
}

struct Choice {
    label: Cow<'static, str>,
    keys: &'static str,
    action: Command,
}

impl Choice {
    fn new(label: &'static str, keys: &'static str, action: Command) -> Self {
        Self {
            label: Cow::Borrowed(label),
            keys,
            action,
        }
    }

    fn matches(&self, words: &str) -> bool {
        let label = self.label.to_lowercase();
        let keys = self.keys.to_lowercase();
        words
            .split_whitespace()
            .all(|word| label.contains(word) || keys.contains(word))
    }
}

impl Command {
    fn choices(browser: &Browser) -> Vec<Choice> {
        let tab = browser.tab();
        let mut choices = Vec::new();
        let mut add = |title, keys, action| choices.push(Choice::new(title, keys, action));
        if browser.can_tag() && !tab.selection.is_empty() {
            add("Tag selection", "Ctrl+Shift+T", Self::Tag);
        }
        add("Filter by tag", "", Self::Filter);
        add("Filter filenames", "Ctrl+F", Self::FilterNames);
        add("Edit folder address", "Ctrl+L", Self::Address);
        add("Search files", "F3", Self::Search);
        add("Transfer center", "Ctrl+J", Self::Transfers);
        let real = browser.inside().is_none() && !super::is_trash(&tab.path);
        if real {
            add("Folder sizes", "", Self::FolderSizes);
            add("Open in TermWiz", "", Self::Terminal);
            if !browser.operating {
                add("Undo file operation", "Ctrl+Z", Self::Undo);
            }
            if browser.available() && tab.selection.len() > 1 {
                add("Batch rename", "F2", Self::Batch);
            }
            let pin = if browser.prefs.is_favorite(&tab.path) {
                "Remove folder from favorites"
            } else {
                "Add folder to favorites"
            };
            add(pin, "", Self::Favorite);
        }
        if !tab.selection.is_empty() {
            add("Quick look", "Space", Self::Quick);
        }
        let split = if browser.split_enabled() {
            "Close dual pane"
        } else {
            "Split view into dual panes"
        };
        add(split, "Ctrl+Shift+S", Self::Split);
        if browser.split_enabled() {
            add("Focus other pane", "F6", Self::SwitchPane);
        }
        let view = if browser.views.grid() {
            "Details list view"
        } else {
            "Thumbnail grid view"
        };
        add(view, "", Self::Thumbnails);
        let compact = if browser.prefs.compact {
            "Use standard rows"
        } else {
            "Use compact rows"
        };
        add(compact, "", Self::Compact);
        let preview = if browser.prefs.show_preview {
            "Hide preview pane"
        } else {
            "Show preview pane"
        };
        add(preview, "Alt+P", Self::Preview);
        let hidden = if browser.prefs.show_hidden {
            "Hide hidden files"
        } else {
            "Show hidden files"
        };
        add(hidden, "", Self::Hidden);
        if !tab.back.is_empty() {
            add("Back", "Alt+Left", Self::Back);
        }
        if !tab.forward.is_empty() {
            add("Forward", "Alt+Right", Self::Forward);
        }
        if tab.path.parent().is_some() {
            add("Up one folder", "Alt+Up", Self::Up);
        }
        add("Refresh folder", "F5", Self::Refresh);
        if browser.tabs.len() < MAX_TABS {
            add("New tab", "Ctrl+T", Self::NewTab);
        }
        add("New window", "Ctrl+N", Self::NewWindow);
        if browser.tabs.len() > 1 {
            add("Close tab", "Ctrl+W", Self::CloseTab);
        }
        if tab.listing.is_some() {
            add("Select all visible items", "Ctrl+A", Self::SelectAll);
        }
        if !tab.selection.is_empty() {
            add("Clear selection", "Esc", Self::ClearSelection);
        }
        add("Settings", "Ctrl+,", Self::Settings);
        for action in [
            Action::Open,
            Action::NewFolder,
            Action::Copy,
            Action::Cut,
            Action::Paste,
            Action::Rename,
            Action::Recycle,
            Action::Properties,
        ] {
            if (real || matches!(action, Action::Open))
                && action.enabled(tab.selection.len(), browser.available())
            {
                add(action.label(), action.shortcut(), Self::File(action));
            }
        }
        add("Connect to a network folder", "", Self::Network);
        for (index, folder) in browser.sidebar.recent().iter().take(12).enumerate() {
            if folder != &tab.path {
                choices.push(Self::recent(index, folder));
            }
        }
        choices
    }

    fn recent(index: usize, path: &std::path::Path) -> Choice {
        Choice {
            label: Cow::Owned(format!("Recent  ·  {}", path.display())),
            keys: "",
            action: Self::Recent(index),
        }
    }

    pub(super) fn run(self, browser: &mut Browser, ctx: &egui::Context) {
        match self {
            Self::Search => browser.search_files(),
            Self::Network => browser.sidebar.network(),
            Self::Recent(index) => {
                if let Some(path) = browser.sidebar.recent().get(index).cloned() {
                    browser.status = None;
                    browser.tab_mut().navigate(path);
                }
            }
            Self::Tag => browser.tag_selection(),
            Self::Filter => browser.filter_tags(),
            Self::Transfers => browser.transfer_center(),
            Self::FolderSizes => browser.folder_sizes(),
            Self::Terminal => browser.terminal_here(),
            Self::Undo => browser.undo(),
            Self::Batch => browser.batch_rename(),
            Self::Split => browser.toggle_split(),
            Self::Address => {
                let id = egui::Id::new(super::super::ADDRESS_ID);
                ctx.data_mut(|data| {
                    data.insert_temp(id, true);
                });
            }
            Self::FilterNames => {
                let id = egui::Id::new(super::super::FILTER_ID);
                ctx.memory_mut(|memory| {
                    memory.request_focus(id);
                });
            }
            Self::SwitchPane => browser.focus_other(),
            Self::Thumbnails => browser.views.toggle_grid(),
            Self::Compact => {
                browser.prefs.compact = !browser.prefs.compact;
                browser.preserve_preferences();
            }
            Self::CloseTab => browser.close_tab(browser.active),
            Self::ClearSelection => browser.tab_mut().clear_selection(),
            Self::SelectAll => {
                let tab = browser.tab_mut();
                if let Some(listing) = &tab.listing {
                    tab.selection = listing
                        .filtered(&tab.filter)
                        .into_iter()
                        .map(|row| row.entry.path.clone())
                        .collect();
                }
            }
            Self::Preview => browser.toggle_preview(),
            Self::Quick => browser.quick_open(ctx),
            Self::Hidden => {
                browser.prefs.show_hidden = !browser.prefs.show_hidden;
                browser.update_hidden();
            }
            Self::Favorite => {
                let folder = browser.tab().path.clone();
                browser.toggle_favorite(&folder);
            }
            Self::Back => browser.tab_mut().go_back(),
            Self::Forward => browser.tab_mut().go_forward(),
            Self::Up => browser.up(),
            Self::Refresh => {
                browser.sidebar.refresh();
                browser.tab_mut().refresh();
            }
            Self::NewTab => browser.new_tab(browser.tab().path.clone()),
            Self::NewWindow => browser.new_window(),
            Self::Settings => browser.settings_open = true,
            Self::File(action) => browser.action(action),
        }
    }
}

impl Palette {
    pub(super) fn show(&mut self, ui: &mut Ui, browser: &Browser) -> Option<Command> {
        title(ui, "Commands");
        let press = |key| ui.ctx().input_mut(|i| i.consume_key(Modifiers::NONE, key));
        // Take these before the text editor uses them for cursor movement.
        let up = press(Key::ArrowUp);
        let down = press(Key::ArrowDown);
        let enter = press(Key::Enter);
        let response = ui.add(
            SearchField::new(&mut self.query, "Search commands or shortcuts")
                .id(egui::Id::new("filewiz-command-query"))
                .width(ui.available_width()),
        );
        if !self.focused || up || down {
            response.request_focus();
            self.focused = true;
        }
        let query_changed = response.changed();
        if query_changed {
            self.selected = 0;
        }
        let query = self.query.to_lowercase();
        let mut choices = Command::choices(browser);
        choices.retain(|entry| entry.matches(&query));
        if choices.is_empty() {
            ui.label("No commands match this search.");
            return None;
        }
        self.selected = self.selected.min(choices.len() - 1);
        if up {
            self.selected = (self.selected + choices.len() - 1) % choices.len();
        } else if down {
            self.selected = (self.selected + 1) % choices.len();
        }
        ui.add_space(5.0);
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 175.0).clamp(84.0, 315.0))
            .show(ui, |ui| {
                for (index, entry) in choices.iter().enumerate() {
                    let active = index == self.selected;
                    let row = egui::Button::selectable(active, entry.label.as_ref())
                        .shortcut_text(entry.keys)
                        .truncate();
                    let response = ui.add_sized([ui.available_width(), 28.0], row);
                    if matches!(entry.action, Command::Recent(_)) {
                        response.clone().on_hover_text(entry.label.as_ref());
                    }
                    if response.clicked() || active && enter {
                        chosen = Some(entry.action);
                    }
                    if active && (up || down || response.gained_focus() || query_changed) {
                        response.scroll_to_me(None);
                    }
                }
            });
        ui.separator();
        ui.weak("↑ ↓  Select      Enter  Run      Esc  Close");
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_accepts_words_in_any_order_and_shortcuts() {
        let item = Choice::new("Tag selection", "Ctrl+Shift+T", Command::Tag);
        assert!(item.matches("select tag"));
        assert!(item.matches("ctrl+shift+t"));
        assert!(!item.matches("tag rename"));
    }
}
