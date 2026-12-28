//! Only contact a server after an explicit Connect, Browse or Reconnect.
//! Keep credentials in the operating system. Never embed them in a URI or profile.
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Address {
    host: String,
    pub(super) share: Option<String>,
}

pub(super) fn parse(text: &str) -> Result<Address, String> {
    let path = text
        .trim()
        .strip_prefix("smb://")
        .unwrap_or(text.trim())
        .replace('\\', "/");
    let mut parts = path.trim_matches('/').split('/');
    let host = parts.next().unwrap_or_default();
    if host.is_empty()
        || host.len() > 253
        || host.starts_with(['-', '.'])
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("Enter a server name or IP address without credentials.".into());
    }
    let share = parts.next();
    if let Some(name) = share
        && (name.is_empty()
            || name.len() > 255
            || name == "."
            || name == ".."
            || name.ends_with([' ', '.'])
            || name
                .chars()
                .any(|c| c.is_control() || r#":*?"<>|@"#.contains(c))
            || parts.next().is_some())
    {
        return Err("Use a server name or server/share. Enter credentials through the OS.".into());
    }
    Ok(Address {
        host: host.to_owned(),
        share: share.map(str::to_owned),
    })
}

pub(super) enum ResultItem {
    Shares(Vec<String>),
    Connected(String, PathBuf),
    Ejected(PathBuf),
}

pub(super) fn connect(input: &str) -> Result<ResultItem, String> {
    let address = parse(input)?;
    if let Some(name) = &address.share {
        let path = mount(&address.host, name)?;
        Ok(ResultItem::Connected(
            format!("{}/{name}", address.host),
            path,
        ))
    } else {
        let mut shares = browse(&address.host)?;
        shares.retain(|name| {
            !name.ends_with('$') && parse(&format!("{}/{name}", address.host)).is_ok()
        });
        shares.sort_by_key(|name| name.to_lowercase());
        shares.dedup();
        if shares.is_empty() {
            return Err(
                "No visible shares found. Enter the full server/share to connect directly.".into(),
            );
        }
        Ok(ResultItem::Shares(
            shares
                .into_iter()
                .map(|name| format!("{}/{name}", address.host))
                .collect(),
        ))
    }
}

#[cfg(windows)]
fn browse(host: &str) -> Result<Vec<String>, String> {
    use windows_sys::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
    use windows_sys::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1, STYPE_DISKTREE};
    let server = format!(r"\\{host}")
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    let mut shares = Vec::new();
    let mut resume = 0;
    // Bound pagination even if the server never marks the last page.
    for _ in 0..64 {
        let mut data = std::ptr::null_mut();
        let mut count = 0;
        let mut total = 0;
        // Level 1 returns a NetAPI-owned array of SHARE_INFO_1 records. Names
        // live in the same allocation and must be copied before freeing it.
        unsafe {
            let code = NetShareEnum(
                server.as_ptr(),
                1,
                &mut data,
                64 * 1024,
                &mut count,
                &mut total,
                &mut resume,
            );
            if !data.is_null() {
                if code == 0 || code == 234 {
                    for row in
                        std::slice::from_raw_parts(data.cast::<SHARE_INFO_1>(), count as usize)
                    {
                        if row.shi1_type == STYPE_DISKTREE && !row.shi1_netname.is_null() {
                            let name = windows_core::PCWSTR::from_raw(row.shi1_netname);
                            if let Ok(name) = name.to_string() {
                                shares.push(name);
                            }
                        }
                    }
                }
                NetApiBufferFree(data.cast());
            }
            if code == 0 {
                return Ok(shares);
            }
            if code != 234 || count == 0 || shares.len() >= 4096 {
                return Err(format!(
                    "Couldn’t list shares on {host} (Windows {code}). Try a known server/share."
                ));
            }
        }
    }
    Err(format!(
        "Too many shares on {host}. Enter the full share path."
    ))
}

#[cfg(windows)]
fn mount(host: &str, name: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(format!(r"\\{host}\{name}\"));
    // Opening the UNC root reconnects using the signed-in user's Windows session.
    std::fs::read_dir(&path).map_err(|e| {
        format!(
            "Couldn’t open {}. Check Windows credentials and connectivity. {e}",
            path.display()
        )
    })?;
    Ok(path)
}

#[cfg(windows)]
pub(super) fn eject(path: &Path) -> Result<ResultItem, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    if path.parent().is_some() || !path.is_absolute() || path.as_os_str().len() != 3 {
        return Err("Select the root of a removable drive.".into());
    }
    let name = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let verb = windows_core::w!("eject");
    let mut command = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: name.as_ptr(),
        nShow: 1,
        ..Default::default()
    };
    // Ask the Shell for its Eject verb. Never force a dismount or close
    // other apps’ file handles. Windows can veto the request.
    unsafe {
        if CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Windows could not start the eject action.".into());
        }
        let status = ShellExecuteExW(&mut command);
        let error = std::io::Error::last_os_error();
        CoUninitialize();
        if status == 0 {
            return Err(format!(
                "Windows couldn’t eject {}. Close open files and retry. {error}",
                path.display()
            ));
        }
    }
    Ok(ResultItem::Ejected(path.to_owned()))
}

#[cfg(target_os = "linux")]
fn gio(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let result = std::process::Command::new("gio")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("GIO is required for this action. {e}"))?;
    if result.status.success() {
        Ok(String::from_utf8_lossy(&result.stdout).into_owned())
    } else {
        Err(format!(
            "GIO could not access this location. {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn browse(host: &str) -> Result<Vec<String>, String> {
    let root = format!("smb://{host}/");
    let list = || gio(&["list".as_ref(), root.as_ref()]);
    let rows = list().or_else(|_| {
        gio(&["mount".as_ref(), root.as_ref()])?;
        list()
    })?;
    Ok(rows.lines().map(str::to_owned).collect())
}

#[cfg(target_os = "linux")]
pub(super) fn share_label(path: &Path) -> String {
    let label = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    if let Some(fields) = label.strip_prefix("smb-share:") {
        for pair in fields.split(',') {
            if let Some(share) = pair.strip_prefix("share=") {
                return share.replace("%20", " ");
            }
        }
        // Avoid displaying user names from GVFS mount fields.
        return "Network share".into();
    }
    label.into_owned()
}

#[cfg(target_os = "linux")]
pub(super) fn gvfs_root() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join("gvfs"))
}

#[cfg(target_os = "linux")]
fn mount(host: &str, name: &str) -> Result<PathBuf, String> {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    let uri = format!("smb://{host}/{encoded}/");
    let root = gvfs_root().ok_or("Set XDG_RUNTIME_DIR to connect a network folder.")?;
    let mounted = || {
        std::fs::read_dir(&root).ok()?.flatten().find_map(|entry| {
            let label = entry.file_name();
            let text = label.to_str()?.strip_prefix("smb-share:")?;
            let fields: Vec<_> = text.split(',').filter_map(|s| s.split_once('=')).collect();
            let matches = |key, value: &str| {
                fields
                    .iter()
                    .any(|&(k, v)| k == key && v.eq_ignore_ascii_case(value))
            };
            (matches("server", host) && (matches("share", name) || matches("share", &encoded)))
                .then(|| entry.path())
        })
    };
    if let Some(path) = mounted() {
        return Ok(path);
    }
    gio(&["mount".as_ref(), uri.as_ref()])?;
    mounted()
        .ok_or_else(|| "Mount the share with GVFS FUSE enabled to browse it in FileWiz.".into())
}

#[cfg(target_os = "linux")]
pub(super) fn eject(path: &Path) -> Result<ResultItem, String> {
    gio(&["mount".as_ref(), "-e".as_ref(), path.as_os_str()])?;
    Ok(ResultItem::Ejected(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn share_addresses_never_accept_credentials_or_traversal() {
        let nas = parse(r"\\studio-nas\Shared Photos\").unwrap();
        assert_eq!(parse("smb://studio-nas/Shared Photos").unwrap(), nas);
        assert!(parse("192.168.10.82").unwrap().share.is_none());
        for text in [
            "server/share.",
            "server..local/share",
            "smb://me:password@nas/private",
            "nas/..",
            "nas/org/team",
            "nas/?",
            "nas/./",
            "-h",
            r"\\?\C:",
        ] {
            assert!(parse(text).is_err());
        }
    }
}
