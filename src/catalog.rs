use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::Command;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_ELEVATION_REQUIRED, RPC_E_CHANGED_MODE};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, SHGetKnownFolderPath, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::GUID;

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub label: String,
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Folder,
    File,
}

pub(crate) fn places() -> Vec<Entry> {
    [
        ("Home", &FOLDERID_Profile),
        ("Desktop", &FOLDERID_Desktop),
        ("Documents", &FOLDERID_Documents),
        ("Downloads", &FOLDERID_Downloads),
        ("Pictures", &FOLDERID_Pictures),
        ("Music", &FOLDERID_Music),
        ("Videos", &FOLDERID_Videos),
    ]
    .into_iter()
    .filter_map(|(label, id)| {
        let path = known_folder(id).filter(|path| path.is_dir())?;
        Some(Entry {
            label: label.to_owned(),
            path,
            kind: Kind::Folder,
        })
    })
    .collect()
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut path = null_mut();
    let status = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut path) };
    if path.is_null() {
        return None;
    }
    let folder = (status >= 0).then(|| unsafe {
        let mut length = 0;
        while *path.add(length) != 0 {
            length += 1;
        }
        let wide = std::slice::from_raw_parts(path, length);
        PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    unsafe { CoTaskMemFree(path.cast()) };
    folder
}

pub(crate) fn launch(entry: &Entry) -> Result<(), String> {
    let mut path: Vec<u16> = entry.path.as_os_str().encode_wide().collect();
    if !entry.path.is_absolute() || path.contains(&0) {
        return Err("The selected item has an invalid path.".into());
    }
    if entry.kind == Kind::File
        && entry
            .path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        match Command::new(&entry.path).spawn() {
            Ok(_) => return Ok(()),
            Err(error) if error.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED as i32) => {}
            Err(error) => {
                return Err(format!(
                    "Windows could not start the selected app ({error})."
                ));
            }
        }
    }
    path.push(0);

    // ShellExecute can delegate file associations to COM shell extensions.
    let initialized = unsafe {
        CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    if initialized < 0 && initialized != RPC_E_CHANGED_MODE {
        return Err(format!(
            "Windows could not initialize the shell (0x{initialized:08X})."
        ));
    }
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            windows_sys::core::w!("open"),
            path.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if initialized >= 0 {
        unsafe { CoUninitialize() };
    }
    match result {
        33.. => Ok(()),
        2 | 3 => Err("Windows could not find the selected item.".into()),
        5 => Err("Windows denied access to the selected item.".into()),
        31 => Err("Windows has no default app for the selected item.".into()),
        code => Err(format!(
            "Windows could not open the selected item (error {code})."
        )),
    }
}
