use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use eframe::egui;

use super::Browser;
use super::model::{Column, Request, Row};
use crate::catalog::Kind;

const VERIFY_DEADLINE: Duration = Duration::from_secs(25);

enum Step {
    Root,
    Source,
    Filter,
    Screenshot,
    WaitForImage,
    WaitForSave,
    Back,
    Forward,
    NewTab,
    Split,
    SplitCapture,
    SplitSaved,
    PreparePreview,
    TextPreview,
    ImageListing,
    ImagePreview,
    PreviewCapture,
    PreviewSaved,
}

pub(super) struct Probe {
    root: PathBuf,
    deadline: Instant,
    step: Step,
    verdict: Sender<Result<(), &'static str>>,
}

impl Probe {
    pub fn new(root: PathBuf, verdict: Sender<Result<(), &'static str>>) -> Self {
        Self {
            root,
            deadline: Instant::now() + VERIFY_DEADLINE,
            step: Step::Root,
            verdict,
        }
    }

    pub fn finish(self, result: Result<(), &'static str>) {
        let _ = self.verdict.send(result);
    }

    pub fn advance(
        &mut self,
        browser: &mut Browser,
        ctx: &egui::Context,
    ) -> Result<bool, &'static str> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Files verification timed out.");
        }
        ctx.request_repaint_after(remaining);
        let tab = browser.tab();
        if tab.error.is_some() {
            return Err("Files verification encountered a folder read error.");
        }
        let Some(listing) = tab.listing.as_ref().filter(|_| !tab.busy) else {
            return Ok(false);
        };
        let source = self.root.join("src");
        match self.step {
            Step::Root => {
                let folder = listing
                    .rows
                    .iter()
                    .find(|row| row.entry.kind == Kind::Folder && row.entry.path == source)
                    .ok_or("Files verification could not find src in the root.")?;
                browser.activate(folder.entry.clone());
                // Optional sample tree for checking indentation of an empty
                // branch between siblings, without touching saved locations.
                let documents = self.root.join("Documents");
                let projects = documents.join("Projects");
                let archive = projects.join("Archive");
                let notes = archive.join("Notes");
                if notes.is_dir() {
                    for path in [documents, projects, archive, notes] {
                        browser.sidebar.expand(ctx, path);
                    }
                }
                self.step = Step::Source;
            }
            Step::Source => {
                if tab.path != source || !listing.rows.iter().any(is_main_rs) {
                    return Err("Files verification could not find main.rs in src.");
                }
                let tab = browser.tab_mut();
                tab.filter = "main.rs".into();
                tab.set_sort(Column::Size);
                self.step = Step::Filter;
                ctx.request_repaint();
            }
            Step::Filter => {
                let matched = listing.filtered(&tab.filter);
                if !matched.iter().any(|row| is_main_rs(row)) || matched.len() >= listing.rows.len()
                {
                    return Err("Files verification found unexpected filename filter results.");
                }
                if tab.sort.column != Column::Size
                    || tab.sort.ascending
                    || !listing
                        .rows
                        .windows(2)
                        .all(|pair| tab.sort.compare(&pair[0], &pair[1]).is_le())
                {
                    return Err("Files verification found unexpected size ordering.");
                }
                let tab = browser.tab_mut();
                tab.filter.clear();
                tab.set_sort(Column::Name);
                self.step = Step::Screenshot;
                ctx.request_repaint();
            }
            Step::Screenshot => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                self.step = Step::WaitForImage;
            }
            Step::WaitForImage => {
                let image = ctx.input(|input| {
                    input.events.iter().find_map(|event| {
                        if let egui::Event::Screenshot { image, .. } = event {
                            Some(image.clone())
                        } else {
                            None
                        }
                    })
                });
                if let Some(image) = image {
                    browser
                        .requests
                        .send(Request::Capture("evidence/filewiz.png", image))
                        .map_err(|_| "Files verification could not queue the screenshot.")?;
                    self.step = Step::WaitForSave;
                }
            }
            Step::WaitForSave => match browser.captured.take() {
                Some(true) => {
                    browser.tab_mut().go_back();
                    self.step = Step::Back;
                }
                Some(false) => {
                    return Err("Files verification could not save evidence/filewiz.png.");
                }
                None => {}
            },
            Step::Back => {
                if tab.path != self.root
                    || !tab.filter.is_empty()
                    || tab.forward.last() != Some(&source)
                {
                    return Err("Files verification did not return to the original folder.");
                }
                browser.tab_mut().go_forward();
                self.step = Step::Forward;
            }
            Step::Forward => {
                if tab.path != source || !listing.rows.iter().any(is_main_rs) {
                    return Err("Files verification did not go forward to src.");
                }
                browser.new_tab(self.root.clone());
                self.step = Step::NewTab;
            }
            Step::NewTab => {
                if tab.path != self.root
                    || !tab.back.is_empty()
                    || !tab.forward.is_empty()
                    || browser.tabs.len() != 2
                {
                    return Err("Files verification found incorrect new-tab history.");
                }
                browser.switch_tab(0);
                browser.toggle_split();
                browser.views.toggle_grid();
                self.step = Step::Split;
            }
            Step::Split => {
                if !browser.split_enabled() || !browser.views.grid() {
                    return Err("FileWiz could not show the thumbnail grid in a split window.");
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                self.step = Step::SplitCapture;
            }
            Step::SplitCapture => {
                let image = ctx.input(|i| {
                    i.events.iter().find_map(|event| match event {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(image) = image {
                    browser
                        .requests
                        .send(Request::Capture("evidence/filewiz-split.png", image))
                        .map_err(|_| "Could not capture split view.")?;
                    self.step = Step::SplitSaved;
                }
            }
            Step::SplitSaved => {
                if let Some(saved) = browser.captured.take() {
                    if !saved {
                        return Err("Could not save split view.");
                    }
                    browser.toggle_split();
                    browser.views.toggle_grid();
                    self.step = Step::PreparePreview;
                }
            }
            Step::PreparePreview => {
                let first = browser.tab();
                if first.path != source || first.back.back() != Some(&self.root) {
                    return Err("Files verification lost the original tab history.");
                }
                if browser.prefs.is_favorite(&source) {
                    return Err(
                        "FileWiz verification must start with an isolated preference store.",
                    );
                }
                browser
                    .prefs
                    .toggle_favorite(&source)
                    .map_err(|_| "Cannot pin the source folder")?;
                if !browser.prefs.is_favorite(&source) {
                    return Err("Pin was not retained");
                }
                browser.prefs.compact = true;
                browser.prefs.show_preview = true;
                browser
                    .tab_mut()
                    .select(source.join("main.rs"), &[], false, false);
                self.step = Step::TextPreview;
                ctx.request_repaint();
            }
            Step::TextPreview => {
                if browser.preview.ready_for(&source.join("main.rs")) {
                    browser.switch_tab(1);
                    browser.tab_mut().navigate(self.root.join("evidence"));
                    self.step = Step::ImageListing;
                    ctx.request_repaint();
                }
            }
            Step::ImageListing => {
                let folder = self.root.join("evidence");
                if tab.path != folder {
                    return Err("Wrong folder in the image preview probe");
                }
                let example = if listing.rows.iter().any(|r| r.entry.label == "launcher.png") {
                    folder.join("launcher.png")
                } else {
                    folder.join("filewiz.png")
                };
                let index = listing
                    .rows
                    .iter()
                    .position(|row| row.entry.path == example)
                    .ok_or("Missing FileWiz image fixture")?;
                let tab = browser.tab_mut();
                tab.select(example, &[], false, false);
                tab.reveal = Some(index);
                self.step = Step::ImagePreview;
                ctx.request_repaint();
            }
            Step::ImagePreview => {
                let selected = tab.cursor.as_deref().ok_or("Lost preview selection")?;
                if browser.preview.ready_for(selected) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                    self.step = Step::PreviewCapture;
                }
            }
            Step::PreviewCapture => {
                let image = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(image) = image {
                    browser
                        .requests
                        .send(Request::Capture("evidence/filewiz-preview.png", image))
                        .map_err(|_| "Cannot queue the FileWiz preview screenshot")?;
                    self.step = Step::PreviewSaved;
                }
            }
            Step::PreviewSaved => {
                let Some(saved) = browser.captured.take() else {
                    return Ok(false);
                };
                if !saved {
                    return Err("Cannot write the FileWiz preview screenshot");
                }
                browser.close_tab(1);
                browser
                    .prefs
                    .toggle_favorite(&source)
                    .map_err(|_| "Cannot unpin test folder")?;
                if browser.prefs.is_favorite(&source) {
                    return Err("Unpin failed");
                }
                crate::log(
                    "PASS FileWiz read-only text and PNG previews, favorites and compact rows",
                );
                return Ok(browser.tabs.len() == 1);
            }
        }
        Ok(false)
    }
}

fn is_main_rs(row: &Row) -> bool {
    row.entry.kind == Kind::File && row.entry.label == "main.rs"
}
