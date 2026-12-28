//! Search and measure folders without blocking navigation. A search can read the
//! existing SearchWiz index or walk a single folder tree with no other app.
mod companions;
mod scan;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use eframe::egui::{self, Context, Ui};
use wiz_base::size::size;
use wiz_ui::{Button, fonts, icons::Icon};

use super::{Browser, is_trash};
use crate::catalog::Kind;

#[derive(Default)]
pub(super) struct Tools {
    panel: Option<Panel>,
    // Wait until the destination listing has arrived to scroll to the hit.
    reveal: Option<(u64, PathBuf)>,
}

impl Tools {
    pub(super) fn open(&self) -> bool {
        self.panel.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Folder,
    Index,
    Sizes,
}

#[derive(Default, Clone)]
struct Work {
    stop: Arc<AtomicBool>,
    count: Arc<AtomicUsize>,
}

impl Work {
    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn advance(&self) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Hit {
    // Primary sort key for the bounded folder-size heap.
    bytes: u64,
    path: PathBuf,
    folder: bool,
}

#[derive(Default)]
struct Report {
    hits: Vec<Hit>,
    bytes: u64,
    limited: bool,
    skipped: usize,
}

struct Panel {
    root: PathBuf,
    mode: Mode,
    hidden: bool,
    query: String,
    focus: bool,
    work: Work,
    result: Option<Receiver<Result<Report, String>>>,
    report: Option<Report>,
    message: Option<String>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.work.stop.store(true, Ordering::Relaxed);
    }
}

impl Panel {
    fn start(&mut self) {
        let term = self.query.trim().to_owned();
        if self.mode != Mode::Sizes && term.is_empty() {
            return;
        }
        let mode = self.mode;
        let root = self.root.clone();
        let hidden = self.hidden;
        self.work = Work::default();
        self.report = None;
        self.message = None;
        let work = self.work.clone();
        let (send, receive) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("filewiz-find".into())
            .spawn(move || {
                let result = match mode {
                    Mode::Folder => scan::walk(&root, Some(&term.to_lowercase()), hidden, &work),
                    Mode::Index => companions::indexed(&term, &work),
                    Mode::Sizes => scan::walk(&root, None, true, &work),
                };
                let _ = send.send(result);
            });
        if spawned.is_ok() {
            self.result = Some(receive);
        } else {
            self.message = Some("Couldn’t start a background scan. Try again.".to_string());
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(receiver) = &self.result else { return };
        match receiver.try_recv() {
            Ok(Ok(report)) => self.report = Some(report),
            Ok(Err(message)) => self.message = Some(message),
            Err(TryRecvError::Disconnected) => {
                self.message = Some("The scan stopped unexpectedly.".to_string())
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
        self.result = None;
    }

    fn search_bar(&mut self, ui: &mut Ui) {
        let idle = self.result.is_none();
        let before = self.mode;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(idle, |ui| {
                ui.selectable_value(&mut self.mode, Mode::Folder, "This folder and subfolders");
                ui.selectable_value(&mut self.mode, Mode::Index, "SearchWiz index");
            });
        });
        if self.mode != before {
            self.report = None;
            self.message = None;
        }
        if self.mode == Mode::Index {
            ui.label("Search all locations in your existing SearchWiz or FindWiz index.");
        } else {
            path_line(ui, &self.root);
        }
        ui.horizontal(|ui| {
            let field = ui.add_enabled(
                idle,
                wiz_ui::text_edit(ui, &mut self.query)
                    .desired_width((ui.available_width() - 100.0).max(80.0))
                    .hint_text("File or folder name"),
            );
            if std::mem::take(&mut self.focus) {
                field.request_focus();
            }
            if field.changed() {
                self.report = None;
                self.message = None;
            }
            let ready = idle && !self.query.trim().is_empty();
            let search = ui.add_enabled(ready, Button::primary(Icon::Search, "Search"));
            if ready
                && (search.clicked()
                    || field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                self.start();
            }
        });
    }

    fn contents(&mut self, ui: &mut Ui, mut height: f32) -> Option<Hit> {
        let sizes = self.mode == Mode::Sizes;
        let title = if sizes {
            "Folder sizes"
        } else {
            "Find files and folders"
        };
        ui.label(fonts::heading(ui.ctx(), title).size(19.0));
        ui.add_space(5.0);
        if sizes {
            path_line(ui, &self.root);
            ui.horizontal(|ui| {
                if ui.button("Open in SpaceWiz").clicked() {
                    let result = companions::analyzer()
                        .ok_or_else(|| "Install SpaceWiz to open its disk map.".to_owned())
                        .and_then(|exe| {
                            let mut command = Command::new(exe);
                            command.arg(&self.root);
                            companions::launch(command)
                        });
                    self.message = result.err();
                }
                if self.result.is_none() && ui.button("Rescan").clicked() {
                    self.start();
                }
            });
        } else {
            self.search_bar(ui);
        }
        if let Some(message) = &self.message {
            let danger = wiz_ui::theme::current(wiz_ui::Product::FileWiz).danger;
            ui.label(egui::RichText::new(message).color(danger));
            height -= 36.0;
        }
        if self.result.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                if self.work.cancelled() {
                    ui.label("Stopping…");
                } else {
                    if self.mode == Mode::Index {
                        ui.label("Searching the index…");
                    } else {
                        ui.label(format!(
                            "{} items checked",
                            self.work.count.load(Ordering::Relaxed)
                        ));
                    }
                    if ui.button("Stop").clicked() {
                        self.work.stop.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
        let report = self.report.as_ref()?;
        let mut summary = if sizes {
            format!(
                "{} total · File lengths, including hidden items",
                size(report.bytes)
            )
        } else {
            match report.hits.len() {
                0 => "No matches".to_owned(),
                1 => "1 match".to_owned(),
                n => format!("{n} matches"),
            }
        };
        if report.skipped > 0 {
            summary.push_str(&format!(
                " · {} links or unavailable items skipped",
                report.skipped
            ));
        }
        if report.limited {
            summary.push_str(if sizes {
                " · Largest 2,000 shown"
            } else {
                " · Limit reached, refine your search"
            });
        }
        ui.label(summary);
        let mut chosen = None;
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("filewiz-tool-rows")
            .auto_shrink([false, true])
            .max_height(height.max(76.0))
            .show_rows(ui, 30.0, report.hits.len(), |ui, range| {
                for index in range {
                    let hit = &report.hits[index];
                    ui.horizontal(|ui| {
                        if sizes {
                            let ratio = hit.bytes as f64 / report.bytes.max(1) as f64;
                            ui.add(
                                egui::ProgressBar::new(ratio as f32)
                                    .desired_width(88.0)
                                    .text(size(hit.bytes)),
                            );
                        }
                        let label = if sizes {
                            hit.path.file_name().unwrap_or_default().to_string_lossy()
                        } else {
                            hit.path
                                .strip_prefix(&self.root)
                                .unwrap_or(&hit.path)
                                .to_string_lossy()
                        };
                        let name = if hit.folder {
                            format!("{label} /")
                        } else {
                            label.into_owned()
                        };
                        let action = if hit.folder {
                            "Open folder"
                        } else {
                            "Show in folder"
                        };
                        let row = ui
                            .add_sized(
                                [ui.available_width(), 30.0],
                                egui::Button::new(name).truncate().frame(false),
                            )
                            .on_hover_text(format!("{action}\n{}", hit.path.display()));
                        if row.clicked() {
                            chosen = Some(index);
                        }
                    });
                }
            });
        let index = chosen?;
        Some(self.report.as_mut()?.hits.swap_remove(index))
    }
}

fn path_line(ui: &mut Ui, path: &Path) {
    ui.add(egui::Label::new(path.to_string_lossy()).truncate())
        .on_hover_text(path.display().to_string());
}

impl Browser {
    fn tools_root(&mut self, use_selection: bool) -> Option<PathBuf> {
        if self.choosing() || self.tools.open() || self.probe.is_some() {
            return None;
        }
        let tab = self.tab();
        if self.inside().is_some() || is_trash(&tab.path) || !tab.path.is_absolute() {
            self.status = Some(("Open a regular folder first.".to_owned(), true));
            return None;
        }
        if use_selection
            && tab.selection.len() == 1
            && let Some(row) = tab.listing.as_ref()?.rows.iter().find(|row| {
                tab.selection.contains(&row.entry.path) && row.entry.kind == Kind::Folder
            })
        {
            return Some(row.entry.path.clone());
        }
        Some(tab.path.clone())
    }

    pub(super) fn terminal_here(&mut self) {
        if let Some(root) = self.tools_root(true) {
            self.status = Some(match companions::terminal(&root) {
                Ok(message) => (message.to_owned(), false),
                Err(message) => (message, true),
            });
        }
    }

    pub(super) fn folder_sizes(&mut self) {
        self.show_tool(Mode::Sizes);
    }

    pub(super) fn search_files(&mut self) {
        self.show_tool(Mode::Folder);
    }

    fn show_tool(&mut self, mode: Mode) {
        let Some(root) = self.tools_root(mode == Mode::Sizes) else {
            return;
        };
        let mut panel = Panel {
            root,
            mode,
            hidden: self.tab().show_hidden,
            query: self.tab().filter.clone(),
            focus: mode != Mode::Sizes,
            work: Work::default(),
            report: None,
            result: None,
            message: None,
        };
        if mode == Mode::Sizes {
            panel.start();
        }
        self.tools.panel = Some(panel);
    }

    pub(super) fn tools_ui(&mut self, ctx: &Context) {
        self.reveal_hit();
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        panel.poll(ctx);
        let available = ctx.content_rect().size();
        let mut close = false;
        let response = egui::Modal::new(egui::Id::new("filewiz-tools")).show(ctx, |ui| {
            ui.set_width((available.x - 56.0).clamp(280.0, 690.0));
            let hit = panel.contents(ui, (available.y - 288.0).min(375.0));
            ui.separator();
            close = ui.button("Close").clicked();
            hit
        });
        if let Some(hit) = response.inner {
            self.tools.panel = None;
            self.status = None;
            if hit.folder {
                self.tab_mut().filter.clear();
                self.tab_mut().navigate(hit.path);
            } else if let Some(parent) = hit.path.parent() {
                self.tab_mut().navigate(parent.to_owned());
                self.tab_mut().filter.clear();
                self.tools.reveal = Some((self.tab().id, hit.path));
                ctx.request_repaint();
            }
        } else if close || response.should_close() {
            self.tools.panel = None;
        }
    }

    fn reveal_hit(&mut self) {
        let Some((id, path)) = &self.tools.reveal else {
            return;
        };
        let tab = self.tab();
        if *id != tab.id || path.parent() != Some(&tab.path) {
            self.tools.reveal = None;
            return;
        }
        if tab.busy {
            return;
        }
        let index = tab
            .listing
            .as_ref()
            .and_then(|listing| listing.rows.iter().position(|row| row.entry.path == *path));
        if let Some(index) = index {
            let path = path.clone();
            self.tab_mut().select(path, &[], false, false);
            self.tab_mut().reveal = Some(index);
        } else {
            self.status = Some((
                "Result unavailable. Check hidden items or refresh the search.".into(),
                true,
            ));
        }
        self.tools.reveal = None;
    }
}
