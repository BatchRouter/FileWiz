use std::cmp::Ordering;
use std::collections::{HashSet, VecDeque};
#[cfg(any(windows, test))]
use std::fs;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(windows)]
use std::ptr::null;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use eframe::egui;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, GetLogicalDrives,
};
#[cfg(windows)]
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx};

use crate::catalog::{self, Entry, Kind};
use crate::file_ops::{self, Operation};

#[cfg(target_os = "linux")]
#[path = "../linux/listing.rs"]
mod os;
#[cfg(target_os = "linux")]
pub(super) use os::{drives, list};

pub(super) const MAX_ROWS: usize = 6_000;
const MAX_SCAN: usize = 24_000;
const MAX_HISTORY: usize = 64;

pub(super) struct Row {
    pub entry: Entry,
    pub search_name: String,
    pub tag: Option<String>,
    pub file_type: String,
    pub modified: u64,
    pub modified_label: String,
    pub bytes: u64,
}

pub(super) struct Listing {
    pub rows: Vec<Row>,
    pub folders: usize,
    pub limited: bool,
    pub skipped: usize,
    /// Set when this is a folder in an archive.
    pub archive: Option<crate::archive::Place>,
}

impl Listing {
    pub fn filtered(&self, query: &str) -> Vec<&Row> {
        let query = query.trim().to_lowercase();
        self.rows
            .iter()
            .filter(|row| {
                super::commands::matches_filter(&row.search_name, row.tag.as_deref(), &query)
            })
            .collect()
    }

    pub fn sort(&mut self, sort: Sort) {
        self.rows
            .sort_unstable_by(|left, right| sort.compare(left, right));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Column {
    Name,
    Modified,
    Kind,
    Size,
}

impl Column {
    pub const ALL: [Self; 4] = [Self::Name, Self::Modified, Self::Kind, Self::Size];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Modified => "Date modified",
            Self::Kind => "Type",
            Self::Size => "Size",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Sort {
    pub column: Column,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            column: Column::Name,
            ascending: true,
        }
    }
}

impl Sort {
    pub fn compare(self, left: &Row, right: &Row) -> Ordering {
        let folders_first =
            (left.entry.kind != Kind::Folder).cmp(&(right.entry.kind != Kind::Folder));
        folders_first.then_with(|| {
            let column = match self.column {
                Column::Name => compare_names(&left.search_name, &right.search_name),
                Column::Modified => left.modified.cmp(&right.modified),
                Column::Kind => left.file_type.cmp(&right.file_type),
                Column::Size => left.bytes.cmp(&right.bytes),
            };
            (if self.ascending {
                column
            } else {
                column.reverse()
            })
            .then_with(|| compare_names(&left.search_name, &right.search_name))
            .then_with(|| left.entry.path.cmp(&right.entry.path))
        })
    }
}

/// Compare digit runs by magnitude without parsing them into a fixed-width number.
fn compare_names(left: &str, right: &str) -> Ordering {
    let mut left = left.as_bytes();
    let mut right = right.as_bytes();
    while let (Some(a), Some(b)) = (left.first(), right.first()) {
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let (a, rest_left) = split_number(left);
            let (b, rest_right) = split_number(right);
            let order = compare_numbers(a, b);
            if order != Ordering::Equal {
                return order;
            }
            left = rest_left;
            right = rest_right;
        } else if a == b {
            left = &left[1..];
            right = &right[1..];
        } else {
            return a.cmp(b);
        }
    }
    left.len().cmp(&right.len())
}

fn split_number(name: &[u8]) -> (&[u8], &[u8]) {
    let digits = name.iter().take_while(|byte| byte.is_ascii_digit()).count();
    name.split_at(digits)
}

fn compare_numbers(left: &[u8], right: &[u8]) -> Ordering {
    fn significant(digits: &[u8]) -> &[u8] {
        let zeros = digits.iter().take_while(|&&byte| byte == b'0').count();
        &digits[zeros..]
    }
    let a = significant(left);
    let b = significant(right);
    a.len()
        .cmp(&b.len())
        .then_with(|| a.cmp(b))
        .then_with(|| left.len().cmp(&right.len()))
}

/// What the address field says for a folder.
fn address_of(path: &std::path::Path) -> String {
    if super::is_trash(path) {
        "Trash".to_owned()
    } else {
        path.to_string_lossy().into_owned()
    }
}

pub(super) struct Tab {
    pub id: u64,
    pub revision: u64,
    pub path: PathBuf,
    pub address: String,
    pub filter: String,
    pub back: VecDeque<PathBuf>,
    pub forward: Vec<PathBuf>,
    pub sort: Sort,
    pub show_hidden: bool,
    pub listing: Option<Listing>,
    pub queued: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub selection: HashSet<PathBuf>,
    pub anchor: Option<PathBuf>,
    pub cursor: Option<PathBuf>,
    pub reveal: Option<usize>,
}

impl Tab {
    pub fn new(id: u64, path: PathBuf, show_hidden: bool, sort: Sort) -> Self {
        Self {
            id,
            revision: 0,
            address: address_of(&path),
            path,
            filter: String::new(),
            back: VecDeque::new(),
            forward: Vec::new(),
            sort,
            show_hidden,
            listing: None,
            queued: true,
            busy: true,
            error: None,
            selection: HashSet::new(),
            anchor: None,
            cursor: None,
            reveal: None,
        }
    }

    pub fn navigate(&mut self, path: PathBuf) {
        if self.path == path {
            self.restore_address();
            return;
        }
        self.push_back();
        self.forward.clear();
        self.show(path);
    }

    pub fn go_back(&mut self) {
        if let Some(path) = self.back.pop_back() {
            self.forward.push(self.path.clone());
            self.show(path);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(path) = self.forward.pop() {
            self.push_back();
            self.show(path);
        }
    }

    pub fn restore_address(&mut self) {
        self.address = address_of(&self.path);
    }

    pub fn refresh(&mut self) {
        self.revision += 1;
        self.queued = true;
        self.busy = true;
        self.error = None;
    }

    pub fn set_sort(&mut self, column: Column) {
        self.sort.ascending = if self.sort.column == column {
            !self.sort.ascending
        } else {
            !matches!(column, Column::Modified | Column::Size)
        };
        self.sort.column = column;
        if let Some(listing) = &mut self.listing {
            listing.sort(self.sort);
        }
    }

    pub fn apply_listing(&mut self, result: Result<Listing, String>) {
        self.busy = false;
        match result {
            Ok(mut listing) => {
                listing.sort(self.sort);
                if !self.selection.is_empty() || self.anchor.is_some() || self.cursor.is_some() {
                    let paths: HashSet<_> = listing
                        .rows
                        .iter()
                        .map(|row| row.entry.path.as_path())
                        .collect();
                    self.selection.retain(|path| paths.contains(path.as_path()));
                    if self
                        .anchor
                        .as_ref()
                        .is_some_and(|path| !paths.contains(path.as_path()))
                    {
                        self.anchor = None;
                    }
                    if self
                        .cursor
                        .as_ref()
                        .is_some_and(|path| !paths.contains(path.as_path()))
                    {
                        self.cursor = None;
                    }
                }
                self.listing = Some(listing);
                self.error = None;
            }
            Err(error) => {
                self.listing = None;
                self.error = Some(error);
                self.clear_selection();
            }
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
        self.anchor = None;
        self.cursor = None;
        self.reveal = None;
    }

    pub fn select(&mut self, path: PathBuf, range: &[PathBuf], ctrl: bool, shift: bool) {
        if shift && !range.is_empty() {
            if !ctrl {
                self.selection.clear();
            }
            if self.anchor.is_none() {
                self.anchor = self.cursor.clone().or_else(|| Some(path.clone()));
            }
            self.selection.extend(range.iter().cloned());
        } else {
            if !ctrl {
                self.selection.clear();
            }
            if !ctrl || !self.selection.remove(&path) {
                self.selection.insert(path.clone());
            }
            self.anchor = Some(path.clone());
        }
        self.cursor = Some(path);
    }

    fn push_back(&mut self) {
        if self.back.len() == MAX_HISTORY {
            self.back.pop_front();
        }
        self.back.push_back(self.path.clone());
    }

    fn show(&mut self, path: PathBuf) {
        self.path = path;
        self.restore_address();
        self.filter.clear();
        self.listing = None;
        self.clear_selection();
        self.refresh();
    }
}

pub(super) enum Request {
    List {
        tab: u64,
        revision: u64,
        path: PathBuf,
        show_hidden: bool,
    },
    Open(Entry),
    Operate {
        operation: Operation,
        progress: crate::Progress,
        refresh: bool,
    },
    Capture(&'static str, Arc<egui::ColorImage>),
    #[cfg(target_os = "linux")]
    Trash(crate::file_ops::trash::Job),
    Archive(super::archive_ui::Job),
    InUse(Vec<PathBuf>),
    AskClose(crate::in_use::Holder),
}

pub(super) enum Event {
    Places {
        places: Vec<Entry>,
        drives: Vec<Entry>,
    },
    Listed {
        tab: u64,
        revision: u64,
        result: Result<Listing, String>,
    },
    Opened(Result<(), String>),
    Operated {
        result: Result<String, String>,
        refresh: bool,
    },
    Captured(bool),
    Archive(super::archive_ui::Done),
    InUse(Vec<PathBuf>, crate::in_use::Users),
    Asked(Result<String, String>),
}

/// Runs slow work on a thread of its own, so nothing waits behind it.
fn on_its_own(
    name: &str,
    updates: &Sender<Event>,
    ctx: &egui::Context,
    work: impl FnOnce() -> Event + Send + 'static,
) -> std::io::Result<()> {
    let (updates, ctx) = (updates.clone(), ctx.clone());
    thread::Builder::new().name(name.into()).spawn(move || {
        let _ = updates.send(work());
        ctx.request_repaint();
    })?;
    Ok(())
}

pub(super) fn worker(
    owner: isize,
    ctx: &egui::Context,
    fixture: Option<PathBuf>,
) -> std::io::Result<(Sender<Request>, Receiver<Event>)> {
    let (requests, jobs) = mpsc::channel();
    let (updates, events) = mpsc::channel();
    let ctx = ctx.clone();
    thread::Builder::new()
        .name("filewiz-worker".into())
        .spawn(move || {
            let (places, drives) = if let Some(root) = fixture {
                let places = ["Workspace", "Documents", "Images"]
                    .into_iter()
                    .map(|label| Entry {
                        label: label.to_owned(),
                        path: if label == "Workspace" {
                            root.clone()
                        } else {
                            root.join(label)
                        },
                        kind: Kind::Folder,
                    })
                    .filter(|entry| entry.path.is_dir())
                    .collect();
                #[cfg(windows)]
                let drives = ["C:", "N:", "E:"]
                    .map(|letter| Entry {
                        label: letter.into(),
                        path: PathBuf::from(format!("{letter}\\")),
                        kind: Kind::Folder,
                    })
                    .to_vec();
                #[cfg(not(windows))]
                let drives = Vec::new();
                (places, drives)
            } else {
                (catalog::places(), drives())
            };
            if updates.send(Event::Places { places, drives }).is_err() {
                return;
            }
            ctx.request_repaint();
            for request in jobs {
                let event = match request {
                    Request::List {
                        tab,
                        revision,
                        path,
                        show_hidden,
                    } => on_its_own("filewiz-list", &updates, &ctx, move || Event::Listed {
                        tab,
                        revision,
                        result: super::archive_ui::listed(&path, show_hidden)
                            .unwrap_or_else(|| list(&path, show_hidden)),
                    })
                    .err()
                    .map(|error| Event::Listed {
                        tab,
                        revision,
                        result: Err(format!("Could not open folder ({error}).")),
                    }),
                    // A Windows prompt can hold this up.
                    Request::Open(entry) => on_its_own("filewiz-open", &updates, &ctx, move || {
                        Event::Opened(catalog::launch(&entry))
                    })
                    .err()
                    .map(|error| {
                        Event::Opened(Err(format!("Could not open the selected item ({error}).")))
                    }),
                    Request::Operate {
                        operation,
                        progress,
                        refresh,
                    } => on_its_own("filewiz-operate", &updates, &ctx, move || Event::Operated {
                        result: file_ops::perform_with(owner, operation, &progress),
                        refresh,
                    })
                    .err()
                    .map(|error| Event::Operated {
                        result: Err(format!("Could not start the file operation ({error}).")),
                        refresh: false,
                    }),
                    #[cfg(target_os = "linux")]
                    Request::Trash(job) => {
                        on_its_own("filewiz-trash", &updates, &ctx, move || Event::Operated {
                            result: crate::file_ops::trash::perform(job),
                            refresh: true,
                        })
                        .err()
                        .map(|error| Event::Operated {
                            result: Err(format!("Could not start the file operation ({error}).")),
                            refresh: false,
                        })
                    }
                    Request::Archive(job) => {
                        let back = job.clone();
                        on_its_own("filewiz-archive", &updates, &ctx, move || {
                            Event::Archive(super::archive_ui::perform(job))
                        })
                        .err()
                        .map(|error| {
                            Event::Archive(super::archive_ui::Done {
                                job: back,
                                result: Err(format!("Could not start ({error}).")),
                            })
                        })
                    }
                    Request::InUse(items) => {
                        on_its_own("filewiz-in-use", &updates, &ctx, move || {
                            let users = crate::in_use::find(&items);
                            Event::InUse(items, users)
                        })
                        .err()
                        .map(|error| Event::Asked(Err(format!("Could not look ({error})."))))
                    }
                    Request::AskClose(holder) => Some(Event::Asked(
                        crate::in_use::ask_to_close(&holder)
                            .map(|()| format!("Asked “{}” to close.", holder.name)),
                    )),
                    Request::Capture(path, image) => Some(Event::Captured(
                        wiz_ui::save_screenshot(path, &image).is_ok(),
                    )),
                };
                let Some(event) = event else { continue };
                if updates.send(event).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        })?;
    Ok((requests, events))
}

#[cfg(windows)]
pub(super) fn drives() -> Vec<Entry> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|&bit| mask & (1 << bit) != 0)
        .map(|bit| {
            let letter = char::from(b'A' + bit as u8);
            Entry {
                label: format!("{letter}:"),
                path: PathBuf::from(format!("{letter}:\\")),
                kind: Kind::Folder,
            }
        })
        .collect()
}

#[cfg(windows)]
pub(super) fn list(path: &Path, show_hidden: bool) -> Result<Listing, String> {
    let mut listing = Listing {
        rows: Vec::new(),
        folders: 0,
        limited: false,
        skipped: 0,
        archive: None,
    };
    let entries =
        fs::read_dir(path).map_err(|error| format!("Could not open folder ({error})."))?;
    for (index, item) in entries.enumerate() {
        if index >= MAX_SCAN || listing.rows.len() == MAX_ROWS {
            listing.limited = true;
            break;
        }
        let Ok((entry, metadata)) =
            item.and_then(|entry| entry.metadata().map(|metadata| (entry, metadata)))
        else {
            listing.skipped += 1;
            continue;
        };
        let attributes = metadata.file_attributes();
        if attributes & FILE_ATTRIBUTE_SYSTEM != 0
            || (!show_hidden && attributes & FILE_ATTRIBUTE_HIDDEN != 0)
        {
            continue;
        }
        let directory = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        listing.folders += usize::from(directory);
        let label = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let modified = metadata.last_write_time();
        let file_type = if directory {
            "File folder".to_owned()
        } else {
            path.extension()
                .filter(|extension| !extension.is_empty())
                .map_or_else(
                    || "File".to_owned(),
                    |extension| format!("{} file", extension.to_string_lossy().to_uppercase()),
                )
        };
        listing.rows.push(Row {
            tag: None,
            search_name: label.to_lowercase(),
            entry: Entry {
                label,
                path,
                kind: if directory { Kind::Folder } else { Kind::File },
            },
            file_type,
            modified,
            modified_label: local_date(modified),
            bytes: metadata.len(),
        });
    }
    Ok(listing)
}

#[cfg(windows)]
pub(super) fn local_date(ticks: u64) -> String {
    if ticks == 0 {
        return "—".into();
    }
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let success = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTimeEx(null(), &utc, &mut local) != 0
    };
    if success {
        format!(
            "{:04}-{:02}-{:02}  {:02}:{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
        )
    } else {
        "—".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_names_sort_naturally_with_folders_first_and_name_ties_ascending() {
        let base = std::env::temp_dir().join(format!("filewiz-sort-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        fs::create_dir(base.join("folder10")).unwrap();
        fs::create_dir(base.join("folder2")).unwrap();
        for name in ["photo10.jpg", "Photo2.jpg", "photo02.jpg", "photo1.jpg"] {
            fs::write(base.join(name), b"").unwrap();
        }
        let mut listing = list(&base, false).unwrap();
        fs::remove_dir_all(base).unwrap();
        let mut names = |column, ascending| {
            listing.sort(Sort { column, ascending });
            listing
                .rows
                .iter()
                .map(|row| row.entry.label.clone())
                .collect::<Vec<_>>()
        };
        let ascending = [
            "folder2",
            "folder10",
            "photo1.jpg",
            "Photo2.jpg",
            "photo02.jpg",
            "photo10.jpg",
        ];
        assert_eq!(names(Column::Name, true), ascending);
        assert_eq!(
            names(Column::Name, false),
            [
                "folder10",
                "folder2",
                "photo10.jpg",
                "photo02.jpg",
                "Photo2.jpg",
                "photo1.jpg"
            ]
        );
        assert_eq!(names(Column::Kind, false), ascending);
    }

    #[test]
    fn name_sort_compares_each_number_even_beyond_integer_limits() {
        assert!(compare_names("part2-9", "part2-10").is_lt());
        assert!(compare_names("part0", "part00").is_lt());
        assert!(
            compare_names(
                "9999999999999999999999999999999999999999",
                "10000000000000000000000000000000000000000"
            )
            .is_lt()
        );
    }

    #[test]
    fn a_folder_opens_while_a_copy_waits() {
        let base = std::env::temp_dir().join(format!("filewiz-worker-{}", std::process::id()));
        let to = base.join("to");
        fs::create_dir_all(&to).unwrap();
        fs::write(base.join("file"), "content").unwrap();
        let ctx = egui::Context::default();
        let (requests, events) = worker(0, &ctx, Some(base.clone())).unwrap();
        let progress = crate::Progress::default();
        progress.pause();
        requests
            .send(Request::Operate {
                operation: Operation::Transfer {
                    paths: vec![base.join("file")],
                    destination: to,
                    cut: false,
                },
                progress: progress.clone(),
                refresh: false,
            })
            .unwrap();
        requests
            .send(Request::List {
                tab: 0,
                revision: 0,
                path: base.clone(),
                show_hidden: false,
            })
            .unwrap();
        let wait = std::time::Duration::from_secs(5);
        let next = || events.recv_timeout(wait).unwrap();
        assert!(matches!(next(), Event::Places { .. }));
        assert!(matches!(next(), Event::Listed { .. }));
        progress.stop();
        assert!(matches!(next(), Event::Operated { .. }));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn real_listing_filters_filenames_and_sorts_in_both_directions() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut listing = list(&source, false).unwrap();
        let matches = listing.filtered(" MAIN.RS ");
        let main = matches
            .iter()
            .find(|row| row.entry.label == "main.rs")
            .unwrap();
        assert!(matches.len() < listing.rows.len());
        assert_eq!(main.entry.path, source.join("main.rs"));
        assert_eq!(main.bytes, fs::metadata(&main.entry.path).unwrap().len());
        assert!(list(&main.entry.path, false).is_err());
        for ascending in [true, false] {
            let sort = Sort {
                column: Column::Size,
                ascending,
            };
            listing.sort(sort);
            assert!(
                listing
                    .rows
                    .windows(2)
                    .all(|pair| sort.compare(&pair[0], &pair[1]).is_le())
            );
        }
    }

    #[test]
    fn a_tab_keeps_its_own_back_and_forward_history() {
        let mut tab = Tab::new(0, PathBuf::from(r"C:\"), false, Sort::default());
        tab.navigate(PathBuf::from(r"C:\source"));
        tab.go_back();
        assert_eq!(tab.path, PathBuf::from(r"C:\"));
        tab.go_forward();
        assert_eq!(tab.path, PathBuf::from(r"C:\source"));
        tab.go_back();
        tab.navigate(PathBuf::from(r"C:\other"));
        assert!(tab.forward.is_empty());
    }
}
