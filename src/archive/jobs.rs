//! The work with archives, all of it away from the window: reading the list,
//! taking things out and putting them in. Nothing is ever written over: `zwz`
//! works in a new folder of its own, and what it made is then moved into place.
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use super::run::{self, Call, Stop};
use super::{BROKEN, Index, numbered, parse, safe_member, sentence};

const LIST_BYTES: u64 = 64 << 20;
const LIST_TIME: Duration = Duration::from_secs(60);
/// The most that the names of chosen members may take on a command line.
const MAX_NAMES: usize = 24_000;
const KEPT_LISTS: usize = 4;
pub(crate) const STOPPED: &str = "Stopped. Nothing was left half done.";

/// How far a job is, and whether the person wants it to end.
#[derive(Default)]
pub(crate) struct Work {
    pub done: AtomicU64,
    /// Zero when nobody knows.
    pub total: AtomicU64,
    pub stop: AtomicBool,
}

/// Where the things that are taken out go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Into {
    /// Loose into a folder that is there.
    Here(PathBuf),
    /// Into a folder, made new if it is not there.
    Folder(PathBuf),
    /// Into a new folder, under the first free name like this one.
    New(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp(Option<SystemTime>, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    Some(Stamp(metadata.modified().ok(), metadata.len()))
}

#[derive(Default)]
struct Known {
    lists: Vec<(PathBuf, Stamp, Arc<Index>)>,
    passwords: HashMap<PathBuf, String>,
    copies: HashMap<(PathBuf, String), (Stamp, PathBuf)>,
}

fn known() -> std::sync::MutexGuard<'static, Known> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    KNOWN
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Kept in memory only, until FileWiz closes.
pub(crate) fn unlock(archive: &Path, password: String) {
    let mut known = known();
    known.lists.retain(|(path, ..)| path != archive);
    known.passwords.insert(archive.to_owned(), password);
}

pub(crate) fn has_password(archive: &Path) -> bool {
    known().passwords.contains_key(archive)
}

fn password(archive: &Path) -> Option<String> {
    known().passwords.get(archive).cloned()
}

/// Runs `zwz` with these arguments on an archive.
fn zwz(
    archive: &Path,
    args: &[std::ffi::OsString],
    time: Option<Duration>,
    tick: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let password = password(archive);
    let mut command = run::command().map_err(|_| BROKEN)?;
    if password.is_some() {
        command.arg("--password-stdin");
    }
    command.args(args);
    let call = Call {
        command,
        password: password.as_deref(),
        most: LIST_BYTES,
        time,
    };
    run::run(call, tick).map_err(|stop| match stop {
        Stop::Cancelled => STOPPED,
        Stop::TooSlow => "This archive takes too long to read.",
        Stop::TooMuch => "This archive holds too much to show.",
        Stop::Failed(said) => sentence(&said),
    })
}

/// What is in an archive. Read once, and again when the file has changed.
pub(crate) fn list(
    archive: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Arc<Index>, &'static str> {
    let now = stamp(archive).ok_or("The archive is no longer there.")?;
    let kept = known()
        .lists
        .iter()
        .find(|(path, then, _)| path == archive && *then == now)
        .map(|(.., index)| index.clone());
    if let Some(index) = kept {
        return Ok(index);
    }
    let real = fs::canonicalize(archive).map_err(|_| BROKEN)?;
    let args = ["list".into(), "--json".into(), "--".into(), real.into()];
    let json = zwz(archive, &args, Some(LIST_TIME), &mut || !cancelled())?;
    let index = Arc::new(parse(&json)?);
    let mut known = known();
    known.lists.retain(|(path, ..)| path != archive);
    if known.lists.len() >= KEPT_LISTS {
        known.lists.remove(0);
    }
    known.lists.push((archive.to_owned(), now, index.clone()));
    Ok(index)
}

/// Makes a folder that nothing had before, only for this user where the system
/// says so by itself.
fn new_folder(within: &Path, start: &str, private: bool) -> io::Result<PathBuf> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    loop {
        let folder = within.join(format!(
            "{start}-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        match create(&folder, private) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(target_os = "linux")]
fn create(folder: &Path, private: bool) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let mode = if private { 0o700 } else { 0o777 };
    fs::DirBuilder::new().mode(mode).create(folder)
}

/// The temporary folder of Windows is already the user's own.
#[cfg(not(target_os = "linux"))]
fn create(folder: &Path, _private: bool) -> io::Result<()> {
    fs::create_dir(folder)
}

/// The folder for single files that are looked at, made when first needed.
fn private() -> &'static Mutex<Option<PathBuf>> {
    static PRIVATE: Mutex<Option<PathBuf>> = Mutex::new(None);
    &PRIVATE
}

fn private_folder() -> io::Result<PathBuf> {
    let mut held = private()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(folder) = held.as_ref() {
        return Ok(folder.clone());
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| cfg!(unix) && path.is_absolute())
        .unwrap_or_else(std::env::temp_dir);
    let folder = new_folder(&base, "filewiz-archive", true)?;
    *held = Some(folder.clone());
    Ok(folder)
}

/// Removes the copies of single files. Call when the window has closed.
pub(crate) fn clean_up() {
    let folder = private()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    known().copies.clear();
    if let Some(folder) = folder {
        remove(&folder);
    }
}

/// Removes a folder of our own, also what an archive made read-only in it.
fn remove(folder: &Path) {
    let _ = walk(folder, &mut |path, metadata| {
        writable(path, metadata);
        Ok(())
    });
    let _ = fs::remove_dir_all(folder);
}

#[cfg(unix)]
fn writable(path: &Path, metadata: &fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode();
    if metadata.is_dir() && mode & 0o700 != 0o700 {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700));
    }
}

#[cfg(not(unix))]
fn writable(path: &Path, metadata: &fs::Metadata) {
    let mut permissions = metadata.permissions();
    if permissions.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
}

/// Looks at a folder and all in it, without following links.
fn walk(
    folder: &Path,
    each: &mut dyn FnMut(&Path, &fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let mut left = vec![folder.to_path_buf()];
    while let Some(at) = left.pop() {
        let metadata = fs::symlink_metadata(&at)?;
        each(&at, &metadata)?;
        if metadata.is_dir() {
            for item in fs::read_dir(&at)? {
                left.push(item?.path());
            }
        }
    }
    Ok(())
}

/// Nothing but folders and plain files may come out of an archive.
fn only_plain(folder: &Path) -> Result<(), &'static str> {
    walk(folder, &mut |path, metadata| {
        if !metadata.is_dir() && !metadata.is_file() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        writable_folder(path, metadata);
        Ok(())
    })
    .map_err(|_| super::UNSAFE)
}

/// A folder that cannot be written cannot be moved either.
fn writable_folder(path: &Path, metadata: &fs::Metadata) {
    if metadata.is_dir() {
        writable(path, metadata);
    }
}

fn extract_args(
    archive: &Path,
    members: &[String],
    to: &Path,
) -> Result<Vec<std::ffi::OsString>, &'static str> {
    let real = fs::canonicalize(archive).map_err(|_| BROKEN)?;
    let mut args: Vec<std::ffi::OsString> = vec!["extract".into(), "--json".into()];
    let mut length = 0;
    for member in members {
        if !safe_member(member) {
            return Err(super::UNSAFE);
        }
        length += member.len() + 12;
        args.push(format!("--member={member}").into());
    }
    if length > MAX_NAMES {
        return Err("Choose fewer items, or the folder they are in.");
    }
    args.extend(["--".into(), real.into(), to.into()]);
    Ok(args)
}

/// Takes one file out into the private folder, read-only, for looking at.
pub(crate) fn take_out(
    archive: &Path,
    member: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<PathBuf, &'static str> {
    const CANNOT: &str = "The file could not be taken out of the archive.";
    let now = stamp(archive).ok_or("The archive is no longer there.")?;
    let key = (archive.to_owned(), member.to_owned());
    let kept = known().copies.get(&key).cloned();
    if let Some((then, copy)) = kept
        && then == now
        && copy.is_file()
    {
        return Ok(copy);
    }
    let folder = private_folder()
        .and_then(|folder| new_folder(&folder, "one", true))
        .map_err(|_| CANNOT)?;
    let args = extract_args(archive, std::slice::from_ref(&key.1), &folder)?;
    let result = zwz(archive, &args, None, &mut || !cancelled()).and_then(|_| {
        only_plain(&folder)?;
        let copy = folder.join(member);
        let metadata = fs::symlink_metadata(&copy).map_err(|_| CANNOT)?;
        if !metadata.is_file() {
            return Err(CANNOT);
        }
        read_only(&copy).map_err(|_| CANNOT)?;
        Ok(copy)
    });
    match &result {
        Ok(copy) => {
            known().copies.insert(key, (now, copy.clone()));
        }
        Err(_) => remove(&folder),
    }
    result
}

#[cfg(unix)]
fn read_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o400))
}

#[cfg(not(unix))]
fn read_only(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions)
}

/// The bytes of all files in a folder, which grows while `zwz` writes.
fn bytes_in(folder: &Path) -> u64 {
    let mut bytes = 0;
    let _ = walk(folder, &mut |_, metadata| {
        if metadata.is_file() {
            bytes += metadata.len();
        }
        Ok(())
    });
    bytes
}

/// Watches the size of the work folder, not so often that it slows the work.
fn follow<'a>(work: &'a Work, staging: &'a Path) -> impl FnMut() -> bool + 'a {
    let mut next = Instant::now();
    move || {
        if Instant::now() >= next {
            let started = Instant::now();
            work.done.store(bytes_in(staging), Ordering::Relaxed);
            next = Instant::now() + (started.elapsed() * 10).max(Duration::from_millis(200));
        }
        !work.stop.load(Ordering::Relaxed)
    }
}

/// Moves under the first free name. Never replaces anything.
fn place(from: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let is_folder = fs::symlink_metadata(from)?.is_dir();
    for number in 0..10_000 {
        let to = folder.join(numbered(name, number, is_folder));
        match rename_new(from, &to) {
            Ok(()) => return Ok(to),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    crate::file_ops::rename_noreplace(from, to)
}

fn name_of(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Archive")
}

/// Puts what is in `from` where it was asked for.
fn deliver(from: &Path, into: &Into) -> io::Result<PathBuf> {
    match into {
        Into::New(wanted) => {
            let parent = wanted.parent().ok_or(io::ErrorKind::InvalidInput)?;
            fs::create_dir_all(parent)?;
            place(from, parent, name_of(wanted))
        }
        Into::Here(folder) | Into::Folder(folder) => {
            fs::create_dir_all(folder)?;
            for item in fs::read_dir(from)? {
                let item = item?;
                let name = item.file_name();
                let name = name.to_str().ok_or(io::ErrorKind::InvalidData)?;
                place(&item.path(), folder, name)?;
            }
            Ok(folder.clone())
        }
    }
}

/// The closest folder that is there, so that the work is done on the same drive.
fn existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|at| at.is_dir())
}

/// Takes `members` out, or everything. `inner` is the folder of the archive they
/// were chosen in, which is left out of what they end up in.
pub(crate) fn extract(
    archive: &Path,
    members: &[String],
    inner: &str,
    into: &Into,
    work: &Work,
) -> Result<String, &'static str> {
    const CANNOT: &str = "The items could not be written there.";
    let base = match into {
        Into::New(path) => path.parent().and_then(existing),
        Into::Here(path) | Into::Folder(path) => existing(path),
    }
    .ok_or(CANNOT)?;
    // The list is only needed to say how far it is; an archive that cannot be
    // listed says why when it is taken out.
    if let Ok(index) = list(archive, &|| work.stop.load(Ordering::Relaxed)) {
        work.total.store(index.size_of(members), Ordering::Relaxed);
    }
    let staging = new_folder(base, ".filewiz-extract", false).map_err(|error| {
        match sentence(&error.to_string()) {
            BROKEN => CANNOT,
            other => other,
        }
    })?;
    // `zwz` writes beside the folder it is given, so it gets one inside the
    // work folder, where what it has written so far can be counted.
    let out = staging.join("out");
    let made = fs::create_dir(&out).map_err(|_| CANNOT);
    let result = made
        .and_then(|()| extract_args(archive, members, &out))
        .and_then(|args| {
            zwz(archive, &args, None, &mut follow(work, &staging))?;
            only_plain(&out)?;
            if work.stop.load(Ordering::Relaxed) {
                return Err(STOPPED);
            }
            let from = out.join(inner);
            deliver(&from, into).map_err(|_| CANNOT)
        });
    if staging.exists() {
        remove(&staging);
    }
    result.map(|to| format!("Extracted to “{}”.", name_of(&to)))
}

/// A name for the ZIP of these items, beside them.
pub(crate) fn zip_name(paths: &[PathBuf], folder: &Path) -> String {
    let name = match paths {
        [one] if one.is_dir() => one.file_name(),
        [one] => one.file_stem(),
        _ => folder.file_name(),
    };
    let name = name.map_or_else(|| "Archive".into(), |name| name.to_string_lossy());
    format!("{name}.zip")
}

/// Puts items into a new ZIP in `folder`.
pub(crate) fn compress(paths: &[PathBuf], folder: &Path, work: &Work) -> Result<String, String> {
    const CANNOT: &str = "The ZIP could not be made.";
    let name = zip_name(paths, folder);
    let staging = new_folder(folder, ".filewiz-compress", false)
        .map_err(|_| "You are not allowed to write here.".to_owned())?;
    let staged = staging.join(&name);
    let mut args: Vec<std::ffi::OsString> = vec![
        "create".into(),
        "--json".into(),
        "--".into(),
        staged.clone().into(),
    ];
    args.extend(paths.iter().map(|path| path.clone().into()));
    let result = run::command()
        .map_err(|_| CANNOT.to_owned())
        .and_then(|mut command| {
            command.args(args);
            let call = Call {
                command,
                password: None,
                most: LIST_BYTES,
                time: None,
            };
            run::run(call, &mut follow(work, &staging)).map_err(|stop| match stop {
                Stop::Cancelled => STOPPED.to_owned(),
                Stop::Failed(said) if said.contains("symbolic link") => {
                    "Links cannot be put into a ZIP.".to_owned()
                }
                Stop::Failed(said) => match sentence(&said) {
                    BROKEN => CANNOT.to_owned(),
                    super::UNSAFE => "A name here cannot be put into a ZIP.".to_owned(),
                    other => other.to_owned(),
                },
                Stop::TooSlow | Stop::TooMuch => CANNOT.to_owned(),
            })
        })
        .and_then(|_| place(&staged, folder, &name).map_err(|_| CANNOT.to_owned()));
    remove(&staging);
    result.map(|to| format!("Made “{}”.", name_of(&to)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("filewiz-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn what_is_taken_out_never_replaces_anything() {
        let base = base("deliver");
        let from = base.join("from");
        fs::create_dir_all(from.join("d")).unwrap();
        fs::write(from.join("a.txt"), "new").unwrap();
        let to = base.join("to");
        fs::create_dir_all(to.join("d")).unwrap();
        fs::write(to.join("a.txt"), "old").unwrap();
        deliver(&from, &Into::Here(to.clone())).unwrap();
        assert_eq!(fs::read(to.join("a.txt")).unwrap(), b"old");
        assert_eq!(fs::read(to.join("a (2).txt")).unwrap(), b"new");
        assert!(to.join("d (2)").is_dir());

        fs::write(from.join("b"), "b").unwrap();
        let made = deliver(&from, &Into::New(to.clone())).unwrap();
        assert_eq!(made, base.join("to (2)"));
        assert_eq!(fs::read(made.join("b")).unwrap(), b"b");
        fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_came_out_is_not_passed_on() {
        let base = base("plain");
        fs::write(base.join("file"), "x").unwrap();
        assert_eq!(only_plain(&base), Ok(()));
        std::os::unix::fs::symlink("/etc", base.join("out")).unwrap();
        assert_eq!(only_plain(&base), Err(super::super::UNSAFE));
        assert_eq!(bytes_in(&base), 1);
        remove(&base);
        assert!(!base.exists());
    }

    #[test]
    fn a_zip_is_named_after_what_is_in_it() {
        let base = base("zipname");
        fs::create_dir(base.join("v1.2")).unwrap();
        fs::write(base.join("a.txt"), "").unwrap();
        let folder = Path::new("/home/me/Documents");
        assert_eq!(zip_name(&[base.join("v1.2")], folder), "v1.2.zip");
        assert_eq!(zip_name(&[base.join("a.txt")], folder), "a.zip");
        let two = [base.join("a.txt"), base.join("v1.2")];
        assert_eq!(zip_name(&two, folder), "Documents.zip");
        assert_eq!(zip_name(&two, Path::new("/")), "Archive.zip");
        fs::remove_dir_all(base).unwrap();
    }
}
