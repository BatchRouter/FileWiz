use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_NO_ASSOCIATION,
    ERROR_PATH_NOT_FOUND, GetLastError, RPC_E_CHANGED_MODE,
};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC,
    SHELLEXECUTEINFOW, SHGetKnownFolderPath, SHParseDisplayName, ShellExecuteExW,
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

/// One shell item, named exactly. Given a path, Windows Shell can prefer a program, so opening
/// `Report` could run `Report.exe` beside it. An ID list names only an item that exists.
struct ShellItem(*mut ITEMIDLIST);

impl ShellItem {
    /// COM must be initialized. The error is a Windows error code.
    fn new(path: &Path) -> Result<Self, u32> {
        let path: Vec<u16> = shell_path(path)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let mut item = null_mut();
        let status =
            unsafe { SHParseDisplayName(path.as_ptr(), null_mut(), &mut item, 0, null_mut()) };
        let item = Self(item);
        if status < 0 || item.0.is_null() {
            let status = status as u32;
            // 0x8007xxxx carries a plain Windows error.
            return Err(if status >> 16 == 0x8007 {
                status & 0xFFFF
            } else {
                status
            });
        }
        Ok(item)
    }
}

impl Drop for ShellItem {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

/// The shell parser does not take `/`, `..` or the `\\?\` prefix.
fn shell_path(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path;
    };
    let mut plain = std::ffi::OsString::new();
    match prefix.kind() {
        Prefix::VerbatimDisk(drive) => plain.push(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            plain.push(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
        }
        _ => return path,
    }
    plain.push(parts.as_path());
    plain.into()
}

/// COM must be initialized. The error is a Windows error code.
fn open_item(path: &Path) -> Result<(), u32> {
    let item = ShellItem::new(path)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The calling thread can end right after this, and the app shows errors itself.
        fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::core::w!("open"),
        nShow: SW_SHOWNORMAL,
        lpIDList: item.0.cast(),
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } != 0 {
        return Ok(());
    }
    match unsafe { GetLastError() } {
        // The user chose Cancel in a Windows prompt.
        ERROR_CANCELLED => Ok(()),
        code => Err(code),
    }
}

pub(crate) fn launch(entry: &Entry) -> Result<(), String> {
    if !entry.path.is_absolute() || entry.path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err("The selected item has an invalid path.".into());
    }

    // Open every file through the shell, programs too: Windows checks downloaded files only
    // there. ShellExecute can delegate file associations to COM shell extensions.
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
    let result = open_item(&entry.path);
    if initialized >= 0 {
        unsafe { CoUninitialize() };
    }
    match result {
        Ok(()) => Ok(()),
        Err(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
            Err("Windows could not find the selected item.".into())
        }
        Err(ERROR_ACCESS_DENIED) => Err("Windows denied access to the selected item.".into()),
        Err(ERROR_NO_ASSOCIATION) => {
            Err("Windows has no default app for the selected item.".into())
        }
        Err(code) => Err(format!(
            "Windows could not open the selected item (0x{code:08X})."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use windows_sys::Win32::UI::Shell::SHGetPathFromIDListW;

    fn item_path(path: &Path) -> std::ffi::OsString {
        let item = ShellItem::new(path).unwrap();
        let mut buffer = [0; 260];
        assert_ne!(
            unsafe { SHGetPathFromIDListW(item.0, buffer.as_mut_ptr()) },
            0
        );
        let length = buffer.iter().position(|&unit| unit == 0).unwrap();
        std::ffi::OsString::from_wide(&buffer[..length])
    }

    #[test]
    fn shell_items_name_the_exact_file_or_folder() {
        let root = std::env::temp_dir().join(format!("filewiz-shell-item-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        // The temporary folder can have a short name, which the shell expands.
        let root = fs::canonicalize(root).unwrap();
        fs::create_dir(root.join("Report")).unwrap();
        for name in ["Report.exe", "README", "README.exe", "Gone.exe"] {
            fs::write(root.join(name), b"fixture").unwrap();
        }
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let items = ["Report", "Report.exe", "README", "README.exe"].map(|name| {
            let path = root.join(name);
            (item_path(&path), shell_path(&path))
        });
        let missing = ShellItem::new(&root.join("Gone")).is_err();
        unsafe { CoUninitialize() };
        fs::remove_dir_all(&root).unwrap();

        for (item, path) in items {
            assert_eq!(item, path.as_os_str());
        }
        assert!(missing);
    }

    /// Opens windows on the desktop, so it only runs in CI.
    #[test]
    fn opening_an_item_never_starts_a_program_with_a_similar_name() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let root = std::env::temp_dir().join(format!("filewiz-open-item-{}", std::process::id()));
        fs::create_dir_all(root.join("Report")).unwrap();
        fs::write(root.join("README"), b"fixture").unwrap();
        let names = ["Report", "README", "Gone"];
        for name in names {
            // Leaves a file behind when it runs.
            fs::write(
                root.join(format!("{name}.bat")),
                "@echo ran> \"%~dpn0.ran\"\r\n",
            )
            .unwrap();
        }
        let started = || names.map(|name| root.join(format!("{name}.ran")).exists());
        let wait = || std::thread::sleep(std::time::Duration::from_secs(5));

        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let opened = names.map(|name| open_item(&root.join(name)));
        wait();
        let by_item = started();
        // The same names given as paths, to show that this test can fail.
        for name in names {
            let path: Vec<u16> = root
                .join(name)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect();
            unsafe {
                windows_sys::Win32::UI::Shell::ShellExecuteW(
                    null_mut(),
                    windows_sys::core::w!("open"),
                    path.as_ptr(),
                    null(),
                    null(),
                    SW_SHOWNORMAL,
                )
            };
        }
        wait();
        let by_path = started();
        unsafe { CoUninitialize() };
        let _ = fs::remove_dir_all(&root);

        assert_eq!(
            by_item, [false; 3],
            "opened: {opened:?}, by path: {by_path:?}"
        );
        assert!(opened[0].is_ok() && opened[2].is_err(), "{opened:?}");
        assert!(
            by_path.contains(&true),
            "opened: {opened:?}, by path: {by_path:?}"
        );
    }

    #[test]
    fn shell_paths_are_plain_windows_paths() {
        for (path, plain) in [
            (r"C:\Files\README", r"C:\Files\README"),
            ("C:/Files/./Old/../README", r"C:\Files\README"),
            (r"\\?\C:\Files\README", r"C:\Files\README"),
            (r"\\?\C:\", r"C:\"),
            (r"\\server\share\README", r"\\server\share\README"),
            (r"\\?\UNC\server\share\README", r"\\server\share\README"),
        ] {
            assert_eq!(shell_path(Path::new(path)).as_os_str(), plain);
        }
    }
}
