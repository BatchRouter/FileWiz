use std::fs::{self, FileType, OpenOptions};
use std::io::{self, Write};
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::file_ops::{Operation, perform};

const CREATED_FOLDER: &str = "ordner-東京-🌿";
const RENAMED_FOLDER: &str = "dossier-雪-🧭";
const CREATED_FILE: &str = "notiz-資料-β.txt";
const RENAMED_FILE: &str = "résumé-記録-🧪.txt";
const CONTENTS: &[u8] = "FileWiz\r\nPreserve café, 東京, and 🧭.\0".as_bytes();

pub fn run() -> Result<(), String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("FileWiz-ops-probe-{}-{nonce}", std::process::id()));
    fs::create_dir(&root).map_err(|error| format!("Creating {}: {error}", root.display()))?;

    let operations = exercise(&root);
    let cleanup = cleanup(&root);
    match (operations, cleanup) {
        (Err(operation_error), Err(cleanup_error)) => {
            Err(format!("{operation_error}\n{cleanup_error}"))
        }
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn exercise(root: &Path) -> Result<(), String> {
    let created_folder = root.join(CREATED_FOLDER);
    let renamed_folder = root.join(RENAMED_FOLDER);

    perform(
        0,
        Operation::NewFolder {
            parent: root.to_owned(),
            name: CREATED_FOLDER.to_owned(),
        },
    )
    .map_err(|error| format!("Creating the Unicode test folder: {error}"))?;
    if !local_entry(&created_folder)?.is_some_and(|kind| kind.is_dir()) {
        return Err("FileWiz did not create the expected Unicode folder.".into());
    }

    let original_file = created_folder.join(CREATED_FILE);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&original_file)
        .and_then(|mut file| file.write_all(CONTENTS))
        .map_err(|error| format!("Writing {}: {error}", original_file.display()))?;

    perform(
        0,
        Operation::Rename {
            path: created_folder.clone(),
            name: RENAMED_FOLDER.to_owned(),
        },
    )
    .map_err(|error| format!("Renaming the Unicode test folder: {error}"))?;
    expect_missing(&created_folder)?;
    if !local_entry(&renamed_folder)?.is_some_and(|kind| kind.is_dir()) {
        return Err("FileWiz did not rename the folder to the expected Unicode name.".into());
    }

    let carried_file = renamed_folder.join(CREATED_FILE);
    expect_contents(&carried_file)?;
    perform(
        0,
        Operation::Rename {
            path: carried_file.clone(),
            name: RENAMED_FILE.to_owned(),
        },
    )
    .map_err(|error| format!("Renaming the Unicode test file: {error}"))?;
    expect_missing(&carried_file)?;
    let original = renamed_folder.join(RENAMED_FILE);
    expect_contents(&original)?;

    // Reuse the now-vacant first folder name. Both names are included in cleanup.
    fs::create_dir(&created_folder).map_err(|error| error.to_string())?;
    perform(
        0,
        Operation::Transfer {
            paths: vec![original.clone()],
            destination: created_folder.clone(),
            cut: false,
        },
    )?;
    let copied = created_folder.join(RENAMED_FILE);
    expect_contents(&original)?;
    expect_contents(&copied)?;
    perform(
        0,
        Operation::Rename {
            path: copied.clone(),
            name: CREATED_FILE.into(),
        },
    )?;
    expect_missing(&copied)?;
    let to_move = created_folder.join(CREATED_FILE);
    perform(
        0,
        Operation::Transfer {
            paths: vec![to_move.clone()],
            destination: renamed_folder.clone(),
            cut: true,
        },
    )?;
    expect_missing(&to_move)?;
    expect_contents(&renamed_folder.join(CREATED_FILE))?;
    expect_contents(&original)?;
    crate::log(
        "PASS FileWiz created, renamed, copied and moved Unicode test items with byte-for-byte checks.",
    );
    Ok(())
}

fn expect_contents(path: &Path) -> Result<(), String> {
    if !local_entry(path)?.is_some_and(|kind| kind.is_file()) {
        return Err(format!(
            "Expected a regular test file at {}.",
            path.display()
        ));
    }
    let contents =
        fs::read(path).map_err(|error| format!("Reading {}: {error}", path.display()))?;
    if contents != CONTENTS {
        return Err(format!(
            "The contents of {} changed during the operation.",
            path.display()
        ));
    }
    Ok(())
}

fn expect_missing(path: &Path) -> Result<(), String> {
    if local_entry(path)?.is_some() {
        return Err(format!(
            "The original item remains at {} after rename.",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

fn local_entry(path: &Path) -> Result<Option<FileType>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if is_link(&metadata) => {
            Err(format!("Unexpected reparse point at {}.", path.display()))
        }
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Inspecting {}: {error}", path.display())),
    }
}

fn cleanup(root: &Path) -> Result<(), String> {
    if !local_entry(root)?.is_some_and(|kind| kind.is_dir()) {
        return Err(format!(
            "The probe directory changed at {}.",
            root.display()
        ));
    }
    let mut failures = Vec::new();
    for folder in [CREATED_FOLDER, RENAMED_FOLDER].map(|name| root.join(name)) {
        match local_entry(&folder) {
            Ok(Some(kind)) if kind.is_dir() => {
                for file in [CREATED_FILE, RENAMED_FILE].map(|name| folder.join(name)) {
                    if let Err(error) = remove_fixture_file(&file) {
                        failures.push(error);
                    }
                }
                if let Err(error) = fs::remove_dir(&folder) {
                    failures.push(format!("Removing {}: {error}", folder.display()));
                }
            }
            Ok(None) => {}
            Ok(Some(_)) => failures.push(format!("Unexpected item at {}.", folder.display())),
            Err(error) => failures.push(error),
        }
    }
    if let Err(error) = fs::remove_dir(root) {
        failures.push(format!("Removing {}: {error}", root.display()));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn remove_fixture_file(path: &Path) -> Result<(), String> {
    match local_entry(path)? {
        Some(kind) if kind.is_file() => {
            fs::remove_file(path).map_err(|error| format!("Removing {}: {error}", path.display()))
        }
        Some(_) => Err(format!("Unexpected item at {}.", path.display())),
        None => Ok(()),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn the_unicode_operations_probe_passes() {
        super::run().unwrap();
    }
}
