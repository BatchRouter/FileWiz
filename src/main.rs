#![windows_subsystem = "windows"]

fn main() {
    let args = std::env::args_os();
    if args.len() == 2 && std::env::args_os().any(|arg| arg == "--version") {
        println!("filewiz {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--view")
        && let Some(file) = std::env::args_os().nth(2)
    {
        let file = std::path::PathBuf::from(file);
        #[cfg(target_os = "linux")]
        let file = filewiz::files::addressed(file);
        filewiz::native::init_dpi();
        return end(filewiz::files::view(file), false);
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--choose")
    {
        return end(filewiz::files::choose(), true);
    }
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    // ShellWiz has these windows too and tells them apart with this word.
    let mut args = args.skip(1).filter(|arg| arg != "--files");
    let path = args
        .next()
        .or_else(|| std::env::var_os(home))
        .unwrap_or_else(|| ".".into());
    let verification = args.any(|arg| arg == "--verify-files");
    let path = std::path::PathBuf::from(path);
    #[cfg(target_os = "linux")]
    let path = filewiz::files::addressed(path);
    // "Show in folder" callers may pass the file itself.
    #[cfg(target_os = "linux")]
    let path = match path.parent() {
        Some(parent) if path.is_file() && !parent.as_os_str().is_empty() => parent.to_owned(),
        Some(_) if path.is_file() => ".".into(),
        _ => path,
    };

    filewiz::native::init_dpi();
    end(filewiz::files::run(path), verification);
}

fn end(result: Result<(), String>, quiet: bool) {
    if let Err(error) = result {
        filewiz::log(&error);
        if !quiet {
            report(&error);
        }
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn report(error: &str) {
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

#[cfg(not(windows))]
fn report(error: &str) {
    eprintln!("FileWiz: {error}");
}
