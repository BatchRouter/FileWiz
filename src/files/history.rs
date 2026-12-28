//! Window-local undo and batch rename. All filesystem checks, including
//! checking the live preview against a slow share, run away from egui.
mod renames;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Context};
use wiz_ui::Dialog;

use super::{Browser, Operation, Tab, is_trash};
use renames::{Change, Pattern, Report, Undo};

const MAX_UNDO: usize = 32;

#[derive(Default)]
pub(super) struct History {
    stack: Vec<Arc<Undo>>,
    running: Option<mpsc::Receiver<Report>>,
    undoing: bool,
    editing: Option<Editor>,
    confirm: Option<String>,
}

impl History {
    pub(super) fn open(&self) -> bool {
        self.editing.is_some() || self.confirm.is_some()
    }

    pub(super) fn track(&mut self, operation: &Operation) -> bool {
        match operation {
            Operation::Rename { path, name } => {
                let (path, name) = (path.clone(), name.clone());
                // Leave case-only renames to the native operation on Windows.
                #[cfg(windows)]
                if path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|old| old.to_lowercase() == name.to_lowercase())
                {
                    return false;
                }
                self.start(false, move || renames::single(path, name));
            }
            Operation::NewFolder { parent, name } => {
                let (parent, name) = (parent.clone(), name.clone());
                self.start(false, move || renames::folder(parent, name));
            }
            // The system can merge or choose a different name for a clipboard
            // operation. Never infer what was created from a matching filename.
            _ => return false,
        }
        true
    }

    fn start(&mut self, undoing: bool, run: impl FnOnce() -> Report + Send + 'static) {
        let (send, receive) = mpsc::channel();
        self.running = Some(receive);
        self.undoing = undoing;
        // A failed thread start disconnects the channel and is reported in poll.
        let _ = std::thread::Builder::new()
            .name("filewiz-rename".into())
            .spawn(move || {
                let _ = send.send(run());
            });
    }

    fn poll(&mut self, ctx: &Context) -> Option<Report> {
        let report = match self.running.as_ref()?.try_recv() {
            Ok(report) => report,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(80));
                return None;
            }
            Err(_) => Report {
                result: Err("File operation interrupted. Check the folder before retrying.".into()),
                undo: None,
                paths: vec![],
            },
        };
        self.running = None;
        if self.undoing && (report.result.is_ok() || !report.paths.is_empty()) {
            self.stack.pop();
        }
        // A failed rollback leaves only the remaining names to restore.
        if (!self.undoing || report.result.is_err())
            && let Some(inverse) = &report.undo
        {
            if self.stack.len() >= MAX_UNDO {
                self.stack.remove(0);
            }
            self.stack.push(Arc::new(inverse.clone()));
        }
        Some(report)
    }
}

impl Browser {
    fn history_allowed(&self) -> bool {
        !self.choosing()
            && self.available()
            && !self.dialog_open()
            && !self.settings_open
            && self.inside().is_none()
            && !is_trash(&self.tab().path)
    }

    pub(super) fn undo(&mut self) {
        if !self.history_allowed() {
            return;
        }
        if let Some(last) = self.history.stack.last() {
            self.history.confirm = Some(last.describe());
        } else {
            self.status = Some((
                "Nothing to undo. FileWiz remembers renames and new folders in this window.".into(),
                false,
            ));
        }
    }

    pub(super) fn batch_rename(&mut self) {
        if !self.history_allowed() {
            return;
        }
        let tab = self.tab();
        let Some(listing) = tab.listing.as_ref() else {
            return;
        };
        let paths = listing
            .filtered(&tab.filter)
            .iter()
            .filter(|row| tab.selection.contains(&row.entry.path))
            .map(|row| row.entry.path.clone())
            .collect::<Vec<_>>();
        if paths.len() < 2 {
            self.status = Some((
                "Select at least two visible items to rename together.".into(),
                true,
            ));
            return;
        }
        self.history.editing = Some(Editor::new(paths));
    }

    pub(super) fn history_ui(&mut self, ctx: &Context) {
        if let Some(report) = self.history.poll(ctx) {
            self.operating = false;
            self.status = Some(match report.result {
                Ok(message) if !self.history.undoing && report.undo.is_some() => {
                    (format!("{message}  Ctrl+Z to undo."), false)
                }
                Ok(message) => (message, false),
                Err(message) => {
                    self.look_if_busy(&message);
                    (message, true)
                }
            });
            if !report.paths.is_empty() {
                if let Err(error) = self.commands.renamed(&report.paths) {
                    self.status = Some((error, true));
                }
                let renamed: HashMap<_, _> = report.paths.into_iter().collect();
                for tab in &mut self.tabs {
                    // Keep the renamed selection and keyboard focus across the relist.
                    tab.selection = std::mem::take(&mut tab.selection)
                        .into_iter()
                        .map(|path| renamed.get(&path).cloned().unwrap_or(path))
                        .collect();
                    for path in [&mut tab.cursor, &mut tab.anchor].into_iter().flatten() {
                        if let Some(new) = renamed.get(path) {
                            path.clone_from(new);
                        }
                    }
                    if let Some(new) = renamed.get(&tab.path) {
                        tab.path.clone_from(new);
                        tab.restore_address();
                    }
                }
            }
            self.sidebar.refresh();
            self.tabs.iter_mut().for_each(Tab::refresh);
            ctx.request_repaint();
        }
        if let Some(question) = &self.history.confirm {
            let answer = Dialog::new("Undo", question)
                .yes("Undo")
                .width(425.0)
                .show(ctx);
            if let Some(confirmed) = answer {
                self.history.confirm = None;
                if confirmed
                    && !self.operating
                    && let Some(last) = self.history.stack.last().cloned()
                {
                    self.operating = true;
                    self.status = None;
                    self.touched.clear();
                    self.history.start(true, move || last.run());
                    ctx.request_repaint();
                }
            }
        }
        if let Some(mut editor) = self.history.editing.take() {
            match editor.show(ctx) {
                Some(true) if !self.operating => {
                    if let Some(Ok(changes)) = editor.preview {
                        self.touched = changes.iter().map(|change| change.from.clone()).collect();
                        self.operating = true;
                        self.status = None;
                        self.history.start(false, move || renames::apply(&changes));
                        ctx.request_repaint();
                    }
                }
                None => self.history.editing = Some(editor),
                _ => {}
            }
        }
    }
}

type Preview = Result<Vec<Change>, String>;

struct Editor {
    paths: Arc<[PathBuf]>,
    pattern: Pattern,
    checking: Option<(Pattern, mpsc::Receiver<Preview>)>,
    preview: Option<Preview>,
    due: Instant,
}

impl Editor {
    fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            paths: paths.into(),
            pattern: Pattern {
                first: 1,
                digits: 3,
                ..Default::default()
            },
            checking: None,
            preview: Some(Err(
                "Enter a change or enable numbering to preview names.".to_owned()
            )),
            due: Instant::now(),
        }
    }

    fn check(&mut self, ctx: &Context) {
        if let Some((pattern, receive)) = &self.checking {
            let result = match receive.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(75));
                    return;
                }
                Err(_) => Err("Couldn’t check these filenames.".into()),
            };
            if *pattern == self.pattern {
                self.preview = Some(result);
            }
            self.checking = None;
        }
        if self.preview.is_some() {
            return;
        }
        if let Some(wait) = self.due.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(wait);
            return;
        }
        let paths = self.paths.clone();
        let pattern = self.pattern.clone();
        let (send, receive) = mpsc::channel();
        self.checking = Some((pattern.clone(), receive));
        let ctx = ctx.clone();
        ctx.request_repaint_after(Duration::from_millis(75));
        let _ = std::thread::Builder::new()
            .name("filewiz-name-preview".into())
            .spawn(move || {
                let _ = send.send(renames::plan(&paths, &pattern));
                ctx.request_repaint();
            });
    }

    fn show(&mut self, ctx: &Context) -> Option<bool> {
        self.check(ctx);
        let before = self.pattern.clone();
        let width = (ctx.content_rect().width() - 52.0).clamp(340.0, 570.0);
        let height = (ctx.content_rect().height() - 330.0).clamp(70.0, 280.0);
        let text = format!(
            "{} selected in list order. File extensions are kept.",
            self.paths.len()
        );
        let reply = Dialog::new("Rename items", &text)
            .yes("Rename")
            .width(width)
            .ready(matches!(self.preview, Some(Ok(_))))
            .show_with(ctx, |ui| {
                ui.horizontal(|ui| {
                    let half = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
                    ui.add(
                        wiz_ui::text_edit(ui, &mut self.pattern.find)
                            .hint_text("Find in name")
                            .desired_width(half - 12.0)
                            .char_limit(255),
                    );
                    ui.add(
                        wiz_ui::text_edit(ui, &mut self.pattern.replace)
                            .hint_text("Replace with")
                            .desired_width(half - 12.0)
                            .char_limit(255),
                    );
                });
                ui.horizontal(|ui| {
                    let half = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
                    ui.add(
                        wiz_ui::text_edit(ui, &mut self.pattern.prefix)
                            .hint_text("Prefix")
                            .desired_width(half - 12.0)
                            .char_limit(255),
                    );
                    ui.add(
                        wiz_ui::text_edit(ui, &mut self.pattern.suffix)
                            .hint_text("Suffix")
                            .desired_width(half - 12.0)
                            .char_limit(255),
                    );
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.pattern.number, "Number");
                    ui.add_enabled_ui(self.pattern.number, |ui| {
                        ui.label("Start");
                        ui.add(egui::DragValue::new(&mut self.pattern.first).range(0..=999_999));
                        ui.label("Digits");
                        ui.add(egui::DragValue::new(&mut self.pattern.digits).range(1..=8));
                    });
                });
                ui.separator();
                match &self.preview {
                    Some(Ok(changes)) => {
                        ui.label(format!("{} names will change", changes.len()));
                        egui::ScrollArea::vertical().max_height(height).show_rows(
                            ui,
                            22.0,
                            changes.len(),
                            |ui, rows| {
                                for index in rows {
                                    let change = &changes[index];
                                    ui.horizontal(|ui| {
                                        let w = (ui.available_width() - 48.0) * 0.5;
                                        let old = renames::name(&change.from);
                                        let new = renames::name(&change.to);
                                        ui.add_sized([w, 22.0], egui::Label::new(&old).truncate())
                                            .on_hover_text(old);
                                        ui.label("→");
                                        ui.add_sized([w, 22.0], egui::Label::new(&new).truncate())
                                            .on_hover_text(new);
                                    });
                                }
                            },
                        );
                    }
                    Some(Err(message)) => {
                        ui.label(message);
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Checking names…");
                        });
                    }
                }
            });
        if before != self.pattern {
            self.due = Instant::now() + Duration::from_millis(175);
            self.preview = None;
            ctx.request_repaint();
            if reply != Some(false) {
                return None;
            }
        }
        reply
    }
}
