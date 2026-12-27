//! Native file management shared by the standalone app and desktop hosts.

mod archive;
#[cfg_attr(target_os = "linux", path = "linux/catalog.rs")]
mod catalog;
#[cfg(target_os = "linux")]
pub mod choose;
mod copying;
#[cfg_attr(target_os = "linux", path = "linux/file_ops.rs")]
pub mod file_ops;
pub mod files;
pub use copying::{Card, Progress};
mod icon;
mod in_use;
#[doc(hidden)]
pub mod ops_probe;

#[cfg(target_os = "linux")]
#[path = "linux/base.rs"]
pub mod native;

#[cfg(windows)]
pub mod native {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };

    pub fn hwnd(frame: &impl HasWindowHandle) -> isize {
        match frame.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
            _ => 0,
        }
    }

    pub fn init_dpi() {
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    }
}

mod art {
    pub fn icon() -> eframe::egui::IconData {
        eframe::egui::IconData {
            rgba: crate::icon::pixels(),
            width: crate::icon::SIZE as u32,
            height: crate::icon::SIZE as u32,
        }
    }
}

pub fn configure_ui(ctx: &eframe::egui::Context, isolated: bool) {
    if isolated {
        wiz_ui::configure_product_local(ctx, wiz_ui::Product::FileWiz);
    } else {
        wiz_ui::configure_product(ctx, wiz_ui::Product::FileWiz);
    }
}

#[cfg(target_os = "linux")]
pub fn log(message: &str) {
    native::log(message);
}

#[cfg(windows)]
pub fn log(message: &str) {
    use std::io::Write;
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

    // Keep diagnostics readable by the desktop host's existing verification harness.
    let host_probe = std::env::args_os().skip(1).any(|arg| {
        arg == "--files"
            || arg == "--verify-files"
            || arg == "--verify-ops"
            || arg == "--attach-fixture"
    });
    let name = if host_probe {
        "ShellWiz-prototype.log"
    } else {
        "FileWiz.log"
    };
    let path = std::env::temp_dir().join(name);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let mut time = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut time) };
        let line = format!(
            "{:02}:{:02}:{:02}  [{}] {}\n",
            time.wHour,
            time.wMinute,
            time.wSecond,
            std::process::id(),
            message
        );
        let _ = file.write_all(line.as_bytes());
    }
}
