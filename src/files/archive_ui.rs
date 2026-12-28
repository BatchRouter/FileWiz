//! Archives in the window: the list of one, shown like a folder, what its menus
//! offer, the question for a password and how far a job is.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Ui};
use wiz_ui::{Button, icons::Icon, transfer::Speed};

use super::model::{Listing, Request, Row};
use super::{Browser, is_trash};
use crate::archive::{self, LOCKED, Place, jobs};
use crate::catalog::{Entry, Kind};

#[derive(Clone)]
pub(super) enum Job {
    Extract {
        archive: PathBuf,
        /// Nothing means all of it.
        members: Vec<String>,
        /// The folder of the archive that they were chosen in.
        inner: String,
        into: jobs::Into,
        work: Arc<jobs::Work>,
    },
    Compress {
        paths: Vec<PathBuf>,
        folder: PathBuf,
        work: Arc<jobs::Work>,
    },
    /// Takes one file out and opens it.
    Open { archive: PathBuf, member: String },
}

pub(super) struct Done {
    pub job: Job,
    pub result: Result<String, String>,
}

/// Runs on a thread of its own.
pub(super) fn perform(job: Job) -> Done {
    let result = match &job {
        Job::Extract {
            archive,
            members,
            inner,
            into,
            work,
        } => jobs::extract(archive, members, inner, into, work).map_err(str::to_owned),
        Job::Compress {
            paths,
            folder,
            work,
        } => jobs::compress(paths, folder, work),
        Job::Open { archive, member } => jobs::take_out(archive, member, &|| false)
            .map_err(str::to_owned)
            .and_then(|copy| {
                crate::catalog::launch(&Entry {
                    label: member.clone(),
                    path: copy,
                    kind: Kind::File,
                })
            })
            .map(|()| String::new()),
    };
    Done { job, result }
}

/// The folder of an archive as a list, or `None` for a path that does not go
/// into one. Call away from drawing.
pub(super) fn listed(path: &Path, show_hidden: bool) -> Option<Result<Listing, String>> {
    let place = archive::split(path)?;
    let index = match jobs::list(&place.archive, &|| false) {
        Ok(index) => index,
        Err(message) => return Some(Err(message.to_owned())),
    };
    Some(rows(&place, &index, show_hidden))
}

fn rows(place: &Place, index: &archive::Index, show_hidden: bool) -> Result<Listing, String> {
    let names = index
        .folder(&place.inner)
        .ok_or("This folder is not in the archive.")?;
    let here = if place.inner.is_empty() {
        place.archive.clone()
    } else {
        place.archive.join(&place.inner)
    };
    let mut listing = Listing {
        rows: Vec::new(),
        folders: 0,
        limited: index.limited,
        skipped: 0,
        archive: Some(place.clone()),
    };
    for (name, node) in names {
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if listing.rows.len() == super::model::MAX_ROWS {
            listing.limited = true;
            break;
        }
        listing.folders += usize::from(node.folder);
        let path = here.join(name);
        let file_type = if node.folder {
            "Folder".to_owned()
        } else {
            path.extension().map_or_else(
                || "File".to_owned(),
                |end| format!("{} file", end.to_string_lossy().to_uppercase()),
            )
        };
        listing.rows.push(Row {
            tag: None,
            search_name: name.to_lowercase(),
            entry: Entry {
                label: name.clone(),
                path,
                kind: if node.folder {
                    Kind::Folder
                } else {
                    Kind::File
                },
            },
            file_type,
            modified: node
                .modified
                .and_then(|at| u64::try_from(at).ok())
                .unwrap_or(0),
            modified_label: node.modified.map_or_else(|| "—".to_owned(), date),
            bytes: node.size,
        });
    }
    Ok(listing)
}

#[cfg(target_os = "linux")]
fn date(seconds: i64) -> String {
    crate::native::date_label(seconds)
}

#[cfg(windows)]
fn date(seconds: i64) -> String {
    // Windows counts 100 ns from the year 1601.
    let ticks = seconds
        .saturating_add(11_644_473_600)
        .saturating_mul(10_000_000);
    super::model::local_date(u64::try_from(ticks).unwrap_or(0))
}

/// What the menu of a row can ask for, beside the usual.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Extra {
    Here,
    Named,
    To,
    Compress,
    UsedBy,
}

pub(super) struct Menu<'a> {
    pub entry: &'a Entry,
    pub inside: bool,
    /// How many items the menu is for.
    pub count: usize,
    pub available: bool,
}

/// The entries that are offered. `name` is what "Extract to" makes a folder of.
fn offers(menu: &Menu<'_>, installed: bool) -> Vec<(Extra, String)> {
    let mut offers = Vec::new();
    if menu.inside {
        offers.push((Extra::Here, "Extract here".to_owned()));
        offers.push((Extra::To, "Extract to…".to_owned()));
        return offers;
    }
    let file = menu.entry.kind == Kind::File;
    if installed && menu.count == 1 && file && archive::is_archive(&menu.entry.path) {
        offers.push((Extra::Here, "Extract here".to_owned()));
        let name = archive::stem(&menu.entry.path);
        offers.push((Extra::Named, format!("Extract to “{name}”")));
        offers.push((Extra::To, "Extract to…".to_owned()));
    }
    if installed {
        offers.push((Extra::Compress, "Compress to a ZIP".to_owned()));
    }
    if menu.count == 1 {
        offers.push((Extra::UsedBy, "Used by…".to_owned()));
    }
    offers
}

pub(super) fn menu(ui: &mut Ui, menu: &Menu<'_>) -> Option<Extra> {
    let offers = offers(menu, archive::installed());
    if offers.is_empty() {
        return None;
    }
    ui.separator();
    let mut chosen = None;
    for (extra, label) in offers {
        if ui
            .add_enabled(menu.available, egui::Button::new(label))
            .clicked()
        {
            chosen = Some(extra);
            ui.close();
        }
    }
    chosen
}

pub(super) struct Card {
    pub(super) work: Arc<jobs::Work>,
    pub(super) title: String,
    pub(super) places: String,
    pub(super) begun: Instant,
    pub(super) speed: Speed,
    /// Whether the graph of its speed is open.
    pub(super) details: bool,
}

pub(super) struct Unlock {
    pub(super) archive: PathBuf,
    pub(super) password: String,
    pub(super) wrong: bool,
    /// Without one, the list is read again.
    pub(super) then: Option<Job>,
}

pub(super) struct ExtractTo {
    pub(super) job: Job,
    pub(super) folder: String,
}

#[derive(Default)]
pub(super) struct Archives {
    pub(super) card: Option<Card>,
    pub(super) unlock: Option<Unlock>,
    pub(super) to: Option<ExtractTo>,
    /// The tab and revision whose password was asked for, so that it is asked
    /// once and not again after Cancel.
    asked: Option<(u64, u64)>,
}

impl Archives {
    pub fn dialog_open(&self) -> bool {
        self.unlock.is_some() || self.to.is_some()
    }
}

/// The absolute folder a typed text means.
pub(super) fn typed(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    #[cfg(target_os = "linux")]
    if let Some(rest) = text.strip_prefix("~/") {
        return crate::native::home().map(|home| home.join(rest));
    }
    Some(PathBuf::from(text)).filter(|path| path.is_absolute())
}

pub(super) fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

impl Browser {
    /// The archive and folder that the open list is in.
    pub(super) fn inside(&self) -> Option<&Place> {
        self.tab().listing.as_ref()?.archive.as_ref()
    }

    /// Opens a row that has to do with an archive. False for any other.
    pub(super) fn enter(&mut self, entry: &Entry) -> bool {
        if let Some(place) = self.inside() {
            if entry.kind == Kind::Folder {
                return false;
            }
            let archive = place.archive.clone();
            if let Some(member) = member(&archive, &entry.path) {
                self.open_member(Job::Open { archive, member });
            }
            return true;
        }
        let opens = entry.kind == Kind::File
            && archive::is_archive(&entry.path)
            && !is_trash(&self.tab().path)
            && archive::installed();
        if opens {
            self.status = None;
            self.tab_mut().navigate(entry.path.clone());
        }
        opens
    }

    fn open_member(&mut self, job: Job) {
        if !self.opening {
            self.opening = self.requests.send(Request::Archive(job)).is_ok();
        }
    }

    pub(super) fn start(&mut self, job: Job) {
        if self.operating {
            return;
        }
        let (work, title, places) = match &job {
            Job::Extract {
                archive,
                into,
                work,
                ..
            } => {
                let (jobs::Into::Here(to) | jobs::Into::Folder(to) | jobs::Into::New(to)) = into;
                self.touched = vec![to.clone()];
                let title = format!("Extracting {}", file_name(archive));
                (work.clone(), title, format!("To {}", file_name(to)))
            }
            Job::Compress {
                paths,
                folder,
                work,
            } => {
                self.touched.clone_from(paths);
                let name = jobs::zip_name(paths, folder);
                let places = format!("In {}", file_name(folder));
                (work.clone(), format!("Making {name}"), places)
            }
            Job::Open { .. } => return self.open_member(job),
        };
        self.archives.card = Some(Card {
            work,
            title,
            places,
            begun: Instant::now(),
            speed: Speed::default(),
            details: false,
        });
        self.send(Request::Archive(job));
    }

    /// Takes in how a job ended.
    pub(super) fn archive_done(&mut self, done: Done) {
        if matches!(done.job, Job::Open { .. }) {
            self.opening = false;
        } else {
            self.operating = false;
            self.archives.card = None;
            self.tabs.iter_mut().for_each(super::model::Tab::refresh);
        }
        match done.result {
            Ok(message) if message.is_empty() => {}
            Ok(message) => self.status = Some((message, false)),
            Err(error) if error == LOCKED => {
                let archive = match &done.job {
                    Job::Extract { archive, .. } | Job::Open { archive, .. } => archive.clone(),
                    Job::Compress { .. } => return,
                };
                self.ask_password(archive, Some(done.job));
            }
            Err(error) => {
                self.look_if_busy(&error);
                self.status = Some((error, true));
            }
        }
    }

    fn ask_password(&mut self, archive: PathBuf, then: Option<Job>) {
        self.archives.unlock = Some(Unlock {
            wrong: jobs::has_password(&archive),
            archive,
            password: String::new(),
            then,
        });
    }

    /// Asks for the password of a list that needs it, once.
    pub(super) fn ask_for_locked_list(&mut self) {
        let tab = self.tab();
        let seen = Some((tab.id, tab.revision));
        if tab.busy
            || tab.error.as_deref() != Some(LOCKED)
            || self.archives.asked == seen
            || self.dialog_open()
        {
            return;
        }
        let path = tab.path.clone();
        self.archives.asked = seen;
        if let Some(place) = archive::split_with(&path, |at| at.extension().is_some()) {
            self.ask_password(place.archive, None);
        }
    }

    /// What can be done when the list of an archive could not be read.
    pub(super) fn archive_failed(&mut self, ui: &mut Ui) {
        let path = self.tab().path.clone();
        if !archive::is_archive(&path) || !archive::installed() {
            return;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if self.tab().error.as_deref() == Some(LOCKED) && ui.button("Enter password").clicked()
            {
                self.archives.asked = None;
            }
            if ui.button("Open in its app").clicked() {
                let entry = Entry {
                    label: file_name(&path),
                    path: path.clone(),
                    kind: Kind::File,
                };
                if !self.opening {
                    self.opening = self.requests.send(Request::Open(entry)).is_ok();
                }
            }
        });
    }

    fn selected_members(&self, place: &Place) -> Vec<String> {
        let tab = self.tab();
        let Some(listing) = &tab.listing else {
            return Vec::new();
        };
        listing
            .rows
            .iter()
            .filter(|row| tab.selection.contains(&row.entry.path))
            .filter_map(|row| member(&place.archive, &row.entry.path))
            .collect()
    }

    fn selected_items(&self) -> Vec<PathBuf> {
        let tab = self.tab();
        let Some(listing) = &tab.listing else {
            return Vec::new();
        };
        listing
            .rows
            .iter()
            .map(|row| &row.entry.path)
            .filter(|path| tab.selection.contains(*path))
            .cloned()
            .collect()
    }

    /// Does what a menu or the bar asked for. `path` is the row it was on.
    pub(super) fn extra(&mut self, extra: Extra, path: Option<&Path>) {
        if !self.available() {
            return;
        }
        match extra {
            Extra::Compress => {
                let paths = self.selected_items();
                if !paths.is_empty() {
                    let folder = self.tab().path.clone();
                    self.start(Job::Compress {
                        paths,
                        folder,
                        work: Arc::default(),
                    });
                }
            }
            Extra::UsedBy => {
                if let Some(path) = path {
                    self.used_by(vec![path.to_owned()]);
                }
            }
            Extra::Here | Extra::Named | Extra::To => {
                let inside = self.inside().cloned();
                let (archive, members, inner) = match &inside {
                    Some(place) => {
                        let members = self.selected_members(place);
                        let inner = if members.is_empty() {
                            String::new()
                        } else {
                            place.inner.clone()
                        };
                        (place.archive.clone(), members, inner)
                    }
                    None => match path {
                        Some(path) => (path.to_owned(), Vec::new(), String::new()),
                        None => return,
                    },
                };
                let Some(beside) = archive.parent().map(Path::to_path_buf) else {
                    return;
                };
                let named = beside.join(archive::stem(&archive));
                let into = match extra {
                    Extra::Here => jobs::Into::Here(beside),
                    _ => jobs::Into::New(named.clone()),
                };
                let job = Job::Extract {
                    archive,
                    members,
                    inner,
                    into,
                    work: Arc::default(),
                };
                if extra == Extra::To {
                    self.archives.to = Some(ExtractTo {
                        job,
                        folder: named.to_string_lossy().into_owned(),
                    });
                } else {
                    self.start(job);
                }
            }
        }
    }

    /// The buttons above the list of an archive.
    pub(super) fn archive_bar(&mut self, ui: &mut Ui) {
        let available = self.available();
        let some = !self.tab().selection.is_empty();
        let mut asked = None;
        ui.horizontal(|ui| {
            let here = Button::primary(
                Icon::Extract,
                if some {
                    "Extract selected here"
                } else {
                    "Extract all here"
                },
            );
            if ui.add_enabled(available, here).clicked() {
                asked = Some(Extra::Here);
            }
            let to = Button::quiet(Icon::Folder, "Extract to…");
            if ui.add_enabled(available, to).clicked() {
                asked = Some(Extra::To);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.view_menu(ui, true);
            });
        });
        if let Some(extra) = asked {
            self.extra(extra, None);
        }
    }
}

/// The name of a row within its archive.
fn member(archive: &Path, path: &Path) -> Option<String> {
    let place = archive::split_with(path, |at| at == archive)?;
    Some(place.inner).filter(|inner| !inner.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(menu: &Menu<'_>, installed: bool) -> Vec<String> {
        offers(menu, installed)
            .into_iter()
            .map(|offer| offer.1)
            .collect()
    }

    #[test]
    fn a_menu_offers_what_fits_the_item() {
        let entry = |name: &str, kind| Entry {
            label: name.into(),
            path: name.into(),
            kind,
        };
        let zip = entry("a.tar.gz", Kind::File);
        let mut menu = Menu {
            entry: &zip,
            inside: false,
            count: 1,
            available: true,
        };
        assert_eq!(
            labels(&menu, true),
            [
                "Extract here",
                "Extract to “a”",
                "Extract to…",
                "Compress to a ZIP",
                "Used by…"
            ]
        );
        assert_eq!(labels(&menu, false), ["Used by…"]);
        menu.count = 2;
        assert_eq!(labels(&menu, true), ["Compress to a ZIP"]);
        menu.inside = true;
        assert_eq!(labels(&menu, true), ["Extract here", "Extract to…"]);
    }

    #[test]
    fn a_folder_of_an_archive_lists_like_a_folder() {
        let json = br#"[{"name":"d/.x","size":1,"is_dir":false},{"name":"d/b.txt","size":2,"is_dir":false}]"#;
        let index = archive::parse(json).unwrap();
        let place = Place {
            archive: "/t/a.zip".into(),
            inner: "d".into(),
        };
        let listing = rows(&place, &index, false).unwrap();
        assert_eq!(listing.rows.len(), 1);
        assert_eq!(listing.rows[0].entry.path, Path::new("/t/a.zip/d/b.txt"));
        assert_eq!(listing.rows[0].file_type, "TXT file");
        assert_eq!(
            member(&place.archive, &listing.rows[0].entry.path).as_deref(),
            Some("d/b.txt")
        );
        assert_eq!(rows(&place, &index, true).unwrap().rows.len(), 2);
        let gone = Place {
            inner: "no".into(),
            ..place
        };
        assert!(rows(&gone, &index, true).is_err());
    }
}
