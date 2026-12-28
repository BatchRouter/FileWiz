//! Resolve registered file associations on the artwork worker. SHGFI_USEFILEATTRIBUTES
//! lets the Shell use the extension without opening user files or resolving links.
use eframe::egui::ColorImage;
use std::mem::size_of;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, SelectObject,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::{
        Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW},
        WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
    },
};

pub(super) struct Apartment(bool);
impl Apartment {
    pub fn new() -> Self {
        Self(unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) } >= 0)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn icon(ext: Option<&str>) -> Option<ColorImage> {
    let (name, attrs) = if let Some(ext) = ext {
        (format!("document.{ext}"), FILE_ATTRIBUTE_NORMAL)
    } else {
        ("folder".to_owned(), FILE_ATTRIBUTE_DIRECTORY)
    };
    let name = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut info = SHFILEINFOW::default();
    let result = unsafe {
        SHGetFileInfoW(
            name.as_ptr(),
            attrs,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_USEFILEATTRIBUTES,
        )
    };
    let icon = info.hIcon;
    if result == 0 || icon.is_null() {
        return None;
    }
    let pixels = draw(icon);
    // SHGFI_ICON transfers ownership to the caller.
    unsafe { DestroyIcon(icon) };
    pixels
}

fn draw(icon: HICON) -> Option<ColorImage> {
    const EDGE: usize = 32;
    const BYTES: usize = EDGE * EDGE * 4;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: EDGE as i32,
            biHeight: -(EDGE as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // Top-down 32-bit DIB. All GDI resources below belong to this worker,
    // and the old bitmap is restored before the new one is freed.
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut result = None;
        if !bitmap.is_null() && !bits.is_null() {
            let previous = SelectObject(dc, bitmap);
            if !previous.is_null() && previous as isize != -1 {
                // Both old mask-based icons and newer alpha icons can be rendered
                // over two backgrounds to recover their pre-multiplied opacity.
                let render = |background: u8| {
                    let bytes = bits.cast::<u8>();
                    bytes.write_bytes(background, BYTES);
                    let drawn = DrawIconEx(
                        dc,
                        0,
                        0,
                        icon,
                        EDGE as i32,
                        EDGE as i32,
                        0,
                        null_mut(),
                        DI_NORMAL,
                    );
                    GdiFlush();
                    (drawn != 0).then(|| std::slice::from_raw_parts(bytes, BYTES).to_vec())
                };
                if let (Some(mut black), Some(white)) = (render(0), render(255)) {
                    for (dst, src) in black
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(white.as_chunks::<4>().0)
                    {
                        dst[3] = 255 - src[1].saturating_sub(dst[1]);
                        dst.swap(0, 2);
                    }
                    result = Some(ColorImage::from_rgba_premultiplied([EDGE, EDGE], &black));
                }
                SelectObject(dc, previous);
            }
        }
        DeleteDC(dc);
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        result
    }
}
