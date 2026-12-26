//! Watches the open folder with inotify.
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::file_ops::trash;

const WAIT_MS: i32 = 200;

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
            .spawn(move || run(&shared, &ctx))?;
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
    let mut notification: Option<Notification> = None;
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
            notification = target.as_deref().and_then(Notification::open);
            path = target;
        }
        let Some(watch) = &notification else {
            continue;
        };
        if watch.wait(WAIT_MS) {
            // Coalesce bursts such as many file writes into one refresh request.
            thread::sleep(Duration::from_millis(WAIT_MS as u64));
            watch.drain();
            if let Ok(mut current) = state.lock()
                && current.path == path
                && !current.changed
            {
                current.changed = true;
                drop(current);
                ctx.request_repaint();
            }
        }
    }
}

struct Notification(OwnedFd);

impl Notification {
    fn open(path: &Path) -> Option<Self> {
        // The list of the Trash is made from several folders.
        let folders = match trash::root() {
            Some(root) if root == path => trash::watched(),
            _ => vec![path.to_owned()],
        };
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        if fd < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mask = libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_CLOSE_WRITE
            | libc::IN_ATTRIB
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF
            | libc::IN_ONLYDIR;
        let watched = folders
            .iter()
            .filter_map(|folder| CString::new(folder.as_os_str().as_bytes()).ok())
            .filter(|folder| unsafe {
                libc::inotify_add_watch(fd.as_raw_fd(), folder.as_ptr(), mask) >= 0
            })
            .count();
        (watched > 0).then_some(Self(fd))
    }

    fn wait(&self, milliseconds: i32) -> bool {
        let mut poll = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        unsafe { libc::poll(&mut poll, 1, milliseconds) > 0 }
    }

    /// Only the fact of a change matters, so the events are thrown away.
    fn drain(&self) {
        let mut events = [0u8; 4096];
        while unsafe { libc::read(self.0.as_raw_fd(), events.as_mut_ptr().cast(), events.len()) }
            > 0
        {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn creating_a_file_signals_the_folder_once() {
        let folder = std::env::temp_dir().join(format!("filewiz-watch-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let watch = Notification::open(&folder).unwrap();
        assert!(!watch.wait(0));
        fs::write(folder.join("change.txt"), "x").unwrap();
        assert!(watch.wait(3_000));
        watch.drain();
        assert!(!watch.wait(0));
        fs::remove_dir_all(folder).unwrap();
    }
}
