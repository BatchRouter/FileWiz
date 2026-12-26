//! Quick look: a large view of the selected item over the list. This holds what
//! it shows and what its keys do; `quick_view` draws it.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Context, Key, Modifiers, TextureHandle};

use super::Browser;
use super::model::Row;
use super::quick_load::{Class, Found, Loader, Wish, classify};
use crate::catalog::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Close,
    Open,
    Step(isize),
    Page(isize),
}

const KEYS: [(Key, Command); 9] = [
    (Key::Space, Command::Close),
    (Key::Escape, Command::Close),
    (Key::Enter, Command::Open),
    (Key::ArrowUp, Command::Step(-1)),
    (Key::ArrowLeft, Command::Step(-1)),
    (Key::ArrowDown, Command::Step(1)),
    (Key::ArrowRight, Command::Step(1)),
    (Key::PageUp, Command::Page(-1)),
    (Key::PageDown, Command::Page(1)),
];

/// The place `by` steps away in a list of `count`, which ends at both ends.
fn step(count: usize, at: usize, by: isize) -> usize {
    at.saturating_add_signed(by).min(count.saturating_sub(1))
}

pub(super) struct Quick {
    tab: u64,
    folder: PathBuf,
    pub(super) at: PathBuf,
    /// The selected items, when there were several. The view goes through these.
    set: Option<HashSet<PathBuf>>,
    pub(super) page: u32,
    last_page: Option<u32>,
    pub(super) open: bool,
    /// What page keys ask a text to scroll, in heights of the view.
    pub(super) scroll: isize,
    seen: Vec<(Wish, Found<TextureHandle>)>,
    loader: Loader,
}

impl Quick {
    fn move_to(&mut self, path: PathBuf) {
        self.at = path;
        self.page = 1;
        self.last_page = None;
        self.scroll = 0;
    }

    fn turn(&mut self, by: isize) {
        let page = self.page.saturating_add_signed(by as i32).max(1);
        self.page = page.min(self.last_page.unwrap_or(u32::MAX));
    }

    pub fn found(&self) -> Option<&Found<TextureHandle>> {
        self.seen
            .iter()
            .find(|(wish, _)| wish.path == self.at && wish.page == self.page)
            .map(|(_, found)| found)
    }

    /// Reads what is shown and then the pictures before and after it, and lets
    /// go of everything else.
    pub fn read(&mut self, ctx: &Context, current: Wish, beside: Vec<Wish>) {
        let mut wanted = vec![current.clone()];
        wanted.extend(beside);
        while let Some((wish, found)) = self.loader.take() {
            if matches!(found, Found::PastEnd) {
                if wish == current {
                    self.page -= 1;
                    self.last_page = Some(self.page);
                    ctx.request_repaint();
                }
            } else if wanted.contains(&wish) {
                let found = found.map(|image| {
                    ctx.load_texture("filewiz-quick", image, egui::TextureOptions::LINEAR)
                });
                self.seen.push((wish, found));
            }
        }
        self.seen.retain(|(wish, _)| wanted.contains(wish));
        self.loader.keep(&wanted);
        let missing = wanted
            .into_iter()
            .find(|wish| self.seen.iter().all(|(seen, _)| seen != wish));
        if let Some(wish) = missing {
            self.loader.want(wish);
        }
    }
}

impl Browser {
    pub(super) fn quick_is_open(&self) -> bool {
        self.quick.as_ref().is_some_and(|quick| quick.open)
    }

    /// The rows the view goes through, in the order of the list.
    fn quick_rows(&self) -> Vec<&Row> {
        let tab = self.tab();
        let (Some(quick), Some(listing)) = (&self.quick, &tab.listing) else {
            return Vec::new();
        };
        let mut rows = listing.filtered(&tab.filter);
        if let Some(set) = &quick.set {
            rows.retain(|row| set.contains(&row.entry.path));
        }
        rows
    }

    pub(super) fn quick_open(&mut self, ctx: &Context) {
        let tab = self.tab();
        let Some(listing) = &tab.listing else { return };
        let rows = listing.filtered(&tab.filter);
        let selected = |path: &&PathBuf| tab.selection.contains(*path);
        let cursor = tab.cursor.as_ref().filter(selected).cloned();
        let Some(at) = cursor.or_else(|| {
            rows.iter()
                .map(|row| &row.entry.path)
                .find(selected)
                .cloned()
        }) else {
            return;
        };
        self.quick = Some(Quick {
            tab: tab.id,
            folder: tab.path.clone(),
            at,
            set: (tab.selection.len() > 1).then(|| tab.selection.clone()),
            page: 1,
            last_page: None,
            open: true,
            scroll: 0,
            seen: Vec::new(),
            loader: Loader::start(ctx.clone()),
        });
        ctx.request_repaint();
    }

    pub(super) fn quick_close(&mut self) {
        if let Some(quick) = &mut self.quick {
            quick.open = false;
        }
    }

    pub(super) fn quick_keys(&mut self, ctx: &Context) {
        for (key, command) in KEYS {
            if !self.quick_is_open() {
                return;
            }
            if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
                ctx.request_repaint();
                self.quick_command(command);
            }
        }
    }

    fn quick_command(&mut self, command: Command) {
        match command {
            Command::Close => self.quick_close(),
            Command::Open => self.quick_activate(),
            Command::Step(by) => self.quick_step(by),
            Command::Page(by) => {
                if let Some(quick) = &mut self.quick {
                    match classify(&quick.at, false) {
                        Class::Pdf => quick.turn(by),
                        _ => quick.scroll = by,
                    }
                }
            }
        }
    }

    /// Opens the shown item in its app and ends the view.
    pub(super) fn quick_activate(&mut self) {
        let Some(at) = self.quick.as_ref().map(|quick| quick.at.clone()) else {
            return;
        };
        let entry = self
            .quick_rows()
            .iter()
            .find(|row| row.entry.path == at)
            .map(|row| row.entry.clone());
        self.quick_close();
        if let Some(entry) = entry {
            self.activate(entry);
        }
    }

    fn quick_step(&mut self, by: isize) {
        let Some(quick) = &self.quick else { return };
        let rows = self.quick_rows();
        let Some(now) = rows.iter().position(|row| row.entry.path == quick.at) else {
            return;
        };
        let path = rows[step(rows.len(), now, by)].entry.path.clone();
        if path == quick.at {
            return;
        }
        let single = quick.set.is_none();
        // The selection goes along, unless the view goes through a selection.
        if single {
            self.select_path(path.clone(), false, false);
        } else {
            self.tab_mut().cursor = Some(path.clone());
        }
        let tab = self.tab();
        let place = tab.listing.as_ref().and_then(|listing| {
            let rows = listing.filtered(&tab.filter);
            rows.iter().position(|row| row.entry.path == path)
        });
        self.tab_mut().reveal = place;
        if let Some(quick) = &mut self.quick {
            quick.move_to(path);
        }
    }

    /// What has to be read now, or `None` when the shown item is not in the
    /// list any more.
    pub(super) fn quick_wishes(&self) -> Option<(Wish, Vec<Wish>)> {
        let quick = self.quick.as_ref()?;
        let tab = self.tab();
        if tab.id != quick.tab || tab.path != quick.folder {
            return None;
        }
        let rows = self.quick_rows();
        let now = rows.iter().position(|row| row.entry.path == quick.at)?;
        let wish = |row: &Row, page| Wish {
            path: row.entry.path.clone(),
            class: class_of(&row.entry.path, row.entry.kind),
            page,
            hidden: tab.show_hidden,
        };
        let beside = [1, -1]
            .map(|by| step(rows.len(), now, by))
            .into_iter()
            .filter(|&other| other != now)
            .map(|other| wish(rows[other], 1))
            .filter(|wish| wish.class == Class::Picture)
            .collect();
        Some((wish(rows[now], quick.page), beside))
    }

    /// The shown row, and its place when the view goes through several.
    pub(super) fn quick_row(&self) -> Option<(&Row, Option<(usize, usize)>)> {
        let quick = self.quick.as_ref()?;
        let rows = self.quick_rows();
        let now = rows.iter().position(|row| row.entry.path == quick.at)?;
        let place = quick.set.is_some().then(|| (now + 1, rows.len()));
        Some((rows[now], place))
    }
}

pub(super) fn class_of(path: &Path, kind: Kind) -> Class {
    classify(path, kind == Kind::Folder)
}

#[cfg(test)]
#[path = "quick_tests.rs"]
mod tests;
