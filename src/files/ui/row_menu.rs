//! FileWiz supplies only the actions valid for this row. Profiles and native
//! handlers get physical paths only when the browser can act on them.
use std::{collections::HashSet, path::PathBuf};

use contextwiz::engine::Command;
use eframe::egui::{Popup, PopupCloseBehavior, Response, Ui};

use super::{Action, Browser, Kind, ListIntent, MAX_TABS, Row, archive_ui};
use crate::files::{is_trash, viewer_math};

struct RowMenu<'a> {
    item: archive_ui::Menu<'a>,
    available: bool,
    choosing: bool,
    trash: bool,
    can_tab: bool,
}

impl Browser {
    pub(super) fn row_menu(&self, response: &Response, row: &Row, intent: &mut Option<ListIntent>) {
        Popup::context_menu(response)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                contextwiz::menu(ui, |ui| {
                    let tab = self.tab();
                    let path = &row.entry.path;
                    let selected = tab.selection.contains(path);
                    let menu = RowMenu {
                        item: archive_ui::Menu {
                            entry: &row.entry,
                            inside: self.inside().is_some(),
                            count: if selected { tab.selection.len() } else { 1 },
                        },
                        available: self.available(),
                        choosing: self.choosing(),
                        trash: is_trash(&tab.path),
                        can_tab: self.tabs.len() < MAX_TABS,
                    };
                    #[cfg(windows)]
                    let owner = self.owner;
                    #[cfg(not(windows))]
                    let owner = 0;
                    if let Some(action) = menu.show(ui, &tab.selection, owner) {
                        *intent = Some(action);
                    }
                })
            });
    }
}

impl RowMenu<'_> {
    fn paths(&self, selection: &HashSet<PathBuf>) -> Option<Vec<PathBuf>> {
        if !self.available || self.choosing || self.trash || self.item.inside {
            return None;
        }
        let path = &self.item.entry.path;
        let paths = if selection.contains(path) {
            let mut paths: Vec<_> = selection.iter().cloned().collect();
            paths.sort();
            paths
        } else {
            vec![path.clone()]
        };
        paths.iter().all(|p| p.is_absolute()).then_some(paths)
    }

    fn show(&self, ui: &mut Ui, selection: &HashSet<PathBuf>, owner: isize) -> Option<ListIntent> {
        let offers = self.offers(!self.choosing && !self.trash && crate::archive::installed());
        let Some(paths) = self.paths(selection) else {
            // Keep the limited, fixed menu even if a profile hides all host actions.
            for (cmd, intent) in offers {
                if matches!(cmd.id.as_str(), "host.copy" | "host.extract_here") {
                    contextwiz::separator(ui);
                }
                if contextwiz::item(ui, &cmd.label, &cmd.shortcut, cmd.enabled) {
                    return Some(intent);
                }
            }
            return None;
        };
        let (commands, intents): (Vec<_>, Vec<_>) = offers.into_iter().unzip();
        match contextwiz::selection_menu(ui, &paths, &commands) {
            Some(Ok(id)) => commands
                .into_iter()
                .zip(intents)
                .find(|(cmd, _)| cmd.enabled && cmd.id == id)
                .map(|(_, intent)| intent),
            Some(Err(message)) => Some(ListIntent::Native(Err(message))),
            None => contextwiz::native_menu(ui, &paths, owner).map(ListIntent::Native),
        }
    }

    fn offers(&self, archive_installed: bool) -> Vec<(Command, ListIntent)> {
        use archive_ui::Extra;
        let archive_ui::Menu {
            entry,
            inside,
            count,
        } = self.item;
        let path = &entry.path;
        let folder = entry.kind == Kind::Folder;
        let mut offers = Vec::new();
        let mut add = |id: &str, label: &str, key: &str, enabled: bool, intent| {
            let mut command = Command::new(id, label);
            command.shortcut = key.into();
            command.enabled = self.available && enabled;
            offers.push((command, intent));
        };
        add(
            "host.open",
            Action::Open.label(),
            Action::Open.shortcut(),
            count == 1,
            ListIntent::Open(entry.clone()),
        );
        if folder && !self.choosing {
            add(
                "host.tab",
                "Open in new tab",
                "",
                self.can_tab,
                ListIntent::NewTab(path.clone()),
            );
        }
        add(
            "host.look",
            "Quick look",
            "Space",
            true,
            ListIntent::Look(path.clone()),
        );
        if self.choosing {
            return offers;
        }
        if !inside && !self.trash && viewer_math::counts(path, folder) {
            add(
                "host.view",
                "View",
                "Ctrl+Enter",
                true,
                ListIntent::View(path.clone()),
            );
        }
        #[cfg(target_os = "linux")]
        if self.trash {
            add(
                "host.restore",
                "Put back",
                "",
                true,
                ListIntent::PutBack(path.clone()),
            );
            add(
                "host.forever",
                "Delete forever",
                "Delete",
                true,
                ListIntent::Menu(path.clone(), Action::Recycle),
            );
        }
        if !inside {
            for (id, action) in [
                ("host.cut", Action::Cut),
                ("host.copy", Action::Copy),
                ("host.paste", Action::Paste),
                ("host.rename", Action::Rename),
                ("host.trash", Action::Recycle),
                ("host.properties", Action::Properties),
            ] {
                if self.trash && !matches!(action, Action::Copy | Action::Properties) {
                    continue;
                }
                if matches!(action, Action::Rename) && count > 1 {
                    add(
                        "host.batch",
                        "Batch rename…",
                        action.shortcut(),
                        true,
                        ListIntent::Run(path.clone(), Browser::batch_rename),
                    );
                } else {
                    add(
                        id,
                        action.label(),
                        action.shortcut(),
                        action.enabled(count, self.available),
                        ListIntent::Menu(path.clone(), action),
                    );
                }
            }
        }
        if self.trash {
            return offers;
        }
        for (extra, label) in archive_ui::offers(&self.item, archive_installed) {
            let id = match extra {
                Extra::Here => "host.extract_here",
                Extra::Named => "host.extract_named",
                Extra::To => "host.extract_to",
                Extra::Compress => "host.compress",
                Extra::UsedBy => "host.used_by",
            };
            add(id, &label, "", true, ListIntent::Extra(path.clone(), extra));
        }
        if !inside {
            add(
                "host.tag",
                "Tag selection…",
                "Ctrl+Shift+T",
                true,
                ListIntent::Run(path.clone(), Browser::tag_selection),
            );
            if folder && count == 1 {
                add(
                    "host.sizes",
                    "Folder sizes",
                    "",
                    true,
                    ListIntent::Run(path.clone(), Browser::folder_sizes),
                );
                add(
                    "host.terminal",
                    "Open in TermWiz",
                    "",
                    true,
                    ListIntent::Run(path.clone(), Browser::terminal_here),
                );
            }
        }
        offers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Entry;

    fn entry(name: &str, kind: Kind) -> Entry {
        Entry {
            label: name.into(),
            path: std::env::temp_dir().join(name),
            kind,
        }
    }

    fn menu(entry: &Entry) -> RowMenu<'_> {
        RowMenu {
            item: archive_ui::Menu {
                entry,
                inside: false,
                count: 1,
            },
            available: true,
            choosing: false,
            trash: false,
            can_tab: true,
        }
    }

    #[test]
    fn shared_actions_only_receive_eligible_physical_selections() {
        let file = entry("a.txt", Kind::File);
        let other = entry("b.txt", Kind::File);
        let mut row = menu(&file);
        let mut selected = HashSet::from([other.path.clone()]);
        assert_eq!(
            row.paths(&selected).unwrap(),
            std::slice::from_ref(&file.path)
        );
        selected.insert(file.path.clone());
        assert_eq!(
            row.paths(&selected).unwrap(),
            [file.path.clone(), other.path]
        );
        selected.insert("relative".into());
        assert!(row.paths(&selected).is_none());
        selected.clear();
        row.available = false;
        assert!(row.paths(&selected).is_none());
        assert!(row.offers(true).iter().all(|(cmd, _)| !cmd.enabled));
        row.available = true;
        row.item.inside = true;
        assert!(row.paths(&selected).is_none());
        assert!(row.offers(true).iter().all(|(cmd, _)| matches!(
            cmd.id.as_str(),
            "host.open" | "host.look" | "host.extract_here" | "host.extract_to"
        )));
        row.item.inside = false;
        row.trash = true;
        assert!(row.paths(&selected).is_none());
        assert!(row.offers(true).iter().all(|(cmd, _)| matches!(
            cmd.id.as_str(),
            "host.open"
                | "host.look"
                | "host.restore"
                | "host.forever"
                | "host.copy"
                | "host.properties"
        )));
        row.trash = false;
        row.choosing = true;
        assert!(row.paths(&selected).is_none());
        assert_eq!(
            row.offers(true)
                .into_iter()
                .map(|(cmd, _)| cmd.id)
                .collect::<Vec<_>>(),
            ["host.open", "host.look"]
        );
    }

    #[test]
    fn eligible_rows_keep_shortcuts_actions_and_selection_guards() {
        let folder = entry("folder", Kind::Folder);
        let mut row = menu(&folder);
        row.can_tab = false;
        let single = row.offers(false);
        let command = |id| &single.iter().find(|(cmd, _)| cmd.id == id).unwrap().0;
        assert!(!command("host.tab").enabled);
        assert!(command("host.terminal").enabled && command("host.sizes").enabled);
        assert_eq!(command("host.rename").shortcut, "F2");
        assert_eq!(command("host.tag").shortcut, "Ctrl+Shift+T");
        assert_eq!(command("host.trash").shortcut, "Delete");
        assert!(single.iter().any(|(cmd, intent)| cmd.id == "host.copy"
            && matches!(intent, ListIntent::Menu(path, Action::Copy) if *path == folder.path)));
        row.item.count = 2;
        let multi = row.offers(true);
        assert!(multi.iter().any(|(cmd, intent)| cmd.id == "host.batch"
            && cmd.shortcut == "F2"
            && matches!(intent, ListIntent::Run(..))));
        assert!(!multi.iter().any(|(cmd, _)| matches!(
            cmd.id.as_str(),
            "host.terminal" | "host.sizes" | "host.rename" | "host.used_by"
        )));
        assert!(
            multi
                .iter()
                .filter(|(cmd, _)| matches!(cmd.id.as_str(), "host.open" | "host.properties"))
                .all(|(cmd, _)| !cmd.enabled)
        );
        let zip = entry("docs.zip", Kind::File);
        let extras = menu(&zip).offers(true);
        assert!(
            extras
                .iter()
                .any(|(cmd, intent)| cmd.id == "host.extract_named"
                    && cmd.label == "Extract to “docs”"
                    && matches!(intent, ListIntent::Extra(_, archive_ui::Extra::Named)))
        );
        let picture = entry("pic.png", Kind::File);
        assert!(
            menu(&picture)
                .offers(false)
                .iter()
                .any(|(cmd, _)| cmd.id == "host.view" && cmd.shortcut == "Ctrl+Enter")
        );
    }
}
