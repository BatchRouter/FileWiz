//! Plan the entire batch before touching the first item. The preview, rename and
//! undo each have their own checks because another app can change this folder.
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::file_ops::{validate_name, validate_path};

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct Pattern {
    pub find: String,
    pub replace: String,
    pub prefix: String,
    pub suffix: String,
    pub number: bool,
    pub first: u32,
    pub digits: usize,
}

impl Pattern {
    /// Preserve the last extension. A dot in a folder's name belongs to the name.
    fn apply(&self, path: &Path, folder: bool, index: usize) -> Result<String, String> {
        let stem = if folder {
            path.file_name()
        } else {
            path.file_stem()
        };
        let Some(stem) = stem.and_then(|s| s.to_str()) else {
            return Err("A selected name cannot be edited as text.".into());
        };
        let mut name = self.prefix.clone();
        if self.find.is_empty() {
            name.push_str(stem);
        } else {
            name.push_str(&stem.replace(&self.find, &self.replace));
        }
        name.push_str(&self.suffix);
        if self.number {
            let value = u64::from(self.first) + index as u64;
            name.push_str(&format!("{value:0width$}", width = self.digits));
        }
        if !folder && let Some(ext) = path.extension() {
            name.push('.');
            name.push_str(
                ext.to_str()
                    .ok_or("An extension cannot be edited as text.")?,
            );
        }
        validate_name(&name)?;
        Ok(name)
    }
}

/// A file ID distinguishes a replacement from the original, even if its length
/// and last-write time have been preserved. Refuse volumes without usable IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    volume: u64,
    id: u64,
    bytes: u64,
    modified: u64,
    folder: bool,
}

#[cfg(windows)]
fn stamp(path: &Path) -> std::io::Result<Stamp> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };
    let handle = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The open handle outlives the read and info is written synchronously.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let join = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
    let time = info.ftLastWriteTime;
    Ok(Stamp {
        volume: info.dwVolumeSerialNumber.into(),
        id: join(info.nFileIndexHigh, info.nFileIndexLow),
        bytes: join(info.nFileSizeHigh, info.nFileSizeLow),
        modified: join(time.dwHighDateTime, time.dwLowDateTime),
        folder: info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
    })
}

#[cfg(target_os = "linux")]
fn stamp(path: &Path) -> std::io::Result<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    Ok(Stamp {
        volume: metadata.dev(),
        id: metadata.ino(),
        bytes: metadata.len(),
        modified: metadata
            .mtime()
            .wrapping_mul(1_000_000_000)
            .wrapping_add(metadata.mtime_nsec()) as u64,
        folder: metadata.is_dir(),
    })
}

fn inspect(path: &Path) -> Result<Stamp, String> {
    validate_path(path)?;
    stamp(path).map_err(|error| format!("Couldn’t check “{}” ({error}).", name(path)))
}

pub(super) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn ensure_free(target: &Path) -> Result<(), String> {
    validate_path(target)?;
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(format!("“{}” is already in use.", name(target))),
        Err(error) => Err(format!("Couldn’t check “{}” ({error}).", name(target))),
    }
}

#[derive(Clone, Debug)]
pub(super) struct Change {
    pub from: PathBuf,
    pub to: PathBuf,
    stamp: Stamp,
}

impl Change {
    fn check(&self) -> Result<(), String> {
        if inspect(&self.from)? != self.stamp {
            return Err(format!(
                "“{}” has changed. Check it before retrying.",
                name(&self.from)
            ));
        }
        ensure_free(&self.to)
    }

    fn reverse(&self) -> Self {
        Self {
            from: self.to.clone(),
            to: self.from.clone(),
            stamp: self.stamp.clone(),
        }
    }

    fn apply(&self) -> Result<(), String> {
        self.check()?;
        rename(&self.from, &self.to)
            .map_err(|error| format!("Couldn’t rename “{}” ({error}).", name(&self.from)))
    }
}

#[cfg(windows)]
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    crate::file_ops::rename_noreplace(from, to)
}

#[cfg(target_os = "linux")]
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    // The ordinary Linux fallback can overwrite a concurrent change on a
    // volume without RENAME_NOREPLACE. Stop safely on those volumes.
    let old = CString::new(from.as_os_str().as_bytes())?;
    let new = CString::new(to.as_os_str().as_bytes())?;
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            old.as_ptr(),
            libc::AT_FDCWD,
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(super) fn plan(paths: &[PathBuf], pattern: &Pattern) -> Result<Vec<Change>, String> {
    let mut claimed = HashSet::new();
    let mut changes = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let stamp = inspect(path)?;
        let new = pattern.apply(path, stamp.folder, index)?;
        if path.file_name().is_some_and(|old| old == new.as_str()) {
            continue;
        }
        let to = path.with_file_name(&new);
        let key = if cfg!(windows) {
            new.to_lowercase()
        } else {
            new.clone()
        };
        if !claimed.insert(key) {
            return Err(format!("Two items would be named “{new}”."));
        }
        ensure_free(&to)?;
        changes.push(Change {
            from: path.clone(),
            to,
            stamp,
        });
    }
    if changes.is_empty() {
        return Err("Enter a change or enable numbering to preview names.".into());
    }
    Ok(changes)
}

#[derive(Clone)]
pub(super) enum Undo {
    Names(Vec<Change>),
    EmptyFolder(PathBuf, Stamp),
}

pub(super) struct Report {
    pub result: Result<String, String>,
    pub undo: Option<Undo>,
    pub paths: Vec<(PathBuf, PathBuf)>,
}

impl Report {
    fn names(changed: Vec<Change>, result: Result<String, String>) -> Self {
        let paths = changed
            .iter()
            .map(|c| (c.from.clone(), c.to.clone()))
            .collect();
        let undo = (!changed.is_empty() && changed.iter().all(|c| c.stamp.id != 0))
            .then(|| Undo::Names(changed.iter().rev().map(Change::reverse).collect()));
        Self {
            result,
            undo,
            paths,
        }
    }

    fn message(result: Result<String, String>) -> Self {
        Self {
            result,
            undo: None,
            paths: vec![],
        }
    }
}

pub(super) fn apply(changes: &[Change]) -> Report {
    // Preflight again after the preview, then recheck each item immediately
    // before renaming. Preserve a record of items that failed to roll back.
    if let Err(message) = changes.iter().try_for_each(Change::check) {
        return Report::message(Err(message));
    }
    let mut done = Vec::new();
    for change in changes {
        if let Err(mut message) = change.apply() {
            done.reverse();
            done.retain(|c: &Change| c.reverse().apply().is_err());
            if !done.is_empty() {
                message.push_str(&format!(
                    " {} items changed. Ctrl+Z retries restoring them.",
                    done.len()
                ));
            }
            return Report::names(done, Err(message));
        }
        done.push(change.clone());
    }
    let summary = if done.len() == 1 {
        "Item renamed.".into()
    } else {
        format!("Renamed {} items.", done.len())
    };
    Report::names(done, Ok(summary))
}

pub(super) fn single(path: PathBuf, new: String) -> Report {
    if path.file_name().is_some_and(|old| old == new.as_str()) {
        return Report::message(Ok("Name unchanged.".into()));
    }
    let change = (|| {
        validate_name(&new)?;
        let stamp = inspect(&path)?;
        let to = path.with_file_name(new);
        Ok::<_, String>(Change {
            from: path,
            to,
            stamp,
        })
    })();
    match change {
        Ok(change) => apply(&[change]),
        Err(message) => Report::message(Err(message)),
    }
}

pub(super) fn folder(parent: PathBuf, new: String) -> Report {
    let mut undo = None;
    let result = (|| {
        validate_name(&new)?;
        let path = parent.join(new);
        validate_path(&path)?;
        fs::create_dir(&path).map_err(|e| format!("Couldn’t create “{}” ({e}).", name(&path)))?;
        if let Ok(stamp) = inspect(&path)
            && stamp.id != 0
            && stamp.folder
        {
            undo = Some(Undo::EmptyFolder(path, stamp));
        }
        Ok("Folder created.".into())
    })();
    Report {
        result,
        undo,
        paths: vec![],
    }
}

impl Undo {
    pub fn describe(&self) -> String {
        match self {
            Self::Names(changes) if changes.len() == 1 => {
                format!(
                    "Restore “{}” to “{}”?",
                    name(&changes[0].from),
                    name(&changes[0].to)
                )
            }
            Self::Names(changes) => format!(
                "Restore {} original names in “{}”?",
                changes.len(),
                changes[0]
                    .from
                    .parent()
                    .unwrap_or(&changes[0].from)
                    .display()
            ),
            Self::EmptyFolder(path, _) => format!("Remove the empty folder “{}”?", path.display()),
        }
    }

    pub fn run(&self) -> Report {
        match self {
            Self::Names(changes) => apply(changes),
            Self::EmptyFolder(path, original) => {
                let result = (|| {
                    if &inspect(path)? != original || !original.folder {
                        return Err("The new folder has changed. Undo stopped.".into());
                    }
                    fs::remove_dir(path)
                        .map_err(|e| format!("Only an empty folder can be removed ({e})."))?;
                    Ok("Folder creation undone.".into())
                })();
                Report::message(result)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "filewiz-renames-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn preview_numbers_in_selection_order_and_keeps_extensions() {
        let pattern = Pattern {
            find: "draft".into(),
            replace: "final".into(),
            number: true,
            prefix: "A-".into(),
            suffix: "-".into(),
            first: 7,
            digits: 3,
        };
        let path = Path::new("draft.photo.jpg");
        assert_eq!(
            pattern.apply(path, false, 1).unwrap(),
            "A-final.photo-008.jpg"
        );
        assert_eq!(
            pattern.apply(path, true, 8).unwrap(),
            "A-final.photo.jpg-015"
        );
        assert_eq!(
            pattern.apply(Path::new(".draft"), false, 0).unwrap(),
            "A-.final-007"
        );
    }

    #[test]
    fn names_stay_inside_the_current_folder() {
        for prefix in ["../", "subfolder/", "/"] {
            let pattern = Pattern {
                prefix: prefix.into(),
                ..Default::default()
            };
            assert!(pattern.apply(Path::new("item"), false, 0).is_err());
        }
    }

    #[test]
    fn preflight_conflict_preserves_both_originals_and_new_arrival() {
        let dir = Fixture::new();
        let paths = ["first.txt", "second.txt"].map(|p| dir.0.join(p));
        for path in &paths {
            fs::write(path, "original").unwrap();
        }
        let pattern = Pattern {
            prefix: "new-".into(),
            ..Default::default()
        };
        let changes = plan(&paths, &pattern).unwrap();
        fs::write(&changes[1].to, "arrived").unwrap();
        assert!(apply(&changes).result.is_err());
        assert_eq!(fs::read_to_string(&changes[1].to).unwrap(), "arrived");
        assert!(!changes[0].to.exists());
        assert!(paths.iter().all(|p| p.exists()));
    }

    #[test]
    fn duplicate_targets_are_refused_and_a_batch_undo_restores_both_names() {
        let dir = Fixture::new();
        let paths = ["report1.txt", "report.txt"].map(|p| dir.0.join(p));
        for path in &paths {
            fs::write(path, "data").unwrap();
        }
        let mut pattern = Pattern {
            find: "1".into(),
            prefix: "new-".into(),
            ..Default::default()
        };
        assert!(plan(&paths, &pattern).is_err());
        pattern.number = true;
        let changes = plan(&paths, &pattern).unwrap();
        let report = apply(&changes);
        assert!(report.result.is_ok(), "{:?}", report.result);
        assert!(report.undo.unwrap().run().result.is_ok());
        for path in &paths {
            assert_eq!(fs::read_to_string(path).unwrap(), "data");
        }
    }

    #[test]
    fn undo_refuses_a_changed_item_or_occupied_destination() {
        let dir = Fixture::new();
        let first = dir.0.join("original.txt");
        fs::write(&first, "initial").unwrap();
        let undo = single(first.clone(), "changed.txt".into()).undo.unwrap();
        fs::write(&first, "new arrival").unwrap();
        assert!(undo.run().result.is_err());
        assert_eq!(fs::read_to_string(&first).unwrap(), "new arrival");
        fs::remove_file(&first).unwrap();
        let second = dir.0.join("changed.txt");
        fs::write(&second, "different contents").unwrap();
        assert!(undo.run().result.is_err());
        assert_eq!(fs::read_to_string(second).unwrap(), "different contents");
    }

    #[test]
    fn folder_undo_keeps_any_contents() {
        let dir = Fixture::new();
        let undo = folder(dir.0.clone(), "New".into()).undo.unwrap();
        let child = dir.0.join("New").join("created.txt");
        fs::write(&child, "preserve").unwrap();
        assert!(undo.run().result.is_err());
        assert_eq!(fs::read_to_string(child).unwrap(), "preserve");
        let empty = folder(dir.0.clone(), "Empty".into()).undo.unwrap();
        assert!(empty.run().result.is_ok());
        assert!(!dir.0.join("Empty").exists());
    }
}
