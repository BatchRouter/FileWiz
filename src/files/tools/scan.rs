//! Cancellable metadata walks. Never descend into symlinks or Windows junctions.
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fs;
use std::path::Path;

use super::{Hit, Report, Work};

const MAX_RESULTS: usize = 2_000;
const MAX_DEPTH: usize = 128;

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}

fn visible(path: &Path, meta: &fs::Metadata, show_hidden: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
        };
        let _ = path;
        let flags = meta.file_attributes();
        flags & FILE_ATTRIBUTE_SYSTEM == 0 && (show_hidden || flags & FILE_ATTRIBUTE_HIDDEN == 0)
    }
    #[cfg(unix)]
    {
        let _ = meta;
        show_hidden
            || !path
                .file_name()
                .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
    }
}

pub(super) fn walk(
    root: &Path,
    query: Option<&str>,
    show_hidden: bool,
    work: &Work,
) -> Result<Report, String> {
    let mut report = Report::default();
    let mut pending = Vec::new();
    let entries = fs::read_dir(root).map_err(|e| format!("Couldn’t read this folder ({e})."))?;
    pending.push(entries);
    // A folder's descendants all contribute to the same top-level row. Retain
    // only the open ancestors, even when a folder holds millions of children.
    let mut branch: Option<Hit> = None;
    let mut largest = BinaryHeap::new();
    while let Some(entries) = pending.last_mut() {
        if work.cancelled() {
            return Err("Stopped.".into());
        }
        let next = entries.next();
        if pending.len() == 1
            && let Some(item) = branch.take()
        {
            largest.push(Reverse(item));
            if largest.len() > MAX_RESULTS {
                largest.pop();
                report.limited = true;
            }
        }
        let Some(entry) = next else {
            pending.pop();
            continue;
        };
        let Ok((path, meta)) = entry.and_then(|e| Ok((e.path(), e.metadata()?))) else {
            report.skipped += 1;
            continue;
        };
        work.advance();
        if query.is_some() && !visible(&path, &meta, show_hidden) {
            continue;
        }
        if linked(&meta) || !(meta.is_dir() || meta.is_file()) {
            report.skipped += 1;
            continue;
        }
        let bytes = if meta.is_file() { meta.len() } else { 0 };
        report.bytes = report.bytes.saturating_add(bytes);
        if let Some(needle) = query {
            if path
                .file_name()
                .is_some_and(|s| s.to_string_lossy().to_lowercase().contains(needle))
            {
                report.hits.push(Hit {
                    path: path.clone(),
                    folder: meta.is_dir(),
                    bytes,
                });
                if report.hits.len() == MAX_RESULTS {
                    report.limited = true;
                    break;
                }
            }
        } else if pending.len() == 1 {
            branch = Some(Hit {
                path: path.clone(),
                folder: meta.is_dir(),
                bytes,
            });
        } else if let Some(item) = &mut branch {
            item.bytes = item.bytes.saturating_add(bytes);
        }
        if meta.is_dir() {
            if pending.len() >= MAX_DEPTH {
                report.skipped += 1;
            } else if let Ok(children) = fs::read_dir(&path) {
                pending.push(children);
            } else {
                report.skipped += 1;
            }
        }
    }
    if query.is_none() {
        report.hits = largest
            .into_sorted_vec()
            .into_iter()
            .map(|Reverse(item)| item)
            .collect();
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_work_stops_before_reading_any_entry() {
        let work = Work::default();
        work.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(walk(&std::env::temp_dir(), None, false, &work).is_err());
        assert_eq!(work.count.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    fn search_descends_but_sizes_roll_up_to_immediate_children() {
        let root = std::env::temp_dir().join(format!(
            "filewiz-tools-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let nested = root.join("Albums/Photos");
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("IMAGE001.jpg"), [0; 7]).unwrap();
        fs::write(root.join("readme"), [0; 3]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, nested.join("loop")).unwrap();
        let work = Work::default();
        let sizes = walk(&root, None, false, &work).unwrap();
        let found = walk(&root, Some("image"), false, &work).unwrap();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, nested.join("IMAGE001.jpg"));
        assert_eq!(sizes.bytes, 10);
        assert_eq!(sizes.hits.len(), 2);
        assert_eq!(sizes.hits[0].bytes, 7);
        assert!(sizes.hits[0].folder);
    }
}
