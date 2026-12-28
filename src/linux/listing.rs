//! Folder listing and drives on Linux.
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{Listing, MAX_ROWS, MAX_SCAN, Row};
use crate::catalog::{Entry, Kind};
use crate::file_ops::trash;

/// The root file system and what is mounted where removable and extra drives go.
pub(in crate::files) fn drives() -> Vec<Entry> {
    let mounts = fs::read("/proc/self/mounts").unwrap_or_default();
    let mut drives = vec![Entry {
        label: "File system".into(),
        path: PathBuf::from("/"),
        kind: Kind::Folder,
    }];
    for path in mounted_drives(&mounts) {
        if !drives.iter().any(|drive| drive.path == path) {
            drives.push(Entry {
                label: path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned(),
                path,
                kind: Kind::Folder,
            });
        }
    }
    drives
}

fn mounted_drives(mounts: &[u8]) -> Vec<PathBuf> {
    mounts
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.split(|&byte| byte == b' ').nth(1))
        .map(|field| PathBuf::from(OsString::from_vec(crate::native::unescape(field))))
        .filter(|path| {
            ["/media", "/mnt", "/run/media"]
                .iter()
                .any(|root| path.starts_with(root))
        })
        .collect()
}

/// A folder as short as it can be said: the home folder is "~".
fn place(folder: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => folder.display().to_string(),
    }
}

/// The Trash lists what its folders hold: the old name, the folder it was in
/// and when it was deleted.
fn trashed() -> Listing {
    let (items, all) = trash::items(MAX_ROWS);
    let mut listing = Listing {
        rows: Vec::new(),
        folders: 0,
        limited: !all,
        skipped: 0,
        archive: None,
    };
    let home = crate::native::home();
    for item in items {
        let Ok(metadata) = fs::symlink_metadata(&item.path) else {
            listing.skipped += 1;
            continue;
        };
        let directory = metadata.is_dir();
        listing.folders += usize::from(directory);
        let label = crate::native::shown(&item.name);
        let deleted = item.deleted.unwrap_or_default();
        listing.rows.push(Row {
            tag: None,
            search_name: label.to_lowercase(),
            entry: Entry {
                label,
                path: item.path,
                kind: if directory { Kind::Folder } else { Kind::File },
            },
            // This column says where the item was.
            file_type: item
                .was
                .as_deref()
                .and_then(Path::parent)
                .map_or_else(|| "Unknown".to_owned(), |was| place(was, home.as_deref())),
            // The digits of a date sort like the date.
            modified: deleted
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or(0),
            modified_label: deleted
                .get(..16)
                .map_or_else(|| "—".to_owned(), |date| date.replace('T', "  ")),
            bytes: metadata.len(),
        });
    }
    listing
}

pub(in crate::files) fn list(path: &Path, show_hidden: bool) -> Result<Listing, String> {
    if trash::root().is_some_and(|root| root == path) {
        return Ok(trashed());
    }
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
        let Ok((entry, own)) =
            item.and_then(|entry| entry.metadata().map(|metadata| (entry, metadata)))
        else {
            listing.skipped += 1;
            continue;
        };
        let name = entry.file_name();
        if !show_hidden && name.as_bytes().starts_with(b".") {
            continue;
        }
        let path = entry.path();
        // A link is shown as what it points to, and named as a link.
        let link = own.is_symlink();
        let target = if link { fs::metadata(&path).ok() } else { None };
        let metadata = target.as_ref().unwrap_or(&own);
        let directory = metadata.is_dir();
        listing.folders += usize::from(directory);
        let file_type = if link && target.is_none() {
            "Broken link".to_owned()
        } else if link && directory {
            "Folder link".to_owned()
        } else if link {
            "File link".to_owned()
        } else if directory {
            "Folder".to_owned()
        } else if !metadata.is_file() {
            "Special file".to_owned()
        } else {
            path.extension()
                .filter(|extension| !extension.is_empty())
                .map_or_else(
                    || "File".to_owned(),
                    |extension| format!("{} file", extension.to_string_lossy().to_uppercase()),
                )
        };
        let label = crate::native::shown(&name);
        let seconds = metadata.mtime();
        listing.rows.push(Row {
            tag: None,
            search_name: label.to_lowercase(),
            entry: Entry {
                label,
                path,
                kind: if directory { Kind::Folder } else { Kind::File },
            },
            file_type,
            // Nanoseconds since 1970 only need to sort.
            modified: u64::try_from(seconds)
                .unwrap_or(0)
                .saturating_mul(1_000_000_000)
                .saturating_add(metadata.mtime_nsec() as u64),
            modified_label: crate::native::date_label(seconds),
            bytes: metadata.len(),
        });
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_folder_is_said_short() {
        let home = Some(Path::new("/home/demo"));
        assert_eq!(place(Path::new("/home/demo"), home), "~");
        assert_eq!(place(Path::new("/home/demo/a/b"), home), "~/a/b");
        assert_eq!(
            place(Path::new("/home/demolition"), home),
            "/home/demolition"
        );
    }

    #[test]
    fn drives_come_from_the_usual_mount_folders() {
        let mounts = b"/dev/a / ext4 rw 0 0\n/dev/b /media/demo/USB\\040STICK vfat rw 0 0\ntmpfs /run tmpfs rw 0 0\n/dev/c /mnt/backup ext4 rw 0 0\n";
        assert_eq!(
            mounted_drives(mounts),
            [
                PathBuf::from("/media/demo/USB STICK"),
                PathBuf::from("/mnt/backup")
            ]
        );
    }

    #[test]
    fn dot_files_are_hidden_and_links_and_odd_names_stay_exact() {
        let folder = std::env::temp_dir().join(format!("filewiz-list-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let odd = std::ffi::OsStr::from_bytes(b"odd-\xff.txt");
        fs::write(folder.join(".hidden"), "").unwrap();
        fs::write(folder.join(odd), "abc").unwrap();
        fs::create_dir(folder.join("sub")).unwrap();
        std::os::unix::fs::symlink("sub", folder.join("to-sub")).unwrap();
        std::os::unix::fs::symlink("gone", folder.join("broken")).unwrap();

        let listing = list(&folder, false).unwrap();
        assert_eq!((listing.rows.len(), listing.folders), (4, 2));
        let row = |path: &Path| listing.rows.iter().find(|r| r.entry.path == path).unwrap();
        assert_eq!(row(&folder.join(odd)).bytes, 3);
        assert_eq!(row(&folder.join("to-sub")).file_type, "Folder link");
        assert_eq!(row(&folder.join("broken")).file_type, "Broken link");
        assert_eq!(list(&folder, true).unwrap().rows.len(), 5);
        fs::remove_dir_all(folder).unwrap();
    }
}
