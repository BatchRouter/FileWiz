//! File operations on Linux. Nothing is ever overwritten or deleted for good:
//! a taken name gets a new one, deleting means the Trash, and a move to another
//! file system removes each original only after its copy is safely written.
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, DirBuilder, File, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

mod clipboard;
pub(crate) mod trash;

use crate::Progress;
use crate::copying::STOPPED;
use clipboard::Files;
pub(crate) use clipboard::{file_uri, parse_uri};

const MAX_ITEMS: usize = 16_384;
const MAX_NAME_BYTES: usize = 255;
const TRASH_RECORD: &str = ".trashinfo";
const PARTIAL: &str = ".filewiz-partial-";
const TRASH_WAIT: Duration = Duration::from_secs(60);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum Operation {
    NewFolder {
        parent: PathBuf,
        name: String,
    },
    Rename {
        path: PathBuf,
        name: String,
    },
    Clipboard {
        paths: Vec<PathBuf>,
        cut: bool,
    },
    Paste {
        destination: PathBuf,
    },
    Transfer {
        paths: Vec<PathBuf>,
        destination: PathBuf,
        cut: bool,
    },
    Recycle {
        paths: Vec<PathBuf>,
    },
}

pub fn perform(owner: isize, operation: Operation) -> Result<String, String> {
    perform_with(owner, operation, &Progress::default())
}

/// Run on a worker thread. `owner` is the X11 window, or 0 on Wayland, where
/// the file clipboard stays inside FileWiz. The UI confirms trashing first.
pub fn perform_with(
    owner: isize,
    operation: Operation,
    progress: &Progress,
) -> Result<String, String> {
    let x11 = owner != 0;
    match operation {
        Operation::NewFolder { parent, name } => new_folder(&parent, &name),
        Operation::Rename { path, name } => rename(&path, &name),
        Operation::Clipboard { paths, cut } => {
            let paths = unique_items(paths)?;
            for path in &paths {
                require_item(path)?;
            }
            let count = paths.len();
            clipboard::write(x11, Files { paths, cut })?;
            let mut status = item_status(
                count,
                if cut { "Cut" } else { "Copied" },
                "to the clipboard",
            );
            if !x11 {
                status.push_str(" On Wayland only this window can paste them.");
            }
            Ok(status)
        }
        Operation::Paste { destination } => {
            let files = clipboard::read(x11)?;
            let status = transfer(&destination, files.paths.clone(), files.cut, progress)?;
            if files.cut {
                clipboard::clear(x11, &files);
            }
            Ok(status)
        }
        Operation::Transfer {
            paths,
            destination,
            cut,
        } => transfer(&destination, paths, cut, progress),
        Operation::Recycle { paths } => recycle(paths),
    }
}

fn new_folder(parent: &Path, name: &str) -> Result<String, String> {
    validate_name(name)?;
    require_directory(parent)?;
    fs::create_dir(parent.join(name)).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => format!("“{name}” already exists here."),
        _ => io_text("Couldn’t create the folder", &error),
    })?;
    Ok("Folder created.".to_owned())
}

fn rename(path: &Path, name: &str) -> Result<String, String> {
    validate_name(name)?;
    let metadata = require_item(path)?;
    let old = path.file_name().unwrap_or_default();
    // The prompt shows a name that is not UTF-8 with question marks. Keeping
    // that text must not write the marks into the name.
    if old == name || crate::native::shown(old) == name {
        return Ok("Name unchanged.".to_owned());
    }
    let new = path.with_file_name(name);
    let result = rename_noreplace(path, &new).or_else(|error| {
        // A case-only change on a case-blind file system finds the item itself.
        let same_item = fs::symlink_metadata(&new).is_ok_and(|other| {
            (other.dev(), other.ino()) == (metadata.dev(), metadata.ino())
                && (metadata.is_dir() || metadata.nlink() == 1)
        });
        if error.kind() == io::ErrorKind::AlreadyExists
            && same_item
            && old.to_string_lossy().to_lowercase() == name.to_lowercase()
        {
            fs::rename(path, &new)
        } else {
            Err(error)
        }
    });
    result.map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => format!("“{name}” already exists here."),
        _ => io_text("Couldn’t rename the item", &error),
    })?;
    Ok("Item renamed.".to_owned())
}

/// Renames only if nothing has the new name.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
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
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // Some network and FUSE file systems do not know the flag.
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => rename_checked(from, to),
        _ => Err(error),
    }
}

fn rename_checked(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    // A hard link cannot replace anything, so it closes the gap for files.
    if !fs::symlink_metadata(from)?.is_dir() {
        match fs::hard_link(from, to) {
            Ok(()) => return fs::remove_file(from),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Err(error),
            Err(_) => {}
        }
    }
    fs::rename(from, to)
}

fn transfer(
    destination: &Path,
    paths: Vec<PathBuf>,
    cut: bool,
    progress: &Progress,
) -> Result<String, String> {
    progress.begin(&paths, destination, cut);
    let result = transfer_items(destination, paths, cut, progress);
    progress.finish();
    result
}

fn transfer_items(
    destination: &Path,
    paths: Vec<PathBuf>,
    cut: bool,
    progress: &Progress,
) -> Result<String, String> {
    require_directory(destination)?;
    let paths = unique_items(paths)?;
    let actual = fs::canonicalize(destination)
        .map_err(|error| io_text("Couldn’t open the destination", &error))?;
    let device = fs::metadata(&actual)
        .map_err(|error| io_text("Couldn’t open the destination", &error))?
        .dev();
    // Refuse what cannot work before anything is changed.
    let mut items = Vec::with_capacity(paths.len());
    for path in &paths {
        let metadata = require_item(path)?;
        if metadata.is_dir() && inside(&actual, &metadata) {
            return Err("A folder cannot be pasted into itself or one of its subfolders.".into());
        }
        let same_folder = path
            .parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .is_some_and(|parent| parent == actual);
        if cut && same_folder {
            continue;
        }
        let mut found = Vec::new();
        if !cut || metadata.dev() != device {
            scan(path, &mut found, progress)?;
        }
        items.push((path, metadata, same_folder, found));
    }
    if items.is_empty() {
        return Ok("The items are already in this folder.".to_owned());
    }

    let files = || {
        let found = items.iter().flat_map(|(.., found)| found);
        found.filter(|original| original.kind == Kind::File)
    };
    if files().next().is_some() {
        let bytes = files().map(|file| file.stamp.2).sum();
        progress.expect(files().count() as u64, bytes);
    }

    let verb = if cut { "Moved" } else { "Copied" };
    let mut renamed = 0;
    for (done, (path, metadata, same_folder, found)) in items.iter().enumerate() {
        let name = path.file_name().unwrap_or_default();
        let target = Target {
            folder: destination,
            name,
            is_dir: metadata.is_dir(),
            same_folder: *same_folder,
        };
        let result = if progress.stopping() {
            Err(STOPPED.to_owned())
        } else if cut {
            move_item(path, &target, found, progress)
        } else {
            copy_item(path, &target, found, false, progress)
        };
        match result {
            Ok(placed) => renamed += usize::from(placed != name),
            Err(error) if done == 0 => return Err(error),
            Err(error) => {
                return Err(format!("{verb} {done} of {} items. {error}", items.len()));
            }
        }
    }
    if !cut {
        // Surface late write errors, for example on a USB stick.
        File::open(destination)
            .and_then(|folder| {
                if unsafe { libc::syncfs(folder.as_raw_fd()) } == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            })
            .map_err(|error| io_text("The copy may not be fully written", &error))?;
    }
    let mut status = item_status(items.len(), verb, "here");
    if renamed == 1 {
        status.push_str(" 1 got a new name so nothing was replaced.");
    } else if renamed > 1 {
        status.push_str(&format!(
            " {renamed} got new names so nothing was replaced."
        ));
    }
    Ok(status)
}

/// Whether `folder` is the directory `source`, or lies below it. Compares the
/// items themselves, so links and bind mounts do not hide it.
fn inside(folder: &Path, source: &Metadata) -> bool {
    folder.ancestors().any(|ancestor| {
        fs::metadata(ancestor)
            .is_ok_and(|other| (other.dev(), other.ino()) == (source.dev(), source.ino()))
    })
}

/// Lists everything below `path`, children before their folder. Refuses what
/// cannot be copied before anything is changed.
fn scan(path: &Path, found: &mut Vec<Original>, progress: &Progress) -> Result<(), String> {
    if progress.stopping() {
        return Err(STOPPED.to_owned());
    }
    let read = |error: io::Error| io_text(&format!("Couldn’t read {}", short(path)), &error);
    let metadata = fs::symlink_metadata(path).map_err(read)?;
    let kind = metadata.file_type();
    let kind = if kind.is_dir() {
        for entry in fs::read_dir(path).map_err(read)? {
            let name = entry.map_err(read)?.file_name();
            scan(&path.join(name), found, progress)?;
        }
        Kind::Folder
    } else if kind.is_symlink() {
        Kind::Link
    } else if kind.is_file() {
        Kind::File
    } else {
        return Err(special_text(path));
    };
    found.push(Original {
        path: path.to_path_buf(),
        stamp: stamp(&metadata),
        kind,
    });
    Ok(())
}

fn special_text(path: &Path) -> String {
    format!(
        "“{}” is a device, pipe or socket. FileWiz does not copy those.",
        path.file_name().unwrap_or_default().to_string_lossy()
    )
}

struct Target<'a> {
    folder: &'a Path,
    name: &'a OsStr,
    is_dir: bool,
    same_folder: bool,
}

impl Target<'_> {
    /// Moves `from` here under the first free name.
    fn place(&self, from: &Path) -> io::Result<OsString> {
        for number in 0..10_000 {
            let name = numbered(
                self.name,
                number,
                self.same_folder,
                self.is_dir,
                MAX_NAME_BYTES,
            );
            match rename_noreplace(from, &self.folder.join(&name)) {
                Ok(()) => return Ok(name),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

/// The names Windows gives: "name - Copy" beside the original, else "name (2)".
/// Cuts off what is longer than `most` bytes.
fn numbered(name: &OsStr, number: u32, same_folder: bool, is_dir: bool, most: usize) -> OsString {
    if number == 0 && name.len() <= most {
        return name.to_owned();
    }
    let suffix = match (same_folder, number) {
        (_, 0) => String::new(),
        (true, 1) => " - Copy".to_owned(),
        (true, _) => format!(" - Copy ({number})"),
        (false, _) => format!(" ({})", number + 1),
    };
    let bytes = name.as_bytes();
    let dot = bytes
        .iter()
        .rposition(|&byte| byte == b'.')
        .filter(|&dot| !is_dir && dot > 0)
        .unwrap_or(bytes.len());
    let (mut stem, extension) = bytes.split_at(dot);
    let extension = if extension.len() + suffix.len() < most {
        extension
    } else {
        &[]
    };
    let room = most - suffix.len() - extension.len();
    if stem.len() > room {
        let mut end = room;
        // Do not cut a UTF-8 character in half.
        while end > 0 && stem[end] & 0xC0 == 0x80 {
            end -= 1;
        }
        stem = &stem[..end];
    }
    OsString::from_vec([stem, suffix.as_bytes(), extension].concat())
}

fn move_item(
    path: &Path,
    target: &Target,
    found: &[Original],
    progress: &Progress,
) -> Result<OsString, String> {
    let error = match target.place(path) {
        Ok(name) => return Ok(name),
        Err(error) => error,
    };
    if error.raw_os_error() != Some(libc::EXDEV) {
        return Err(io_text("Couldn’t move the item", &error));
    }
    // Another file system: copy everything, make it durable, then remove.
    let parent = path.parent().ok_or("Select a file or folder.")?;
    let parent_name = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| "This path is invalid.".to_owned())?;
    if unsafe { libc::access(parent_name.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err("The original folder is read-only, so nothing was moved.".into());
    }
    if holds_mount(path) {
        return Err("This folder contains a mounted drive. Unmount it first.".into());
    }
    // Two folders of one drive can still be different file systems.
    let mut missed = Vec::new();
    let found = if found.is_empty() {
        scan(path, &mut missed, progress)?;
        &missed
    } else {
        found
    };
    let name = copy_item(path, target, found, true, progress)?;
    let kept = remove_originals(found);
    if kept > 0 {
        return Err(format!(
            "The item was copied, but {kept} original items changed or could not be removed and were kept."
        ));
    }
    Ok(name)
}

fn holds_mount(path: &Path) -> bool {
    // Resolve the folder but not the item, which may be a link.
    let Some(actual) = path
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok())
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name))
    else {
        return true;
    };
    fs::read("/proc/self/mountinfo").is_ok_and(|mounts| {
        mounts
            .split(|&byte| byte == b'\n')
            .filter_map(|line| line.split(|&byte| byte == b' ').nth(4))
            .any(|field| {
                let point = OsString::from_vec(crate::native::unescape(field));
                Path::new(&point).starts_with(&actual)
            })
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    File,
    Folder,
    Link,
}

/// What an original looked like before it was copied.
struct Original {
    path: PathBuf,
    stamp: (u64, u64, u64, i64, i64),
    kind: Kind,
}

fn stamp(metadata: &Metadata) -> (u64, u64, u64, i64, i64) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    )
}

/// Copies into a private partial folder first, so a failed copy never leaves
/// half a file under a real name.
/// `durable` also compares every byte, for a move that removes the originals.
fn copy_item(
    path: &Path,
    target: &Target,
    found: &[Original],
    durable: bool,
    progress: &Progress,
) -> Result<OsString, String> {
    let staging = target.folder.join(format!(
        "{PARTIAL}{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    DirBuilder::new()
        .mode(0o700)
        .create(&staging)
        .map_err(|error| io_text("Couldn’t write to the destination", &error))?;
    let item = staging.join("item");
    let result = copy_tree(path, &item, found, durable, progress).and_then(|()| {
        // A read-only folder cannot change parents, so its mode comes after.
        let folder = target
            .is_dir
            .then(|| fs::symlink_metadata(path))
            .transpose()
            .map_err(|error| io_text("Couldn’t read the source", &error))?;
        let name = target
            .place(&item)
            .map_err(|error| io_text("Couldn’t finish the copy", &error))?;
        if let Some(metadata) = folder {
            finish_folder(&target.folder.join(&name), &metadata, durable)?;
        }
        Ok(name)
    });
    match result {
        Ok(name) => {
            let _ = fs::remove_dir(&staging);
            if durable {
                File::open(target.folder)
                    .and_then(|folder| folder.sync_all())
                    .map_err(|error| {
                        io_text("The copy may not be fully written; originals kept", &error)
                    })?;
            }
            Ok(name)
        }
        Err(error) => match remove_partial(&staging) {
            Ok(()) => Err(error),
            Err(_) => Err(format!(
                "{error} A partial copy is left in {}.",
                staging.display()
            )),
        },
    }
}

/// Copies one item with CopyWiz, then gives everything its own attributes,
/// access rights and times. Links are copied as links and never followed.
fn copy_tree(
    from: &Path,
    to: &Path,
    found: &[Original],
    durable: bool,
    progress: &Progress,
) -> Result<(), String> {
    let link = found.last().is_some_and(|top| top.kind == Kind::Link);
    if link {
        fs::read_link(from)
            .and_then(|goal| symlink(goal, to))
            .map_err(|error| io_text(&format!("Couldn’t copy {}", short(from)), &error))?;
    } else {
        crate::copying::copy(from, to, durable, progress)?;
        every_name_kept(from, to, found)?;
    }
    for original in found {
        let inner = original.path.strip_prefix(from).unwrap_or(Path::new(""));
        if inner.as_os_str().is_empty() {
            finish_item(original, to, true, durable)?;
        } else {
            finish_item(original, &to.join(inner), false, durable)?;
        }
    }
    Ok(())
}

/// A drive that ignores letter case keeps one file for two such names, so a
/// copied folder then holds fewer items than the original.
fn every_name_kept(from: &Path, to: &Path, found: &[Original]) -> Result<(), String> {
    let mut items = HashMap::new();
    for original in found {
        *items.entry(original.path.parent()).or_insert(0) += 1;
    }
    for folder in found
        .iter()
        .filter(|original| original.kind == Kind::Folder)
    {
        let inner = folder.path.strip_prefix(from).unwrap_or(Path::new(""));
        let kept = fs::read_dir(to.join(inner))
            .map_err(|error| io_text(&format!("Couldn’t copy {}", short(&folder.path)), &error))?
            .count();
        if kept < *items.get(&Some(folder.path.as_path())).unwrap_or(&0) {
            return Err(format!(
                "Two names in {} become one on that drive, such as names that differ only in letter case. Rename one and try again.",
                short(&folder.path)
            ));
        }
    }
    Ok(())
}

/// Also proves that the copy is there and complete.
fn finish_item(original: &Original, to: &Path, top: bool, durable: bool) -> Result<(), String> {
    let from = &original.path;
    let read = |error: io::Error| io_text(&format!("Couldn’t read {}", short(from)), &error);
    let write = |error: io::Error| io_text(&format!("Couldn’t copy {}", short(from)), &error);
    let changed = || format!("{} changed while it was copied.", short(from));
    let metadata = fs::symlink_metadata(from).map_err(read)?;
    let copied = fs::symlink_metadata(to).map_err(write)?;
    if stamp(&metadata) != original.stamp && original.kind != Kind::Folder {
        return Err(changed());
    }
    let open = |path: &Path| {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    };
    match original.kind {
        Kind::Link if copied.is_symlink() => set_link_time(to, &metadata),
        Kind::File if copied.is_file() && copied.len() == metadata.len() => {
            let copy = open(to).map_err(write)?;
            copy_attributes(&open(from).map_err(read)?, &copy);
            set_mode_and_times(&copy, &metadata).map_err(write)?;
            if durable {
                copy.sync_all().map_err(write)?;
            }
        }
        Kind::Folder if copied.is_dir() => {
            if let (Ok(source), Ok(copy)) = (File::open(from), File::open(to)) {
                copy_attributes(&source, &copy);
            }
            if top {
                // The caller finishes it after the rename. Until then nobody may
                // see more of it than of the original.
                let mode = metadata.mode() & 0o777 | 0o700;
                let _ = fs::set_permissions(to, Permissions::from_mode(mode));
            } else {
                finish_folder(to, &metadata, durable)?;
            }
        }
        _ => return Err(changed()),
    }
    Ok(())
}

fn finish_folder(to: &Path, metadata: &Metadata, durable: bool) -> Result<(), String> {
    File::open(to)
        .and_then(|folder| {
            set_mode_and_times(&folder, metadata)?;
            if durable {
                folder.sync_all()?;
            }
            Ok(())
        })
        .map_err(|error| io_text(&format!("Couldn’t copy {}", short(to)), &error))
}

fn set_mode_and_times(copy: &File, source: &Metadata) -> io::Result<()> {
    let mut mode = source.mode() & 0o7777;
    // Set-user and set-group bits must not move to another owner.
    if source.uid() != unsafe { libc::geteuid() } {
        mode &= 0o1777;
    }
    if_supported(copy.set_permissions(Permissions::from_mode(mode)))?;
    let mut times = FileTimes::new();
    if let Ok(time) = source.modified() {
        times = times.set_modified(time);
    }
    if let Ok(time) = source.accessed() {
        times = times.set_accessed(time);
    }
    if_supported(copy.set_times(times))
}

/// Some file systems, such as FAT or a phone, keep no permissions or times. The
/// copy is complete without them.
fn if_supported(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EPERM | libc::EOPNOTSUPP | libc::ENOSYS)
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

fn set_link_time(link: &Path, source: &Metadata) {
    let Ok(path) = CString::new(link.as_os_str().as_bytes()) else {
        return;
    };
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: source.mtime() as libc::time_t,
            tv_nsec: source.mtime_nsec() as _,
        },
    ];
    unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
}

/// Extended attributes hold tags and access lists. Best effort: many file
/// systems do not take them.
fn copy_attributes(from: &File, to: &File) {
    let mut names = vec![0u8; 16 * 1024];
    let length =
        unsafe { libc::flistxattr(from.as_raw_fd(), names.as_mut_ptr().cast(), names.len()) };
    let Ok(length) = usize::try_from(length) else {
        return;
    };
    let mut value = vec![0u8; 64 * 1024];
    for name in names[..length].split(|&byte| byte == 0) {
        let Ok(name) = CString::new(name) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let size = unsafe {
            libc::fgetxattr(
                from.as_raw_fd(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            )
        };
        if let Ok(size) = usize::try_from(size) {
            unsafe {
                libc::fsetxattr(
                    to.as_raw_fd(),
                    name.as_ptr(),
                    value.as_ptr().cast(),
                    size,
                    0,
                )
            };
        }
    }
}

/// Removes only what was copied and has not changed since. A folder that gained
/// something new is not empty, so it stays. Returns how many items were kept.
fn remove_originals(originals: &[Original]) -> usize {
    let mut kept = 0;
    for original in originals {
        let unchanged = fs::symlink_metadata(&original.path).is_ok_and(|metadata| {
            if original.kind == Kind::Folder {
                (metadata.dev(), metadata.ino()) == (original.stamp.0, original.stamp.1)
            } else {
                stamp(&metadata) == original.stamp
            }
        });
        let remove = || {
            if original.kind == Kind::Folder {
                fs::remove_dir(&original.path)
            } else {
                fs::remove_file(&original.path)
            }
        };
        let removed = unchanged
            && remove()
                .or_else(|error| {
                    // A read-only folder that is being moved away.
                    match original.path.parent() {
                        Some(parent)
                            if error.kind() == io::ErrorKind::PermissionDenied
                                && originals.iter().any(|item| item.path == parent) =>
                        {
                            make_writable(parent)?;
                            remove()
                        }
                        _ => Err(error),
                    }
                })
                .is_ok();
        kept += usize::from(!removed);
    }
    kept
}

fn make_writable(folder: &Path) -> io::Result<()> {
    let mode = fs::symlink_metadata(folder)?.mode() & 0o7777;
    fs::set_permissions(folder, Permissions::from_mode(mode | 0o700))
}

/// Removes a partial copy that this process made.
fn remove_partial(staging: &Path) -> io::Result<()> {
    fn open_up(folder: &Path) {
        let _ = make_writable(folder);
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open_up(&entry.path());
            }
        }
    }
    open_up(staging);
    fs::remove_dir_all(staging)
}

fn recycle(paths: Vec<PathBuf>) -> Result<String, String> {
    let paths = unique_items(paths)?;
    let data = crate::native::xdg("XDG_DATA_HOME", ".local/share")
        .ok_or("No home folder, so there is no Trash.")?;
    recycle_into(&paths, &data, Command::new("gio"))
}

/// `gio` handles other drives. Without it only the home Trash is used. Neither
/// path ever deletes.
fn recycle_into(paths: &[PathBuf], data: &Path, mut gio: Command) -> Result<String, String> {
    let trash = data.join("Trash");
    let actual_trash = fs::canonicalize(&trash).unwrap_or_else(|_| trash.clone());
    for path in paths {
        let metadata = require_item(path)?;
        let actual = path
            .parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .zip(path.file_name())
            .map(|(parent, name)| parent.join(name))
            .ok_or("Couldn’t access the item.")?;
        if actual.starts_with(&actual_trash) {
            return Err("This item is already in the Trash.".into());
        }
        if metadata.is_dir() && actual_trash.starts_with(&actual) {
            return Err("This folder holds the Trash and cannot go into it.".into());
        }
    }
    gio.arg("trash").arg("--");
    let program = gio.get_program().to_owned();
    for (done, path) in paths.iter().enumerate() {
        let mut command = Command::new(&program);
        command.args(gio.get_args()).arg(path);
        for (key, value) in gio.get_envs() {
            if let Some(value) = value {
                command.env(key, value);
            }
        }
        let result = match run(command) {
            Err(error) if crate::native::not_installed(&error) => home_trash(path, &trash),
            Err(error) => Err(error.to_string()),
            Ok(result) => result,
        };
        if let Err(error) = result {
            let moved = if done == 0 {
                String::new()
            } else {
                format!("Moved {done} of {} items. ", paths.len())
            };
            return Err(format!(
                "{moved}Couldn’t move {} to the Trash, so it was left in place. {error}",
                short(path)
            ));
        }
    }
    Ok(item_status(paths.len(), "Moved", "to the Trash"))
}

/// Runs a command with a time limit, giving back the reason when it fails.
fn run(mut command: Command) -> io::Result<Result<(), String>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + TRASH_WAIT;
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(Ok(()));
            }
            let mut text = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut text);
            }
            // "gio: file:///…: the reason"
            let reason = text.trim().rsplit(": ").next().unwrap_or_default();
            return Ok(Err(reason.to_owned()));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Err("The Trash did not answer in time.".into()));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The freedesktop Trash in the home folder, for systems without `gio`.
fn home_trash(path: &Path, trash: &Path) -> Result<(), String> {
    let failed = |error: io::Error| error.to_string();
    let (files, info) = (trash.join("files"), trash.join("info"));
    for folder in [&files, &info] {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(failed)?;
    }
    let parent = path.parent().ok_or("This item has no folder.")?;
    let item = fs::symlink_metadata(path).map_err(failed)?;
    if item.dev() != fs::metadata(&files).map_err(failed)?.dev() {
        return Err("It is on another drive. Install gio to use that drive's Trash.".into());
    }
    let original = fs::canonicalize(parent)
        .map_err(failed)?
        .join(path.file_name().unwrap_or_default());
    let now = unsafe { libc::time(std::ptr::null_mut()) } as i64;
    let time = crate::native::local_time(now).ok_or("The clock is unreadable.")?;
    let body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={:04}-{:02}-{:02}T{:02}:{:02}:{:02}\n",
        clipboard::encode_path(&original),
        time.tm_year + 1900,
        time.tm_mon + 1,
        time.tm_mday,
        time.tm_hour,
        time.tm_min,
        time.tm_sec
    );
    let name = path.file_name().unwrap_or_default();
    // The record keeps the full name, so a long one can be cut to make room.
    let most = MAX_NAME_BYTES - TRASH_RECORD.len();
    for number in 0..10_000 {
        let candidate = numbered(name, number, false, item.is_dir(), most);
        let mut record = candidate.clone();
        record.push(TRASH_RECORD);
        let record = info.join(record);
        // Creating the record first claims the name.
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&record)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(failed(error)),
        };
        let moved = file
            .write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| rename_noreplace(path, &files.join(&candidate)));
        match moved {
            Ok(()) => return Ok(()),
            Err(error) => {
                let _ = fs::remove_file(&record);
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(failed(error));
                }
            }
        }
    }
    Err("The Trash has too many items with this name.".into())
}

fn item_status(count: usize, verb: &str, suffix: &str) -> String {
    let noun = if count == 1 { "item" } else { "items" };
    format!("{verb} {count} {noun} {suffix}.")
}

fn short(path: &Path) -> String {
    format!(
        "“{}”",
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
    )
}

fn require_item(path: &Path) -> Result<Metadata, String> {
    validate_path(path)?;
    if path.file_name().is_none() {
        return Err("Select a file or folder.".to_owned());
    }
    fs::symlink_metadata(path).map_err(|error| io_text("Couldn’t access the item", &error))
}

fn require_directory(path: &Path) -> Result<(), String> {
    validate_path(path)?;
    let metadata =
        fs::metadata(path).map_err(|error| io_text("Couldn’t open the folder", &error))?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err("Select an existing folder.".to_owned())
    }
}

fn unique_items(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        return Err("Select at least one item.".to_owned());
    }
    if paths.len() > MAX_ITEMS {
        return Err("Select fewer items for this operation.".to_owned());
    }
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(paths.len());
    for path in paths {
        validate_path(&path)?;
        // With a slash at its end, the name of a link means the folder behind it.
        let path: PathBuf = path.components().collect();
        if seen.insert(path.clone()) {
            result.push(path);
        }
    }
    Ok(result)
}

pub(crate) fn validate_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.as_os_str().as_bytes().contains(&0) {
        return Err("A full file path is required.".to_owned());
    }
    Ok(())
}

/// Linux allows every byte in a name except "/" and NUL.
pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) || name.len() > MAX_NAME_BYTES
    {
        return Err("Enter a file or folder name without “/”.".to_owned());
    }
    Ok(())
}

fn io_text(context: &str, error: &io::Error) -> String {
    // Without the number of the error, which only helps programmers.
    let reason = error.to_string();
    let reason = reason.split(" (os error").next().unwrap_or_default();
    format!("{context}. {reason}.")
}

#[cfg(test)]
#[path = "file_ops_tests.rs"]
mod tests;
