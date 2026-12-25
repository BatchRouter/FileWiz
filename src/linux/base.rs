//! Linux basics shared by the app and desktop hosts.
use std::path::PathBuf;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// The X11 window ID, or 0 when the window lives on Wayland.
pub fn hwnd(frame: &impl HasWindowHandle) -> isize {
    match frame.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xlib(handle)) => handle.window as isize,
        Ok(RawWindowHandle::Xcb(handle)) => handle.window.get() as isize,
        _ => 0,
    }
}

/// Scaling comes from the display server.
pub fn init_dpi() {}

/// A name as text. The UI font has no replacement character, so bytes that are
/// not UTF-8 show as "?".
pub(crate) fn shown(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().replace('\u{fffd}', "?")
}

pub(crate) fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub(crate) fn home() -> Option<PathBuf> {
    absolute("HOME")
}

/// Whether a program is not there to be started. When PATH has a folder that is
/// closed to the user, Linux reports a missing one as "permission denied".
pub(crate) fn not_installed(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{NotFound, PermissionDenied};
    matches!(error.kind(), NotFound | PermissionDenied)
}

/// An XDG base folder, or its default below the home folder.
pub(crate) fn xdg(name: &str, fallback: &str) -> Option<PathBuf> {
    absolute(name).or_else(|| home().map(|home| home.join(fallback)))
}

/// Seconds since 1970 in the user's time zone.
pub(crate) fn local_time(seconds: i64) -> Option<libc::tm> {
    let time = seconds as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    (!unsafe { libc::localtime_r(&time, &mut local) }.is_null()).then_some(local)
}

pub(crate) fn date_label(seconds: i64) -> String {
    local_time(seconds).map_or_else(
        || "—".into(),
        |time| {
            format!(
                "{:04}-{:02}-{:02}  {:02}:{:02}",
                time.tm_year + 1900,
                time.tm_mon + 1,
                time.tm_mday,
                time.tm_hour,
                time.tm_min
            )
        },
    )
}

/// The log stays in the user's own state folder, not in the shared /tmp.
pub(crate) fn log(message: &str) {
    use std::io::Write;
    let Some(folder) = xdg("XDG_STATE_HOME", ".local/state") else {
        return;
    };
    let _ = std::fs::create_dir_all(&folder);
    let time = local_time(unsafe { libc::time(std::ptr::null_mut()) } as i64);
    if let Some(time) = time
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("FileWiz.log"))
    {
        let _ = writeln!(
            file,
            "{:02}:{:02}:{:02}  [{}] {message}",
            time.tm_hour,
            time.tm_min,
            time.tm_sec,
            std::process::id()
        );
    }
}

/// The kernel writes spaces and similar in mount points as `\040`.
pub(crate) fn unescape(field: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(field.len());
    let mut index = 0;
    while index < field.len() {
        let octal = field
            .get(index + 1..index + 4)
            .filter(|_| field[index] == b'\\')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        result.push(octal.unwrap_or(field[index]));
        index += if octal.is_some() { 4 } else { 1 };
    }
    result
}
