//! Asks the Restart Manager of Windows which programs have files open.
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA, FILETIME, HWND, LPARAM};
use windows_sys::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmCritical, RmEndSession, RmExplorer, RmGetList,
    RmRegisterResources, RmService, RmStartSession,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

use super::{Holder, Users};

/// It only takes files, so a folder is looked at through the files in it.
const MAX_FILES: usize = 2_000;
const MAX_PROGRAMS: usize = 64;

/// The files to ask about, and whether some were left out.
fn files(items: &[PathBuf]) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::new();
    let mut left: Vec<PathBuf> = items.to_vec();
    let mut some_left_out = false;
    let mut seen = 0;
    while let Some(at) = left.pop() {
        seen += 1;
        if files.len() == MAX_FILES || seen > MAX_FILES * 4 {
            some_left_out = true;
            break;
        }
        let Ok(metadata) = fs::symlink_metadata(&at) else {
            some_left_out = true;
            continue;
        };
        if metadata.is_dir() {
            match fs::read_dir(&at) {
                Ok(entries) => left.extend(entries.take(MAX_FILES).flatten().map(|e| e.path())),
                Err(_) => some_left_out = true,
            }
        } else if metadata.is_file() {
            files.push(at);
        }
    }
    (files, some_left_out)
}

struct Session(u32);

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { RmEndSession(self.0) };
    }
}

fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

fn processes(files: &[PathBuf]) -> Option<Vec<RM_PROCESS_INFO>> {
    let mut handle = 0;
    let mut key = [0_u16; CCH_RM_SESSION_KEY as usize + 1];
    if unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) } != 0 {
        return None;
    }
    let session = Session(handle);
    let names: Vec<Vec<u16>> = files
        .iter()
        .map(|file| file.as_os_str().encode_wide().chain([0]).collect())
        .collect();
    let pointers: Vec<*const u16> = names.iter().map(|name| name.as_ptr()).collect();
    let count = u32::try_from(pointers.len()).ok()?;
    let registered = unsafe {
        RmRegisterResources(
            session.0,
            count,
            pointers.as_ptr(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
        )
    };
    if registered != 0 {
        return None;
    }
    let mut found = vec![RM_PROCESS_INFO::default(); MAX_PROGRAMS];
    let (mut needed, mut got, mut reasons) = (0, MAX_PROGRAMS as u32, 0);
    let result = unsafe {
        RmGetList(
            session.0,
            &mut needed,
            &mut got,
            found.as_mut_ptr(),
            &mut reasons,
        )
    };
    if result != 0 && result != ERROR_MORE_DATA {
        return None;
    }
    found.truncate(if result == 0 { got as usize } else { 0 });
    Some(found)
}

pub(crate) fn find(items: &[PathBuf]) -> Users {
    let (files, some_left_out) = files(items);
    let mut users = Users {
        more: some_left_out,
        ..Users::default()
    };
    if files.is_empty() {
        // A program can also sit in an empty folder, which is not seen.
        users.more |= items.iter().any(|item| Path::new(item).is_dir());
        return users;
    }
    let Some(found) = processes(&files) else {
        users.more = true;
        return users;
    };
    let own = std::process::id();
    for info in found {
        let id = info.Process.dwProcessId;
        if id == own {
            continue;
        }
        let length = info.strAppName.iter().position(|&unit| unit == 0);
        let name = String::from_utf16_lossy(&info.strAppName[..length.unwrap_or(0)]);
        let name = if name.is_empty() {
            format!("Program {id}")
        } else {
            name
        };
        let kind = info.ApplicationType;
        let closable = id > 4 && ![RmCritical, RmService, RmExplorer].contains(&kind);
        users.add(name, (id, ticks(info.Process.ProcessStartTime)), closable);
    }
    users
}

/// Whether the process with this number is still the one that was found.
fn still(id: u32, started: u64) -> bool {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return false;
    }
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    let read = unsafe { GetProcessTimes(process, created, exited, kernel, user) } != 0;
    unsafe { CloseHandle(process) };
    read && ticks(times[0]) == started
}

struct Closing {
    process: u32,
    asked: usize,
}

unsafe extern "system" fn close_window(window: HWND, data: LPARAM) -> windows_sys::core::BOOL {
    // SAFETY: `ask_to_close` passes a `Closing` that lives during the whole call.
    let closing = unsafe { &mut *(data as *mut Closing) };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    if process == closing.process
        && unsafe { IsWindowVisible(window) } != 0
        && unsafe { PostMessageW(window, WM_CLOSE, 0, 0) } != 0
    {
        closing.asked += 1;
    }
    1
}

/// A polite request to its windows only, as when the close button is pressed.
pub(crate) fn ask_to_close(holder: &Holder) -> Result<(), String> {
    let mut asked = 0;
    for &(process, started) in &holder.processes {
        if holder.closable && still(process, started) {
            let mut closing = Closing { process, asked: 0 };
            unsafe { EnumWindows(Some(close_window), &mut closing as *mut Closing as LPARAM) };
            asked += closing.asked;
        }
    }
    if asked > 0 {
        Ok(())
    } else {
        Err(format!("“{}” has no window to ask.", holder.name))
    }
}
