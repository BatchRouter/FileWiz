use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{copy_nonoverlapping, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{E_ABORT, E_FAIL, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_CANCELLED, COPYENGINE_E_USER_CANCELLED, COPYENGINE_S_USER_IGNORED,
    FILEOPERATION_FLAGS, FOF_NO_CONNECTED_ELEMENTS, FOF_NOERRORUI, FOF_NORECURSEREPARSE,
    FOF_RENAMEONCOLLISION, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE, FOFX_PRESERVEFILEEXTENSIONS,
    FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
    IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, SHOP_FILEPATH,
    SHObjectProperties, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, Ref, implement};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, GetDriveTypeW,
    MoveFileExW, SetFileAttributesW,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows_sys::Win32::UI::Shell::{DROPFILES, DragQueryFileW};
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::Progress;
use crate::copying::{self, STOPPED};

const MAX_CLIPBOARD_ITEMS: usize = 16_384;
const MAX_CLIPBOARD_BYTES: usize = 32 * 1024 * 1024;
const MAX_PATH_UNITS: usize = 32_767;
const DRIVE_FIXED: u32 = 3;
const PARTIAL: &str = ".filewiz-partial-";
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const BASE_FLAGS: FILEOPERATION_FLAGS = FILEOPERATION_FLAGS(
    FOFX_ADDUNDORECORD.0 | FOF_NORECURSEREPARSE.0 | FOF_NO_CONNECTED_ELEMENTS.0,
);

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
    Properties {
        path: PathBuf,
    },
}

/// Run on a worker thread. Supply the FileWiz window handle for native dialogs
/// and clipboard ownership. The UI confirms recycling before submitting it.
pub fn perform(owner: isize, operation: Operation) -> Result<String, String> {
    perform_with(owner, operation, &Progress::default())
}

/// Like [`perform`]. `progress` follows a copy and can stop it. What Windows
/// copies itself has a window of its own.
pub fn perform_with(
    owner: isize,
    operation: Operation,
    progress: &Progress,
) -> Result<String, String> {
    let owner = HWND(owner as _);
    if let Operation::Clipboard { paths, cut } = operation {
        return put_on_clipboard(owner, paths, cut);
    }

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
        .ok()
        .map_err(|error| error_text(&error))?;
    let _apartment = Apartment;

    match operation {
        Operation::NewFolder { parent, name } => {
            validate_name(&name)?;
            require_directory(&parent)?;
            let folder = shell_item(&parent)?;
            let name = wide(&name);
            shell_operation(owner, BASE_FLAGS, false, |operation| unsafe {
                operation.NewItem(
                    &folder,
                    FILE_ATTRIBUTE_DIRECTORY,
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    None,
                )
            })?;
            Ok("Folder created.".to_owned())
        }
        Operation::Rename { path, name } => {
            validate_name(&name)?;
            require_item(&path)?;
            if path.file_name().is_some_and(|old| old == name.as_str()) {
                return Ok("Name unchanged.".to_owned());
            }
            let item = shell_item(&path)?;
            let name = wide(&name);
            shell_operation(owner, BASE_FLAGS, false, |operation| unsafe {
                operation.RenameItem(&item, PCWSTR(name.as_ptr()), None)
            })?;
            Ok("Item renamed.".to_owned())
        }
        Operation::Paste { destination } => {
            let items = read_clipboard(owner)?;
            transfer(owner, &destination, items, progress)
        }
        Operation::Transfer {
            paths,
            destination,
            cut,
        } => transfer(
            owner,
            &destination,
            FileClipboard {
                paths,
                cut,
                sequence: 0,
            },
            progress,
        ),
        Operation::Recycle { paths } => recycle(owner, paths),
        Operation::Properties { path } => {
            validate_path(&path)?;
            fs::symlink_metadata(&path)
                .map_err(|error| io_text("Couldn’t open properties", &error))?;
            let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            if unsafe {
                SHObjectProperties(
                    Some(owner),
                    SHOP_FILEPATH,
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                )
            }
            .as_bool()
            {
                Ok("Properties opened.".to_owned())
            } else {
                Err("Windows could not open properties for this item.".to_owned())
            }
        }
        Operation::Clipboard { .. } => unreachable!(),
    }
}

/// Renames only if nothing has the new name.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (old, new) = (wide(from), wide(to));
    // Without the flag to replace, a taken name is an error.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn shell_item(path: &Path) -> Result<IShellItem, String> {
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) }
        .map_err(|error| error_text(&error))
}

fn shell_operation(
    owner: HWND,
    flags: FILEOPERATION_FLAGS,
    recycle: bool,
    queue: impl FnOnce(&IFileOperation) -> windows::core::Result<()>,
) -> Result<(), String> {
    let state = Arc::new(OperationStatus::default());
    let sink: IFileOperationProgressSink = ProgressSink {
        state: state.clone(),
        recycle,
    }
    .into();
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| error_text(&error))?;
    let (result, aborted) = unsafe {
        if !owner.0.is_null() {
            operation
                .SetOwnerWindow(owner)
                .map_err(|error| error_text(&error))?;
        }
        operation
            .SetOperationFlags(flags)
            .map_err(|error| error_text(&error))?;
        let subscription = operation
            .Advise(&sink)
            .map_err(|error| error_text(&error))?;
        let result = queue(&operation).and_then(|_| operation.PerformOperations());
        let aborted = operation
            .GetAnyOperationsAborted()
            .map(|value| value.as_bool());
        let _ = operation.Unadvise(subscription);
        (result, aborted)
    };

    if state.recycle_refused.load(Ordering::Relaxed) {
        return Err("Windows could not recycle one or more items.".to_owned());
    }
    let code = HRESULT(state.failure.load(Ordering::Relaxed));
    if code.is_err() {
        return Err(error_text(&windows::core::Error::from_hresult(code)));
    }
    result.map_err(|error| error_text(&error))?;
    if aborted.map_err(|error| error_text(&error))? || state.skipped.load(Ordering::Relaxed) {
        return Err(
            "The operation was incomplete. Some items may already have changed.".to_owned(),
        );
    }
    Ok(())
}

fn recycle(owner: HWND, paths: Vec<PathBuf>) -> Result<String, String> {
    let paths = unique_items(paths)?;
    let mut items = Vec::with_capacity(paths.len());
    for path in &paths {
        let metadata = require_item(path)?;
        let parent = path.parent().ok_or("Select a file or folder to recycle.")?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !is_fixed_local(parent)
        {
            return Err(
                "Recycling is available for files and folders on local fixed drives.".to_owned(),
            );
        }
        items.push(shell_item(path)?);
    }

    let flags = BASE_FLAGS | FOFX_RECYCLEONDELETE | FOF_NOERRORUI | FOFX_EARLYFAILURE;
    shell_operation(owner, flags, true, |operation| {
        for item in &items {
            unsafe { operation.DeleteItem(item, None)? };
        }
        Ok(())
    })?;
    Ok(item_status(items.len(), "Moved", "to the Recycle Bin"))
}

fn is_fixed_local(path: &Path) -> bool {
    let Ok(actual) = fs::canonicalize(path) else {
        return false;
    };
    let Some(Component::Prefix(prefix)) = actual.components().next() else {
        return false;
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return false;
    };
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

fn transfer(
    owner: HWND,
    destination: &Path,
    clipboard: FileClipboard,
    progress: &Progress,
) -> Result<String, String> {
    require_directory(destination)?;
    let paths = unique_items(clipboard.paths)?;
    let actual_destination = fs::canonicalize(destination)
        .map_err(|error| io_text("Couldn’t open the destination", &error))?;
    let folder = shell_item(destination)?;
    let mut items = Vec::with_capacity(paths.len());
    let mut all_from_destination = true;
    for path in &paths {
        let metadata = require_item(path)?;
        if metadata.is_dir() {
            let source = fs::canonicalize(path)
                .map_err(|error| io_text("Couldn’t open the source", &error))?;
            if actual_destination.starts_with(&source) {
                return Err(
                    "A folder cannot be pasted into itself or one of its subfolders.".to_owned(),
                );
            }
        }
        let same_folder = path
            .parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .is_some_and(|parent| parent == actual_destination);
        all_from_destination &= same_folder;
        if !clipboard.cut || !same_folder {
            items.push(shell_item(path)?);
        }
    }
    if items.is_empty() {
        return Ok("The items are already in this folder.".to_owned());
    }
    let mut done = 0;
    if !clipboard.cut {
        progress.begin(&paths, destination, false);
        let copied = copy_plain(&paths, destination, progress);
        progress.finish();
        done = copied?;
        if done == items.len() {
            return Ok(item_status(items.len(), "Copied", "here"));
        }
    }

    // A collision or unsupported item may send the rest to Windows. A
    // stopped CopyWiz job must never start that separate operation.
    if !clipboard.cut && progress.stopping() {
        return Err(STOPPED.to_owned());
    }
    let flags = if !clipboard.cut && all_from_destination {
        BASE_FLAGS | FOF_RENAMEONCOLLISION | FOFX_PRESERVEFILEEXTENSIONS
    } else {
        BASE_FLAGS
    };
    shell_operation(owner, flags, false, |operation| {
        for item in &items[done..] {
            unsafe {
                if clipboard.cut {
                    operation.MoveItem(item, &folder, PCWSTR::null(), None)?;
                } else {
                    operation.CopyItem(item, &folder, PCWSTR::null(), None)?;
                }
            }
        }
        Ok(())
    })?;
    if clipboard.cut {
        if clipboard.sequence != 0 {
            clear_consumed_cut(owner, clipboard.sequence);
        }
        Ok(item_status(items.len(), "Moved", "here"))
    } else {
        Ok(item_status(items.len(), "Copied", "here"))
    }
}

/// Copies plain files and folders with CopyWiz and returns how many of `paths`
/// are done. Windows does the rest: it asks about names that are taken and files
/// that are in use, can get administrator rights and knows every kind of link.
fn copy_plain(paths: &[PathBuf], destination: &Path, progress: &Progress) -> Result<usize, String> {
    let mut names = HashSet::new();
    let mut targets = Vec::with_capacity(paths.len());
    for path in paths {
        if progress.stopping() {
            return Err(STOPPED.to_owned());
        }
        let name = path.file_name().unwrap_or_default();
        let target = destination.join(name);
        let free = names.insert(name.to_string_lossy().to_lowercase());
        if !free || fs::symlink_metadata(&target).is_ok() {
            return Ok(0);
        }
        targets.push(target);
    }
    let mut found = Found::default();
    for path in paths {
        let plain = found.look(path, progress);
        if progress.stopping() {
            return Err(STOPPED.to_owned());
        }
        if !plain {
            return Ok(0);
        }
    }
    progress.expect(found.files, found.bytes);
    for (done, (path, target)) in paths.iter().zip(&targets).enumerate() {
        if !copy_item(path, target, &found, progress)? {
            return Ok(done);
        }
    }
    Ok(paths.len())
}

/// Copies into a partial folder of its own first. Until the copy is complete
/// nobody else works in it, so a stopped or failed one can be deleted. `false`
/// leaves the item to Windows.
fn copy_item(
    path: &Path,
    target: &Path,
    found: &Found,
    progress: &Progress,
) -> Result<bool, String> {
    let Ok(staging) = partial_folder(target) else {
        return Ok(false);
    };
    let item = staging.join("item");
    let copied = copying::copy(path, &item, false, progress).is_ok();
    if copied {
        for (folder, attributes) in &found.folders {
            if let Ok(inner) = folder.strip_prefix(path) {
                set_attributes(&item.join(inner), *attributes);
            }
        }
    }
    let placed = copied && place(&item, target, progress).is_ok();
    let removed = remove_partial(&staging);
    if placed {
        return Ok(true);
    }
    if let Err(error) = removed {
        let left = format!("A partial copy is left in {}", staging.display());
        return Err(io_text(&left, &error));
    }
    if progress.stopping() {
        return Err(STOPPED.to_owned());
    }
    Ok(false)
}

/// Makes a hidden folder beside `target`.
fn partial_folder(target: &Path) -> io::Result<PathBuf> {
    loop {
        let folder = target.with_file_name(format!(
            "{PARTIAL}{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&folder) {
            // Left behind by a crash of a process that had the same number.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
            Ok(()) => {
                set_attributes(&folder, FILE_ATTRIBUTE_HIDDEN);
                return Ok(folder);
            }
        }
    }
}

/// Renames only if nothing has the new name, unlike `fs::rename`.
fn place(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    let (from, to) = (long_path(from), long_path(to));
    patiently(|| {
        // The user can stop while waiting for a sharing violation to clear.
        if progress.stopping() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, STOPPED));
        }
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

/// Removes a partial copy that this process made.
fn remove_partial(staging: &Path) -> io::Result<()> {
    // Some drives do not delete read-only items.
    fn open_up(folder: &Path) {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            set_attributes(&path, FILE_ATTRIBUTE_NORMAL);
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open_up(&path);
            }
        }
    }
    patiently(|| {
        fs::remove_dir_all(staging).or_else(|_| {
            open_up(staging);
            fs::remove_dir_all(staging)
        })
    })
}

/// Tries again for about three seconds, because a virus scanner or the search
/// index can hold on to a new file for a moment.
fn patiently(work: impl Fn() -> io::Result<()>) -> io::Result<()> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const DIR_NOT_EMPTY: i32 = 145;
    let mut wait = Duration::from_millis(25);
    loop {
        match work() {
            Err(error)
                if wait < Duration::from_secs(3)
                    && matches!(
                        error.raw_os_error(),
                        Some(ACCESS_DENIED | SHARING_VIOLATION | DIR_NOT_EMPTY)
                    ) =>
            {
                thread::sleep(wait);
                wait *= 2;
            }
            result => return result,
        }
    }
}

/// Best effort: the item itself is there, so this is not worth an error.
fn set_attributes(path: &Path, attributes: u32) {
    unsafe { SetFileAttributesW(long_path(path).as_ptr(), attributes) };
}

/// An absolute path for the Windows functions, which otherwise stop at 260
/// characters.
fn long_path(path: &Path) -> Vec<u16> {
    let path: PathBuf = path.components().collect();
    let (start, skip) = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => (r"\\?\", 0),
            Prefix::UNC(..) => (r"\\?\UNC\", 2),
            _ => ("", 0),
        },
        _ => ("", 0),
    };
    let (slash, backslash) = (u16::from(b'/'), u16::from(b'\\'));
    let rest = path.as_os_str().encode_wide().skip(skip);
    start
        .encode_utf16()
        .chain(rest.map(|unit| if unit == slash { backslash } else { unit }))
        .chain([0])
        .collect()
}

/// What there is to copy.
#[derive(Default)]
struct Found {
    files: u64,
    bytes: u64,
    /// Hidden and system folders, and folders with an icon of their own.
    folders: Vec<(PathBuf, u32)>,
}

impl Found {
    /// Counts everything in `path`. `false` when there are links in it or when
    /// not all of it can be read. A stop ends it early.
    fn look(&mut self, path: &Path, progress: &Progress) -> bool {
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return false;
        };
        let mut open = vec![(path.to_owned(), metadata)];
        while let Some((path, metadata)) = open.pop() {
            if progress.stopping() {
                return false;
            }
            let attributes = metadata.file_attributes();
            if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
            if !metadata.is_dir() {
                self.files += 1;
                self.bytes += metadata.len();
                continue;
            }
            let Ok(entries) = fs::read_dir(&path) else {
                return false;
            };
            for entry in entries {
                let Ok(entry) = entry else { return false };
                // This does not follow links.
                let Ok(metadata) = entry.metadata() else {
                    return false;
                };
                open.push((entry.path(), metadata));
            }
            let special = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_READONLY;
            if attributes & special != 0 {
                self.folders.push((path, attributes & special));
            }
        }
        true
    }
}

fn item_status(count: usize, verb: &str, suffix: &str) -> String {
    let noun = if count == 1 { "item" } else { "items" };
    format!("{verb} {count} {noun} {suffix}.")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn require_item(path: &Path) -> Result<fs::Metadata, String> {
    validate_path(path)?;
    if path.file_name().is_none() {
        return Err("Select a file or folder inside the drive.".to_owned());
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
    if paths.len() > MAX_CLIPBOARD_ITEMS {
        return Err("Select fewer items for this operation.".to_owned());
    }
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(paths.len());
    for path in paths {
        validate_path(&path)?;
        if seen.insert(path.clone()) {
            result.push(path);
        }
    }
    Ok(result)
}

pub(crate) fn validate_path(path: &Path) -> Result<(), String> {
    let mut components = path.components();
    let prefix = match components.next() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => return Err("An absolute Windows file path is required.".to_owned()),
    };
    if !matches!(
        prefix,
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _)
    ) || components.next() != Some(Component::RootDir)
    {
        return Err("An absolute Windows file path is required.".to_owned());
    }
    if path.as_os_str().encode_wide().count() > MAX_PATH_UNITS
        || path.as_os_str().encode_wide().any(|unit| unit == 0)
    {
        return Err("This Windows file path is invalid or too long.".to_owned());
    }
    if let Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) = prefix
        && (server.is_empty()
            || share.is_empty()
            || [server, share].iter().any(|part| {
                let part = part.to_string_lossy();
                part == "." || part == ".." || part.encode_utf16().any(invalid_name_unit)
            }))
    {
        return Err("This network file path is invalid.".to_owned());
    }
    for component in components {
        let Component::Normal(name) = component else {
            return Err("This path contains a relative component.".to_owned());
        };
        validate_name(&name.to_string_lossy())?;
    }
    Ok(())
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.encode_utf16().count() > 255
        || name.encode_utf16().any(invalid_name_unit)
    {
        return Err("Enter a valid Windows file or folder name.".to_owned());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let numbered_device = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    if numbered_device
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
    {
        return Err("Windows reserves that name for a device.".to_owned());
    }
    Ok(())
}

fn invalid_name_unit(unit: u16) -> bool {
    unit < 32 || (unit <= 127 && b"<>:\"/\\|?*".contains(&(unit as u8)))
}

fn io_text(context: &str, error: &std::io::Error) -> String {
    format!("{context}. {error}")
}

fn error_text(error: &windows::core::Error) -> String {
    if matches!(
        error.code(),
        E_ABORT | COPYENGINE_E_CANCELLED | COPYENGINE_E_USER_CANCELLED
    ) {
        return "The operation was canceled. Some items may already have changed.".to_owned();
    }
    let message = error.message();
    if message.trim().is_empty() {
        format!(
            "Windows could not complete the file operation ({:#010x}).",
            error.code().0 as u32
        )
    } else {
        message.trim().to_owned()
    }
}

#[derive(Default)]
struct OperationStatus {
    failure: AtomicI32,
    skipped: AtomicBool,
    recycle_refused: AtomicBool,
}

impl OperationStatus {
    fn record(&self, code: HRESULT) -> windows::core::Result<()> {
        if code == COPYENGINE_S_USER_IGNORED {
            self.skipped.store(true, Ordering::Relaxed);
        } else if code.is_err() {
            let _ = self
                .failure
                .compare_exchange(0, code.0, Ordering::Relaxed, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[implement(IFileOperationProgressSink)]
struct ProgressSink {
    state: Arc<OperationStatus>,
    recycle: bool,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for ProgressSink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, result: HRESULT) -> windows::core::Result<()> {
        self.state.record(result)
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.state.record(result)
    }

    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.state.record(result)
    }

    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        result: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.state.record(result)
    }

    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> windows::core::Result<()> {
        // Shell leaves this flag unset when the item would be deleted directly.
        if self.recycle && flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.state.recycle_refused.store(true, Ordering::Relaxed);
            return Err(windows::core::Error::from_hresult(E_ABORT));
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        recycled: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        if self.recycle
            && result.is_ok()
            && result != COPYENGINE_S_USER_IGNORED
            && recycled.is_null()
        {
            self.state.recycle_refused.store(true, Ordering::Relaxed);
            return Err(windows::core::Error::from_hresult(E_FAIL));
        }
        self.state.record(result)
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        result: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.state.record(result)
    }

    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Clipboard;

impl Clipboard {
    fn open(owner: HWND) -> Result<Self, String> {
        for attempt in 0..6 {
            if unsafe { OpenClipboard(owner.0) } != 0 {
                return Ok(Self);
            }
            if attempt < 5 {
                thread::sleep(Duration::from_millis(12));
            }
        }
        Err("The clipboard is busy. Try again.".to_owned())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

pub(crate) struct GlobalBlock(pub(crate) HGLOBAL);

impl GlobalBlock {
    fn allocate(bytes: usize) -> Result<Self, String> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
        if handle.is_null() {
            Err("Windows could not allocate clipboard memory.".to_owned())
        } else {
            Ok(Self(handle))
        }
    }

    fn publish(mut self, format: u32) -> Result<(), String> {
        if unsafe { SetClipboardData(format, self.0) }.is_null() {
            return Err("Windows could not set the clipboard data.".to_owned());
        }
        self.0 = null_mut();
        Ok(())
    }
}

impl Drop for GlobalBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { GlobalFree(self.0) };
        }
    }
}

struct LockedGlobal {
    handle: HGLOBAL,
    data: *mut u8,
}

impl LockedGlobal {
    fn open(handle: HGLOBAL) -> Result<Self, String> {
        let data = unsafe { GlobalLock(handle) }.cast::<u8>();
        if data.is_null() {
            Err("Windows could not access the clipboard data.".to_owned())
        } else {
            Ok(Self { handle, data })
        }
    }
}

impl Drop for LockedGlobal {
    fn drop(&mut self) {
        unsafe { GlobalUnlock(self.handle) };
    }
}

fn preferred_drop_effect() -> Result<u32, String> {
    let name = wide("Preferred DropEffect");
    let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if format == 0 {
        Err("Windows could not identify the file clipboard format.".to_owned())
    } else {
        Ok(format)
    }
}

/// Build a CF_HDROP payload without opening the clipboard or querying the filesystem.
pub(crate) fn file_drop_block(paths: &[PathBuf]) -> Result<GlobalBlock, String> {
    if paths.is_empty() || paths.len() > MAX_CLIPBOARD_ITEMS {
        return Err(format!("Select between 1 and {MAX_CLIPBOARD_ITEMS} items."));
    }
    let mut list = Vec::<u16>::new();
    for path in paths {
        validate_path(path)?;
        if path.file_name().is_none() {
            return Err("Select a file or folder inside the drive.".to_owned());
        }
        list.extend(path.as_os_str().encode_wide());
        list.push(0);
        if size_of::<DROPFILES>() + (list.len() + 1) * size_of::<u16>() > MAX_CLIPBOARD_BYTES {
            return Err("These paths are too large to transfer.".to_owned());
        }
    }
    list.push(0);
    let files = GlobalBlock::allocate(size_of::<DROPFILES>() + list.len() * size_of::<u16>())?;
    {
        let memory = LockedGlobal::open(files.0)?;
        let header = DROPFILES {
            pFiles: size_of::<DROPFILES>() as u32,
            pt: Default::default(),
            fNC: 0,
            fWide: 1,
        };
        unsafe {
            memory.data.cast::<DROPFILES>().write_unaligned(header);
            copy_nonoverlapping(
                list.as_ptr(),
                memory.data.add(size_of::<DROPFILES>()).cast::<u16>(),
                list.len(),
            );
        }
    }
    Ok(files)
}

fn put_on_clipboard(owner: HWND, paths: Vec<PathBuf>, cut: bool) -> Result<String, String> {
    if owner.0.is_null() || unsafe { IsWindow(owner.0) } == 0 {
        return Err("The FileWiz window is unavailable for clipboard access.".to_owned());
    }
    let paths = unique_items(paths)?;
    for path in &paths {
        require_item(path)?;
    }
    let files = file_drop_block(&paths)?;
    let effect = GlobalBlock::allocate(size_of::<u32>())?;
    {
        let memory = LockedGlobal::open(effect.0)?;
        let flag = if cut {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_COPY
        };
        unsafe { memory.data.cast::<u32>().write_unaligned(flag) };
    }
    let format = preferred_drop_effect()?;
    let _clipboard = Clipboard::open(owner)?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err("Windows could not clear the clipboard.".to_owned());
    }
    effect.publish(format)?;
    files.publish(u32::from(CF_HDROP))?;
    Ok(item_status(
        paths.len(),
        if cut { "Cut" } else { "Copied" },
        "to the clipboard",
    ))
}

struct FileClipboard {
    paths: Vec<PathBuf>,
    cut: bool,
    sequence: u32,
}

fn read_clipboard(owner: HWND) -> Result<FileClipboard, String> {
    let _clipboard = Clipboard::open(owner)?;
    let drop = unsafe { GetClipboardData(u32::from(CF_HDROP)) };
    if drop.is_null() {
        return Err("The clipboard does not contain files or folders.".to_owned());
    }
    {
        let size = unsafe { GlobalSize(drop) };
        if !(size_of::<DROPFILES>()..=MAX_CLIPBOARD_BYTES).contains(&size) {
            return Err("The file clipboard data is invalid or too large.".to_owned());
        }
        let locked = LockedGlobal::open(drop)?;
        let bytes = unsafe { std::slice::from_raw_parts(locked.data, size) };
        if !valid_drop_block(bytes) {
            return Err("The file clipboard data is invalid.".to_owned());
        }
    }
    let count = unsafe { DragQueryFileW(drop, u32::MAX, null_mut(), 0) };
    if count == 0 || count as usize > MAX_CLIPBOARD_ITEMS {
        return Err("The file clipboard is empty or contains too many items.".to_owned());
    }
    let mut paths = Vec::with_capacity(count as usize);
    for index in 0..count {
        let length = unsafe { DragQueryFileW(drop, index, null_mut(), 0) };
        if length == 0 || length as usize > MAX_PATH_UNITS {
            return Err("The file clipboard contains an invalid path.".to_owned());
        }
        let mut path = vec![0u16; length as usize + 1];
        let copied = unsafe { DragQueryFileW(drop, index, path.as_mut_ptr(), path.len() as u32) };
        if copied != length {
            return Err("Windows could not read a clipboard file path.".to_owned());
        }
        paths.push(PathBuf::from(OsString::from_wide(&path[..copied as usize])));
    }
    let cut = preferred_drop_effect().ok().is_some_and(|format| {
        let handle = unsafe { GetClipboardData(format) };
        if handle.is_null() || unsafe { GlobalSize(handle) } < size_of::<u32>() {
            return false;
        }
        LockedGlobal::open(handle)
            .ok()
            .is_some_and(|locked| unsafe {
                locked.data.cast::<u32>().read_unaligned() == DROPEFFECT_MOVE
            })
    });
    let sequence = unsafe { GetClipboardSequenceNumber() };
    Ok(FileClipboard {
        paths,
        cut,
        sequence,
    })
}

fn valid_drop_block(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..size_of::<DROPFILES>()) else {
        return false;
    };
    let offset = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let wide = header[16..20] != [0; 4];
    if offset < header.len() || (wide && !offset.is_multiple_of(2)) {
        return false;
    }
    let Some(paths) = bytes.get(offset..) else {
        return false;
    };
    if wide {
        let mut previous_zero = false;
        for unit in paths.as_chunks::<2>().0 {
            let zero = *unit == [0, 0];
            if zero && previous_zero {
                return true;
            }
            previous_zero = zero;
        }
        false
    } else {
        paths.windows(2).any(|units| units == [0, 0])
    }
}

fn clear_consumed_cut(owner: HWND, sequence: u32) {
    if sequence == 0 || owner.0.is_null() || unsafe { GetClipboardSequenceNumber() } != sequence {
        return;
    }
    if let Ok(_clipboard) = Clipboard::open(owner)
        && unsafe { GetClipboardSequenceNumber() } == sequence
    {
        unsafe { EmptyClipboard() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_names_must_be_single_non_device_components() {
        for invalid in [
            "",
            "..",
            "part/name",
            "part\\name",
            "file:stream",
            "NUL.txt",
            "CoM¹.log",
            "AUX .txt",
            "bad.",
            "bad ",
            "bad\0name",
        ] {
            assert!(validate_name(invalid).is_err(), "{invalid:?}");
        }
        for valid in [
            ".gitignore",
            "Comms Project",
            "COM10.txt",
            "Übersicht 2026.txt",
        ] {
            assert!(validate_name(valid).is_ok(), "{valid:?}");
        }
    }

    #[test]
    fn plain_copies_keep_streams_and_hidden_folders_and_replace_nothing() {
        let base = std::env::temp_dir().join(format!("filewiz-plain-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        let hidden = from.join("hidden");
        fs::create_dir_all(&hidden).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(hidden.join("inner.txt"), "inner").unwrap();
        let single = base.join("single.txt");
        fs::write(&single, "single").unwrap();
        fs::write(base.join("single.txt:mark"), "from the internet").unwrap();
        fs::write(from.join("locked.txt"), "locked").unwrap();
        set_attributes(&from.join("locked.txt"), FILE_ATTRIBUTE_READONLY);
        set_attributes(&hidden, FILE_ATTRIBUTE_HIDDEN);
        set_attributes(&from, FILE_ATTRIBUTE_READONLY);

        let paths = [from.clone(), single.clone()];
        assert_eq!(copy_plain(&paths, &to, &Progress::default()), Ok(2));
        assert_eq!(
            fs::read(to.join("from/hidden/inner.txt")).unwrap(),
            b"inner"
        );
        assert_eq!(
            fs::read(to.join("single.txt:mark")).unwrap(),
            b"from the internet"
        );
        let attributes = |path: &Path| fs::metadata(path).unwrap().file_attributes();
        assert_ne!(
            attributes(&to.join("from/hidden")) & FILE_ATTRIBUTE_HIDDEN,
            0
        );
        for locked in ["from", "from/locked.txt"] {
            assert_ne!(attributes(&to.join(locked)) & FILE_ATTRIBUTE_READONLY, 0);
        }
        assert_eq!(attributes(&to.join("from")) & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_eq!(names(&to), ["from", "single.txt"]);

        // Names that are taken are a question for the person.
        fs::write(to.join("single.txt"), "changed").unwrap();
        remove_partial(&to.join("from")).unwrap();
        assert_eq!(copy_plain(&paths, &to, &Progress::default()), Ok(0));
        assert_eq!(fs::read(to.join("single.txt")).unwrap(), b"changed");
        assert!(!to.join("from").exists());

        let stopped = Progress::default();
        stopped.stop();
        let mut found = Found::default();
        assert!(!found.look(&from, &stopped) && found.files == 0);
        assert_eq!(copy_plain(&[from], &to, &stopped), Err(STOPPED.to_owned()));
        assert_eq!(names(&to), ["single.txt"]);
        remove_partial(&base).unwrap();
    }

    fn names(folder: &Path) -> Vec<OsString> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        names
    }

    /// Lets a copy begin, puts something where it will go, and stops it or
    /// lets it finish.
    fn meanwhile(
        paths: &[PathBuf],
        to: &Path,
        change: impl FnOnce(),
        stop: bool,
    ) -> Result<usize, String> {
        let progress = Progress::default();
        progress.pause();
        thread::scope(|scope| {
            let copy = scope.spawn(|| copy_plain(paths, to, &progress));
            for _ in 0..500 {
                if copy.is_finished() || !names(to).is_empty() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            change();
            if stop {
                progress.stop();
            } else {
                progress.resume();
            }
            copy.join().unwrap()
        })
    }

    #[test]
    fn what_appears_during_a_copy_is_neither_deleted_nor_replaced() {
        let base = std::env::temp_dir().join(format!("filewiz-meanwhile-{}", std::process::id()));
        let (from, single) = (base.join("from"), base.join("single.txt"));
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("a.txt"), "copy").unwrap();
        fs::write(&single, "copy").unwrap();
        for stop in [true, false] {
            let to = base.join(format!("folder-{stop}"));
            fs::create_dir(&to).unwrap();
            let mine = to.join("from").join("mine.txt");
            let result = meanwhile(
                std::slice::from_ref(&from),
                &to,
                || {
                    fs::create_dir_all(to.join("from")).unwrap();
                    fs::write(&mine, "mine").unwrap();
                },
                stop,
            );
            // Without a stop the name is a question for the person.
            let expected = if stop { Err(STOPPED.to_owned()) } else { Ok(0) };
            assert_eq!(result, expected);
            assert_eq!(fs::read(&mine).unwrap(), b"mine");
            assert_eq!(names(&to), ["from"]);
            assert_eq!(names(&to.join("from")), ["mine.txt"]);

            let to = base.join(format!("file-{stop}"));
            fs::create_dir(&to).unwrap();
            let mine = to.join("single.txt");
            let result = meanwhile(
                std::slice::from_ref(&single),
                &to,
                || fs::write(&mine, "mine").unwrap(),
                stop,
            );
            assert_eq!(result, expected);
            assert_eq!(fs::read(&mine).unwrap(), b"mine");
            assert_eq!(names(&to), ["single.txt"]);
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn stopped_copy_neither_falls_back_on_collision_nor_places_a_staged_item() {
        let base = std::env::temp_dir().join(format!("filewiz-stopped-{}", std::process::id()));
        let folder = base.join("destination");
        fs::create_dir_all(&folder).unwrap();
        let source = base.join("file.txt");
        let taken = folder.join("file.txt");
        let target = folder.join("free.txt");
        fs::write(&source, "staged").unwrap();
        fs::write(&taken, "existing").unwrap();
        let progress = Progress::default();
        progress.stop();
        assert_eq!(
            copy_plain(std::slice::from_ref(&source), &folder, &progress),
            Err(STOPPED.to_owned())
        );
        assert_eq!(
            place(&source, &target, &progress).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(names(&folder), ["file.txt"]);
        assert_eq!(fs::read(&source).unwrap(), b"staged");
        assert_eq!(fs::read(&taken).unwrap(), b"existing");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn placing_waits_for_a_file_in_use_and_takes_long_paths() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!("filewiz-place-{}", std::process::id()));
        let deep = base.join("d".repeat(150)).join("e".repeat(150));
        fs::create_dir_all(&deep).unwrap();
        let (from, to) = (base.join("item"), deep.join("placed.txt"));
        fs::write(&from, "new").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&from)
            .unwrap();
        let scanner = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        place(&from, &to, &Progress::default()).unwrap();
        scanner.join().unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");

        fs::write(&from, "other").unwrap();
        let taken = place(&from, &to, &Progress::default()).unwrap_err();
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(fs::read(&from).unwrap(), b"other");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn long_paths_keep_their_place() {
        let long = |path| String::from_utf16(&long_path(Path::new(path))).unwrap();
        assert_eq!(long(r"C:\a/b\"), "\\\\?\\C:\\a\\b\0");
        assert_eq!(long(r"\\server\share\a"), "\\\\?\\UNC\\server\\share\\a\0");
        assert_eq!(long(r"\\?\C:\a"), "\\\\?\\C:\\a\0");
    }

    #[test]
    fn paths_reject_device_relative_and_stream_names() {
        for invalid in [
            r"C:relative.txt",
            r"..\relative.txt",
            r"C:\safe\..\outside",
            r"\\.\PhysicalDrive0",
            r"C:\file:stream",
        ] {
            assert!(validate_path(Path::new(invalid)).is_err(), "{invalid}");
        }
        for valid in [
            r"C:\",
            r"C:\folder\item",
            r"\\server\share\folder",
            r"\\?\C:\folder\document",
        ] {
            assert!(validate_path(Path::new(valid)).is_ok(), "{valid}");
        }
    }

    #[test]
    fn clipboard_drop_block_requires_a_bounded_aligned_terminator() {
        let mut bytes = vec![0; size_of::<DROPFILES>()];
        bytes[..4].copy_from_slice(&(size_of::<DROPFILES>() as u32).to_le_bytes());
        bytes[16] = 1;
        bytes.extend([b'X', 0, 0, 0]);
        assert!(!valid_drop_block(&bytes));
        bytes.extend([0, 0]);
        assert!(valid_drop_block(&bytes));
        bytes[0] += 1;
        assert!(!valid_drop_block(&bytes));
    }
}
