use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    GetDriveTypeW,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

const DRIVE_FIXED: u32 = 3;
const WAIT_MS: u32 = 200;

#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    changed: bool,
    stop: bool,
}

pub(super) struct Watcher(Arc<(Mutex<State>, Condvar)>);

impl Watcher {
    pub fn spawn(ctx: &egui::Context) -> std::io::Result<Self> {
        let worker = Self(Arc::new((Mutex::new(State::default()), Condvar::new())));
        let shared = worker.0.clone();
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("filewiz-watch".into())
            .spawn(move || {
                run(&shared, &ctx);
            })?;
        Ok(worker)
    }

    pub fn follow(&self, path: &Path) {
        let (state, wake) = &*self.0;
        if let Ok(mut state) = state.lock()
            && state.path.as_deref() != Some(path)
        {
            state.path = Some(path.to_path_buf());
            state.changed = false;
            wake.notify_one();
        }
    }

    pub fn take_change(&self) -> bool {
        let (state, _) = &*self.0;
        state
            .lock()
            .is_ok_and(|mut state| std::mem::take(&mut state.changed))
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let (state, wake) = &*self.0;
        if let Ok(mut state) = state.lock() {
            state.stop = true;
            wake.notify_one();
        }
    }
}

fn run(shared: &(Mutex<State>, Condvar), ctx: &egui::Context) {
    let (state, wake) = shared;
    let mut path = None;
    let mut notification = None;
    loop {
        let Ok(current) = state.lock() else { return };
        let Ok(current) = wake.wait_while(current, |current| {
            !current.stop && current.path == path && notification.is_none()
        }) else {
            return;
        };
        if current.stop {
            return;
        }
        let target = current.path.clone();
        drop(current);
        if target != path {
            notification = target
                .as_deref()
                .filter(|path| ordinary_local(path))
                .and_then(Notification::open);
            path = target;
        }
        let Some(handle) = &notification else {
            continue;
        };
        match unsafe { WaitForSingleObject(handle.0, WAIT_MS) } {
            WAIT_OBJECT_0 => {
                if unsafe { FindNextChangeNotification(handle.0) } == 0 {
                    notification = None;
                }
                // Coalesce bursts such as many file writes into one refresh request.
                thread::sleep(Duration::from_millis(u64::from(WAIT_MS)));
                if let Ok(mut current) = state.lock()
                    && current.path == path
                    && !current.changed
                {
                    current.changed = true;
                    drop(current);
                    ctx.request_repaint();
                }
            }
            WAIT_TIMEOUT => {}
            _ => notification = None,
        }
    }
}

struct Notification(HANDLE);

impl Notification {
    fn open(path: &Path) -> Option<Self> {
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return None;
        }
        wide.push(0);
        let handle = unsafe {
            FindFirstChangeNotificationW(
                wide.as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_ATTRIBUTES
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }
}

impl Drop for Notification {
    fn drop(&mut self) {
        unsafe { FindCloseChangeNotification(self.0) };
    }
}

fn drive_letter(path: &Path) -> Option<u8> {
    if !path.is_absolute() {
        return None;
    }
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter),
            _ => None,
        },
        _ => None,
    }
}

fn ordinary_local(path: &Path) -> bool {
    let Some(letter) = drive_letter(path) else {
        return false;
    };
    let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return false;
    }
    // Reject reparse points before traversing through them, including links onto a share.
    let ancestors: Vec<_> = path.ancestors().collect();
    ancestors.into_iter().rev().all(|directory| {
        directory.symlink_metadata().is_ok_and(|metadata| {
            metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("change.txt"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn creating_a_file_signals_the_local_folder() {
        let base = std::env::temp_dir();
        if !ordinary_local(&base) {
            return;
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = base.join(format!("filewiz-watch-{}-{stamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let handle = Notification::open(&fixture.0).unwrap();
        fs::File::create_new(fixture.0.join("change.txt")).unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(handle.0, 3_000) },
            WAIT_OBJECT_0
        );
    }

    #[test]
    fn only_absolute_drive_paths_are_candidates() {
        assert_eq!(drive_letter(Path::new(r"C:\folder")), Some(b'C'));
        assert_eq!(drive_letter(Path::new(r"\\?\D:\folder")), Some(b'D'));
        for path in [
            r"C:folder",
            r"\folder",
            r"\\server\share\folder",
            r"\\?\UNC\server\share\folder",
        ] {
            assert_eq!(drive_letter(Path::new(path)), None, "{path}");
        }
    }
}
