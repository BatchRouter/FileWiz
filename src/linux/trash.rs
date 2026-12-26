//! The Trash as freedesktop.org describes it: what lies in it, putting things
//! back and deleting them for good.
//!
//! Deleting for good takes only entries directly inside the `files` folder of a
//! trash, with their records, and never follows a link out of it.
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::{
    MAX_ITEMS, TRASH_RECORD, Target, holds_mount, item_status, move_item, remove_partial, short,
};
use crate::Progress;

const MAX_RECORD: u64 = 16 * 1024;
const DRIVE_TIME: Duration = Duration::from_secs(1);
/// File systems that are not drives.
const NOT_DRIVES: [&[u8]; 18] = [
    b"proc",
    b"sysfs",
    b"devtmpfs",
    b"devpts",
    b"cgroup",
    b"cgroup2",
    b"securityfs",
    b"debugfs",
    b"tracefs",
    b"pstore",
    b"bpf",
    b"configfs",
    b"fusectl",
    b"mqueue",
    b"hugetlbfs",
    b"autofs",
    b"squashfs",
    b"efivarfs",
];

#[derive(Debug)]
pub enum Job {
    PutBack(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
}

/// One thing in a trash.
pub struct Item {
    /// Where it lies now.
    pub path: PathBuf,
    /// The name it had.
    pub name: OsString,
    /// Where it was, when its record says so.
    pub was: Option<PathBuf>,
    /// When it was deleted, as `2026-01-31T10:00:00`.
    pub deleted: Option<String>,
}

/// One trash folder.
struct Can {
    base: PathBuf,
    /// The drive it belongs to. `None` for the one in the home folder.
    top: Option<PathBuf>,
}

impl Can {
    fn files(&self) -> PathBuf {
        self.base.join("files")
    }

    fn info(&self) -> PathBuf {
        self.base.join("info")
    }

    fn record(&self, name: &OsStr) -> PathBuf {
        let mut record = name.to_owned();
        record.push(TRASH_RECORD);
        self.info().join(record)
    }

    /// A link in place of one of the folders would lead somewhere else.
    fn sound(&self) -> bool {
        let info = fs::symlink_metadata(self.info());
        real_folder(&self.base)
            && real_folder(&self.files())
            && info.map_or_else(
                |error| error.kind() == io::ErrorKind::NotFound,
                |info| info.is_dir(),
            )
    }
}

fn real_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn data() -> Option<PathBuf> {
    crate::native::xdg("XDG_DATA_HOME", ".local/share")
}

/// The folder that stands for the Trash in a tab.
pub(crate) fn root() -> Option<PathBuf> {
    data().map(|data| data.join("Trash/files"))
}

/// The trash in the home folder and those of every drive that answers, and
/// whether all of them did.
fn cans() -> (Vec<Can>, bool) {
    static WAITING: Waiting = Mutex::new(Vec::new());
    let mounts = fs::read("/proc/self/mounts").unwrap_or_default();
    let uid = unsafe { libc::geteuid() };
    let mut cans = cans_of(data().as_deref(), &[], uid);
    let ask = move |top: PathBuf| cans_of(None, &[top], uid);
    let (found, all) = ask_each(&WAITING, tops(&mounts), DRIVE_TIME, ask);
    for can in found.into_iter().flatten() {
        if cans.iter().all(|known| known.base != can.base) {
            cans.push(can);
        }
    }
    (cans, all)
}

/// Drives that have been asked and have not answered, and since when.
type Waiting = Mutex<Vec<(PathBuf, Instant)>>;

/// Asks every drive at once. A network drive that hangs must not hold up the
/// others, and is not asked again while it still has not answered.
fn ask_each<T: Send + 'static>(
    waiting: &'static Waiting,
    tops: Vec<PathBuf>,
    time: Duration,
    ask: impl Fn(PathBuf) -> T + Clone + Send + 'static,
) -> (Vec<T>, bool) {
    let lock = || lock_of(waiting);
    let (send, answers) = mpsc::channel();
    let (mut asked, mut all) = (0, true);
    for top in tops {
        let now = Instant::now();
        if lock()
            .iter()
            .any(|(other, since)| *other == top && since.elapsed() > time)
        {
            all = false;
            continue;
        }
        lock().push((top.clone(), now));
        let (send, ask) = (send.clone(), ask.clone());
        let started = std::thread::Builder::new().spawn(move || {
            let answer = ask(top.clone());
            lock_of(waiting).retain(|entry| *entry != (top.clone(), now));
            let _ = send.send(answer);
        });
        asked += usize::from(started.is_ok());
    }
    let deadline = Instant::now() + time;
    let mut found = Vec::new();
    while found.len() < asked {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(answer) = answers.recv_timeout(left) else {
            return (found, false);
        };
        found.push(answer);
    }
    (found, all)
}

fn lock_of(waiting: &Waiting) -> std::sync::MutexGuard<'_, Vec<(PathBuf, Instant)>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

fn tops(mounts: &[u8]) -> Vec<PathBuf> {
    let mut tops = Vec::new();
    for line in mounts.split(|&byte| byte == b'\n') {
        let mut fields = line.split(|&byte| byte == b' ').skip(1);
        let (Some(point), Some(kind)) = (fields.next(), fields.next()) else {
            continue;
        };
        if NOT_DRIVES.contains(&kind) {
            continue;
        }
        let top = PathBuf::from(OsString::from_vec(crate::native::unescape(point)));
        if !tops.contains(&top) {
            tops.push(top);
        }
    }
    tops
}

fn cans_of(data: Option<&Path>, tops: &[PathBuf], uid: u32) -> Vec<Can> {
    let mut cans = Vec::new();
    // The user may keep the home trash somewhere else through a link.
    if let Some(base) = data.and_then(|data| fs::canonicalize(data.join("Trash")).ok()) {
        cans.push(Can { base, top: None });
    }
    for top in tops {
        let shared = top.join(".Trash");
        // The rules ask for a real folder with the sticky bit.
        let trusted = fs::symlink_metadata(&shared)
            .is_ok_and(|metadata| metadata.is_dir() && metadata.mode() & libc::S_ISVTX != 0);
        let own = top.join(format!(".Trash-{uid}"));
        for base in [trusted.then(|| shared.join(uid.to_string())), Some(own)]
            .into_iter()
            .flatten()
        {
            let mine = fs::symlink_metadata(&base)
                .is_ok_and(|metadata| metadata.is_dir() && metadata.uid() == uid);
            if mine && cans.iter().all(|can| can.base != base) {
                cans.push(Can {
                    base,
                    top: Some(top.clone()),
                });
            }
        }
    }
    cans.retain(Can::sound);
    cans
}

/// Makes the home trash, so that it can be watched before anything is in it.
fn make_home() {
    let Some(trash) = data().map(|data| data.join("Trash")) else {
        return;
    };
    for folder in ["files", "info"] {
        let _ = DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(trash.join(folder));
    }
}

/// What the trash folders hold, at most `most` items, and whether that is all.
pub(crate) fn items(most: usize) -> (Vec<Item>, bool) {
    make_home();
    let (cans, answered) = cans();
    let (items, all) = items_in(&cans, most);
    (items, all && answered)
}

/// The folders whose changes change the list.
pub(crate) fn watched() -> Vec<PathBuf> {
    make_home();
    cans()
        .0
        .iter()
        .flat_map(|can| [can.files(), can.info()])
        .collect()
}

fn items_in(cans: &[Can], most: usize) -> (Vec<Item>, bool) {
    let mut items = Vec::new();
    for can in cans {
        for entry in fs::read_dir(can.files()).into_iter().flatten().flatten() {
            if items.len() == most {
                return (items, false);
            }
            let name = entry.file_name();
            let (was, deleted) = read_record(can, &name);
            items.push(Item {
                path: entry.path(),
                name: was
                    .as_deref()
                    .and_then(Path::file_name)
                    .map_or_else(|| name.clone(), OsStr::to_owned),
                was,
                deleted,
            });
        }
    }
    (items, true)
}

fn read_record(can: &Can, name: &OsStr) -> (Option<PathBuf>, Option<String>) {
    let mut bytes = Vec::new();
    let read = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(can.record(name))
        .and_then(|file| {
            if !file.metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            file.take(MAX_RECORD).read_to_end(&mut bytes)
        });
    if read.is_err() {
        return (None, None);
    }
    let (path, date) = parse_record(&bytes);
    (
        path.and_then(|path| original(can.top.as_deref(), path)),
        date,
    )
}

/// The path and the date of a `.trashinfo`, as far as they can be read.
fn parse_record(bytes: &[u8]) -> (Option<PathBuf>, Option<String>) {
    let mut lines = bytes
        .split(|&byte| byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let (mut path, mut date) = (None, None);
    if lines.next() != Some(b"[Trash Info]") {
        return (path, date);
    }
    for line in lines.take_while(|line| !line.starts_with(b"[")) {
        if let Some(value) = line.strip_prefix(b"Path=") {
            path = path.or_else(|| decode(value));
        } else if let Some(value) = line.strip_prefix(b"DeletionDate=") {
            date = date.or_else(|| checked_date(value));
        }
    }
    (path, date)
}

fn decode(value: &[u8]) -> Option<PathBuf> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value;
    while let Some((&byte, after)) = rest.split_first() {
        if byte == b'%' {
            let digits = std::str::from_utf8(after.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            rest = &after[2..];
        } else {
            bytes.push(byte);
            rest = after;
        }
    }
    (!bytes.is_empty() && !bytes.contains(&0)).then(|| PathBuf::from(OsString::from_vec(bytes)))
}

fn checked_date(value: &[u8]) -> Option<String> {
    let pattern = b"0000-00-00T00:00:00";
    let value = value.get(..pattern.len())?;
    let fits = value.iter().zip(pattern).all(|(&byte, &like)| {
        if like == b'0' {
            byte.is_ascii_digit()
        } else {
            byte == like
        }
    });
    fits.then(|| String::from_utf8_lossy(value).into_owned())
}

/// Where a record means. A drive's trash may only name places on that drive,
/// and no record may climb with "..".
fn original(top: Option<&Path>, path: PathBuf) -> Option<PathBuf> {
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return None;
    }
    let path = match top {
        Some(top) if path.is_relative() => top.join(path),
        Some(top) if !path.starts_with(top) => return None,
        _ => path,
    };
    (path.is_absolute() && path.file_name().is_some()).then_some(path)
}

pub(crate) fn perform(job: Job) -> Result<String, String> {
    match job {
        Job::PutBack(paths) => put_back(&cans().0, &paths),
        Job::Delete(paths) => delete(&cans().0, &paths),
    }
}

/// The trash that `path` lies directly in, and its name there.
fn entry<'a>(cans: &'a [Can], path: &Path) -> Result<(&'a Can, OsString), String> {
    let found = path.file_name().and_then(|name| {
        cans.iter()
            .find(|can| can.files().join(name).as_os_str() == path.as_os_str())
            .map(|can| (can, name.to_owned()))
    });
    match found {
        Some((can, name)) if can.sound() => Ok((can, name)),
        _ => Err(format!(
            "{} is not in the Trash, so it was left.",
            short(path)
        )),
    }
}

fn put_back(cans: &[Can], paths: &[PathBuf]) -> Result<String, String> {
    let mut renamed = 0;
    for (done, path) in paths.iter().enumerate().take(MAX_ITEMS) {
        match restore(cans, path) {
            Ok(new_name) => renamed += usize::from(new_name),
            Err(error) if done == 0 => return Err(error),
            Err(error) => {
                return Err(format!("Put back {done} of {} items. {error}", paths.len()));
            }
        }
    }
    let mut status = item_status(paths.len().min(MAX_ITEMS), "Put", "back");
    if renamed == 1 {
        status.push_str(" 1 got a new name so nothing was replaced.");
    } else if renamed > 1 {
        status.push_str(&format!(
            " {renamed} got new names so nothing was replaced."
        ));
    }
    Ok(status)
}

/// Returns whether the item got a new name.
fn restore(cans: &[Can], path: &Path) -> Result<bool, String> {
    let (can, name) = entry(cans, path)?;
    let (was, _) = read_record(can, &name);
    let unknown = || {
        format!(
            "Where {} was is not known, so it stays in the Trash.",
            short(path)
        )
    };
    let was = was.ok_or_else(unknown)?;
    let (folder, old) = was.parent().zip(was.file_name()).ok_or_else(unknown)?;
    make_folder(can.top.as_deref(), folder)?;
    let target = Target {
        folder,
        name: old,
        is_dir: real_folder(path),
        same_folder: false,
    };
    let placed = move_item(path, &target, &[], &Progress::default())?;
    let _ = fs::remove_file(can.record(&name));
    Ok(placed != old)
}

/// Makes the old folder again. On another drive, a link must not lead it away
/// from that drive.
fn make_folder(top: Option<&Path>, folder: &Path) -> Result<(), String> {
    const AWAY: &str = "The old folder now leads to another place, so nothing was moved.";
    let inside = |found: &Path| {
        top.is_none_or(|top| {
            fs::canonicalize(top)
                .and_then(|top| Ok(fs::canonicalize(found)?.starts_with(top)))
                .unwrap_or(false)
        })
    };
    let there = folder.ancestors().find(|part| part.exists());
    if !there.is_some_and(inside) {
        return Err(AWAY.into());
    }
    fs::create_dir_all(folder)
        .map_err(|error| super::io_text("Couldn’t make the old folder again", &error))?;
    inside(folder).then_some(()).ok_or_else(|| AWAY.into())
}

fn delete(cans: &[Can], paths: &[PathBuf]) -> Result<String, String> {
    let mut failed = None;
    let mut done = 0;
    for path in paths {
        match delete_one(cans, path) {
            Ok(()) => done += 1,
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    cans.iter().for_each(forget_records);
    match failed {
        None => Ok(item_status(done, "Deleted", "for good")),
        Some(error) => Err(format!("Deleted {done} of {} items. {error}", paths.len())),
    }
}

fn delete_one(cans: &[Can], path: &Path) -> Result<(), String> {
    let (can, name) = entry(cans, path)?;
    let failed =
        |error: io::Error| super::io_text(&format!("Couldn’t delete {}", short(path)), &error);
    let metadata = fs::symlink_metadata(path).map_err(failed)?;
    if metadata.is_dir() {
        if holds_mount(path) {
            return Err(format!(
                "{} contains a mounted drive. Unmount it first.",
                short(path)
            ));
        }
        // Takes links away as links and never goes through them.
        remove_partial(path).map_err(failed)?;
    } else {
        fs::remove_file(path).map_err(failed)?;
    }
    let _ = fs::remove_file(can.record(&name));
    Ok(())
}

/// Removes records whose item is gone. A program that moves something here
/// writes the record first, so a new one is left alone.
fn forget_records(can: &Can) {
    const NEW: Duration = Duration::from_secs(60);
    if !can.sound() || !real_folder(&can.info()) {
        return;
    }
    for record in fs::read_dir(can.info()).into_iter().flatten().flatten() {
        let name = record.file_name();
        let Some(item) = name.as_bytes().strip_suffix(TRASH_RECORD.as_bytes()) else {
            continue;
        };
        let old = record
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > NEW));
        if !old {
            continue;
        }
        let item = can.files().join(OsStr::from_bytes(item));
        if fs::symlink_metadata(item).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            let _ = fs::remove_file(record.path());
        }
    }
}

#[cfg(test)]
#[path = "trash_tests.rs"]
mod tests;
