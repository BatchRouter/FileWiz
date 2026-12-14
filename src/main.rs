#![windows_subsystem = "windows"]

fn main() {
    let mut args = std::env::args_os();
    let path = args
        .nth(1)
        .or_else(|| std::env::var_os("USERPROFILE"))
        .unwrap_or_else(|| ".".into());
    let verification = args.any(|arg| arg == "--verify-files");

    filewiz::native::init_dpi();
    if let Err(error) = filewiz::files::run(path.into()) {
        filewiz::log(&error);
        if !verification {
            let text: Vec<u16> = error.encode_utf16().chain([0]).collect();
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    windows_sys::core::w!("FileWiz"),
                    windows_sys::Win32::UI::WindowsAndMessaging::MB_OK
                        | windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}
