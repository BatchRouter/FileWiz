use std::path::PathBuf;

use wiz_base::windows_apps;

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub label: String,
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Folder,
    File,
}

pub(crate) fn places() -> Vec<Entry> {
    windows_apps::places()
        .into_iter()
        .map(|(label, path)| Entry {
            label: label.to_owned(),
            path,
            kind: Kind::Folder,
        })
        .collect()
}

/// Can take long, so call it away from the window's thread.
pub(crate) fn launch(entry: &Entry) -> Result<(), String> {
    windows_apps::open(&entry.path).map_err(|error| windows_apps::open_problem(&error))
}
