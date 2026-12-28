use std::path::Path;
use std::time::Instant;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Device {
    #[default]
    Local,
    Network,
    Removable,
}

#[derive(Clone, Copy)]
pub(super) struct Space {
    pub free: u64,
    pub total: u64,
}

impl Space {
    fn new(free: u64, total: u64) -> Option<Self> {
        (total > 0).then_some(Self {
            free: free.min(total),
            total,
        })
    }

    pub fn used(self) -> f32 {
        (self.total - self.free) as f32 / self.total as f32
    }
}

#[derive(Default)]
pub(super) struct Drive {
    pub device: Device,
    pub space: Option<Space>,
    pub pending: bool,
    pub checked: Option<Instant>,
}

impl Drive {
    pub fn example(label: &str) -> Self {
        let (device, free, total) = match label.chars().next() {
            Some('N') => (Device::Network, 3_200, 8_000),
            Some('E') => (Device::Removable, 18, 64),
            _ => (Device::Local, 184, 512),
        };
        Self {
            device,
            space: Space::new(free * 1_000_000_000, total * 1_000_000_000),
            ..Self::default()
        }
    }

    pub fn read(path: &Path, identified: impl FnOnce(Device)) -> Self {
        let (device, space) = query(path, identified);
        Self {
            device,
            space,
            pending: false,
            checked: Some(Instant::now()),
        }
    }
}

#[cfg(windows)]
fn query(path: &Path, identified: impl FnOnce(Device)) -> (Device, Option<Space>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};
    let root = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    // These are the Win32 DRIVE_REMOVABLE, DRIVE_REMOTE and DRIVE_FIXED values.
    let device = match unsafe { GetDriveTypeW(root.as_ptr()) } {
        2 => Device::Removable,
        4 => Device::Network,
        3 if usb_volume(&root) => Device::Removable,
        _ => Device::Local,
    };
    identified(device);
    let mut free = 0;
    let mut total = 0;
    // Use the caller's quota, including on shared network volumes.
    let ok =
        unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (
        device,
        if ok != 0 {
            Space::new(free, total)
        } else {
            None
        },
    )
}

// A portable SSD can identify itself as a fixed disk. Query only the bus
// descriptor, with zero data access, and fall back to the reported type.
#[cfg(windows)]
fn usb_volume(root: &[u16]) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            BusTypeUsb, CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
                STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
            },
        },
    };
    let [letter, colon, _, 0] = *root else {
        return false;
    };
    let volume = [92, 92, 46, 92, letter, colon, 0];
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut descriptor = STORAGE_DEVICE_DESCRIPTOR::default();
    let mut returned = 0;
    // Both structures are initialized, live through the synchronous query,
    // and passed with their actual lengths. The handle is closed on all paths.
    unsafe {
        let handle = CreateFileW(
            volume.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            std::ptr::addr_of!(query).cast(),
            std::mem::size_of_val(&query) as u32,
            std::ptr::addr_of_mut!(descriptor).cast(),
            std::mem::size_of_val(&descriptor) as u32,
            &mut returned,
            std::ptr::null_mut(),
        );
        CloseHandle(handle);
        ok != 0
            && returned as usize
                >= std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawPropertiesLength)
            && descriptor.BusType == BusTypeUsb
    }
}

#[cfg(target_os = "linux")]
fn query(path: &Path, identified: impl FnOnce(Device)) -> (Device, Option<Space>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let device = linux_device(
        path,
        &std::fs::read("/proc/self/mounts").unwrap_or_default(),
    );
    identified(device);
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (device, None);
    };
    let mut info = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return (device, None);
    }
    let info = unsafe { info.assume_init() };
    fn bytes(blocks: impl Into<u64>, fragment: impl Into<u64>) -> u64 {
        blocks.into().saturating_mul(fragment.into())
    }
    (
        device,
        Space::new(
            bytes(info.f_bavail, info.f_frsize),
            bytes(info.f_blocks, info.f_frsize),
        ),
    )
}

#[cfg(target_os = "linux")]
fn network_type(fs: &[u8]) -> bool {
    matches!(
        fs,
        b"cifs" | b"smb3" | b"nfs" | b"nfs4" | b"fuse.sshfs" | b"davfs" | b"9p" | b"fuse.rclone"
    )
}

#[cfg(target_os = "linux")]
pub(super) fn mounted_shares() -> Vec<std::path::PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};
    let mut shares = Vec::new();
    for row in std::fs::read("/proc/self/mounts")
        .unwrap_or_default()
        .split(|&b| b == b'\n')
    {
        let mut fields = row.split(|&b| b == b' ');
        let (Some(folder), Some(fs)) = (fields.nth(1), fields.next()) else {
            continue;
        };
        if network_type(fs) {
            shares.push(PathBuf::from(OsString::from_vec(crate::native::unescape(
                folder,
            ))));
        }
    }
    if let Some(directory) = super::network::gvfs_root()
        && let Ok(items) = std::fs::read_dir(directory)
    {
        for entry in items.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && name.starts_with("smb-share:")
            {
                shares.push(entry.path());
            }
        }
    }
    shares
}

#[cfg(target_os = "linux")]
fn linux_device(path: &Path, mounts: &[u8]) -> Device {
    use std::os::unix::ffi::OsStrExt;
    if path
        .file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"smb-share:"))
        && super::network::gvfs_root()
            .as_deref()
            .is_some_and(|root| path.parent() == Some(root))
    {
        return Device::Network;
    }
    for row in mounts.split(|&byte| byte == b'\n') {
        let mut fields = row.split(|&byte| byte == b' ');
        let (Some(source), Some(folder), Some(fs)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if crate::native::unescape(folder) != path.as_os_str().as_bytes() {
            continue;
        }
        if network_type(fs) {
            return Device::Network;
        }
        if let Some(name) = source.strip_prefix(b"/dev/")
            && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-')
            && let Ok(device) = std::fs::canonicalize(
                Path::new("/sys/class/block").join(std::ffi::OsStr::from_bytes(name)),
            )
            && device.ancestors().any(|ancestor| {
                ancestor
                    .file_name()
                    .is_some_and(|component| component.as_bytes().starts_with(b"usb"))
                    || std::fs::read(ancestor.join("removable")).is_ok_and(|v| v.starts_with(b"1"))
            })
        {
            return Device::Removable;
        }
    }
    Device::Local
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_or_inconsistent_capacity_never_draws_a_false_full_bar() {
        assert!(Space::new(0, 0).is_none());
        assert_eq!(Space::new(12, 10).unwrap().used(), 0.0);
        assert_eq!(Space::new(0, 10).unwrap().used(), 1.0);
        assert_eq!(Space::new(3, 12).unwrap().used(), 0.75);
    }
}
