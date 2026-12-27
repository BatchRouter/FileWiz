//! Opening a file for preview without following a link or blocking on a pipe.
use std::fs::{File, Metadata, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub(crate) fn local_file(
    path: &Path,
    cancelled: &impl Fn() -> bool,
) -> Result<(PathBuf, Metadata, Vec<File>), &'static str> {
    const UNAVAILABLE: &str = "This file is no longer available for preview.";
    if cancelled() || !path.is_absolute() {
        return Err(UNAVAILABLE);
    }
    let metadata = path.symlink_metadata().map_err(|_| UNAVAILABLE)?;
    if metadata.is_symlink() {
        Err("Links are not previewed.")
    } else if !metadata.is_file() {
        Err("Preview is available for regular files.")
    } else {
        Ok((path.to_owned(), metadata, Vec::new()))
    }
}

pub(crate) fn open_data(path: &Path) -> Result<File, &'static str> {
    const UNREADABLE: &str = "FileWiz could not read this file.";
    // Without blocking, a pipe swapped in under this name cannot stall a thread.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| UNREADABLE)?;
    if file.metadata().map_err(|_| UNREADABLE)?.is_file() {
        Ok(file)
    } else {
        Err("This file is no longer available for preview.")
    }
}
