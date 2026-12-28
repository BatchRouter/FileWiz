//! Outgoing Windows file drags. The destination owns the copy operation.

use std::path::PathBuf;

use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop};
use windows_sys::Win32::System::Ole::CF_HDROP;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

struct Ole;

impl Ole {
    fn init() -> windows::core::Result<Self> {
        // winit normally has OLE initialized. Balance even S_FALSE on this thread.
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

fn data_object(paths: &[PathBuf]) -> Result<IDataObject, String> {
    // Start with an empty Shell data object. Parsing a PIDL for every selected
    // path here could block the window on slow or disconnected shares.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None) }
        .map_err(|error| format!("Couldn’t prepare the drag. {error}"))?;
    let files = crate::file_ops::file_drop_block(paths)?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 {
            hGlobal: HGLOBAL(files.0),
        },
        ..Default::default()
    };
    // SetData with fRelease transfers ownership only on success.
    unsafe { data.SetData(&format(), &medium, true) }
        .map_err(|error| format!("Couldn’t attach these items to the drag. {error}"))?;
    std::mem::forget(files);
    Ok(data)
}

/// Run on the window thread once the pointer leaves FileWiz. The Shell's
/// default drop source handles Escape, mouse release and cursor feedback.
pub(super) fn start(owner: isize, paths: &[PathBuf]) -> Result<(), String> {
    let owner = HWND(owner as *mut _);
    let _ole = Ole::init().map_err(|error| format!("Couldn’t start a Windows drag. {error}"))?;
    let data = data_object(paths)?;
    // winit captures the mouse on button-down. Release only this window's
    // capture, and never start a late drag after the user released the button.
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    if owner.0.is_null()
        || unsafe { GetCapture() } != owner.0
        || unsafe { GetAsyncKeyState(i32::from(button)) } >= 0
    {
        return Ok(());
    }
    if unsafe { ReleaseCapture() } == 0 {
        return Err("Windows could not release the pointer for dragging.".to_owned());
    }
    unsafe { SHDoDragDrop(Some(owner), &data, None, DROPEFFECT_COPY) }
        .map(|_| ())
        .map_err(|error| format!("Couldn’t drag these items. {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Ole::ReleaseStgMedium;
    use windows_sys::Win32::UI::Shell::DragQueryFileW;

    #[test]
    fn shell_exposes_every_selected_path_to_external_drop_targets() {
        let _ole = Ole::init().unwrap();
        let paths = [
            PathBuf::from(r"C:\Wiz Demo\写真 2.jpg"),
            PathBuf::from(r"C:\Wiz Demo\folder"),
        ];
        let data = data_object(&paths).unwrap();
        let mut medium = unsafe { data.GetData(&format()) }.unwrap();
        assert_eq!(medium.tymed, TYMED_HGLOBAL.0 as u32);
        let handle = unsafe { medium.u.hGlobal.0 };
        let count = unsafe { DragQueryFileW(handle, u32::MAX, std::ptr::null_mut(), 0) };
        assert_eq!(count as usize, paths.len());
        for (index, path) in paths.iter().enumerate() {
            let mut buffer = [0u16; 128];
            let copied = unsafe {
                DragQueryFileW(
                    handle,
                    index as u32,
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                )
            };
            assert!(
                path.as_os_str()
                    .encode_wide()
                    .eq(buffer[..copied as usize].iter().copied())
            );
        }
        unsafe { ReleaseStgMedium(&mut medium) };
    }
}
