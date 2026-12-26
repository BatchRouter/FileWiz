#[cfg(windows)]
use std::ffi::OsString;
use std::fs::File;
#[cfg(windows)]
use std::fs::Metadata;
#[cfg(windows)]
use std::fs::OpenOptions;
use std::io::{Cursor, Read};
#[cfg(windows)]
use std::os::windows::ffi::{OsStrExt, OsStringExt};
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::path::{Component, Prefix};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, ColorImage, Context, RichText, Stroke, TextureHandle, Ui, vec2};
use image::{ImageFormat, ImageReader, Limits};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_TYPE_DISK, GetDriveTypeW, GetFileType,
};
use wiz_ui::{
    Product, fonts,
    icons::{self, Icon},
};

use super::model::byte_size;
use super::upright;

#[cfg(target_os = "linux")]
#[path = "../linux/preview.rs"]
mod os;
#[cfg(target_os = "linux")]
pub(super) use os::{local_file, open_data};

fn colors() -> wiz_ui::Palette {
    wiz_ui::theme::current(Product::CoreWiz)
}
#[cfg(windows)]
const DRIVE_FIXED: u32 = 3;
const MAX_TEXT: usize = 32 * 1024;

/// How large a picture may be: its file, its sides, its pixels, the memory to
/// decode it and the longest side that is kept.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    file: usize,
    edge: u32,
    pixels: u64,
    memory: u64,
    kept: u32,
}

/// For the pane at the side.
const PANE: Bounds = Bounds {
    file: 12 * 1024 * 1024,
    edge: 4096,
    pixels: 8_000_000,
    memory: 64 * 1024 * 1024,
    kept: 720,
};
impl Bounds {
    /// The largest file that is read.
    pub(super) fn file(self) -> u64 {
        self.file as u64
    }
}

/// For quick look, which fills the window and has to take photos.
pub(super) const LARGE: Bounds = Bounds {
    file: 40 * 1024 * 1024,
    edge: 12_000,
    pixels: 40_000_000,
    memory: 192 * 1024 * 1024,
    kept: 2048,
};
/// For the viewer, which zooms: photos of up to 64 million pixels, kept at
/// `kept` on the longest side so that three of them stay small in memory.
pub(super) fn zoomable(kept: u32) -> Bounds {
    Bounds {
        file: 64 * 1024 * 1024,
        edge: 20_000,
        pixels: 64_000_000,
        memory: 256 * 1024 * 1024,
        kept,
    }
}
#[cfg(windows)]
const SKIP_ATTRIBUTES: u32 = FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
#[cfg(windows)]
const SAFE_OPEN_FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;

#[derive(Default)]
pub(super) struct Preview {
    selected: Option<PathBuf>,
    generation: u64,
    content: Option<Content<TextureHandle>>,
    worker: Option<Worker>,
}

impl Preview {
    pub(super) fn hide(&mut self) {
        if self.selected.take().is_none() {
            return;
        }
        self.content = None;
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = &self.worker {
            worker.generation.store(self.generation, Ordering::Release);
            worker.pending.lock().unwrap().take();
        }
    }

    pub(super) fn ready_for(&self, path: &Path) -> bool {
        self.selected.as_deref() == Some(path)
            && matches!(
                self.content.as_ref().map(|content| &content.body),
                Some(Body::Text { .. } | Body::Image { .. })
            )
    }

    /// What it shows now, so that nothing new is read while it is covered.
    pub(super) fn selected(&self) -> Option<PathBuf> {
        self.selected.clone()
    }

    pub(super) fn show(&mut self, ui: &mut Ui, path: Option<&Path>) {
        if self.selected.as_deref() != path {
            self.hide();
            if let Some(path) = path {
                self.selected = Some(path.to_owned());
                self.generation = self.generation.wrapping_add(1);
                let worker = self
                    .worker
                    .get_or_insert_with(|| Worker::start(ui.ctx().clone()));
                worker.submit(Job {
                    path: path.to_owned(),
                    generation: self.generation,
                });
            }
        }
        if let Some(worker) = &self.worker {
            while let Ok((generation, content)) = worker.results.try_recv() {
                if generation == self.generation && self.selected.is_some() {
                    self.content = Some(content.upload(ui.ctx()));
                }
            }
        }

        let compact = ui.available_height() < 140.0;
        if !compact || path.is_none() {
            ui.label(fonts::heading(ui.ctx(), "Preview").size(17.0));
            ui.add_space(if compact { 4.0 } else { 8.0 });
        }
        let Some(path) = path else {
            notice(ui, Icon::Document, "Select a file to preview it.");
            return;
        };
        let title = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        ui.add(egui::Label::new(RichText::new(title.as_ref()).strong().size(14.0)).truncate())
            .on_hover_text(title.as_ref());
        let Some(content) = &self.content else {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                ui.label(RichText::new("Loading preview…").color(colors().muted));
            });
            return;
        };
        if let Some(bytes) = content.bytes {
            let mut details = byte_size(bytes);
            if let Body::Image {
                dimensions: [width, height],
                ..
            } = content.body
            {
                details = format!("{details}   ·   {width} × {height}");
            }
            ui.label(RichText::new(details).size(12.0).color(colors().muted));
        }
        ui.add_space(if compact { 4.0 } else { 9.0 });

        match &content.body {
            Body::Status(message) => notice(ui, Icon::Info, message),
            Body::Text { text, truncated } => {
                if *truncated {
                    ui.label(
                        RichText::new("Showing the first 32 KiB.")
                            .size(11.0)
                            .color(colors().muted),
                    );
                    ui.add_space(if compact { 1.0 } else { 4.0 });
                }
                if text.is_empty() {
                    notice(ui, Icon::Document, "This file is empty.");
                    return;
                }
                card()
                    .inner_margin(if compact { 5 } else { 10 })
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(("filewiz-preview-text", self.generation))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .monospace()
                                            .size(12.0)
                                            .color(colors().text),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            });
                    });
            }
            Body::Image { image, .. } => {
                card()
                    .inner_margin(if compact { 5 } else { 10 })
                    .show(ui, |ui| {
                        let original = image.size_vec2();
                        let bounds = vec2(ui.available_width(), ui.available_height().max(0.0));
                        let scale = (bounds.x / original.x).min(bounds.y / original.y).min(1.0);
                        if scale > 0.0 {
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Image::from_texture(image)
                                        .fit_to_exact_size(original * scale)
                                        .corner_radius(4.0),
                                );
                            });
                        }
                    });
            }
        }
    }
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(colors().bg)
        .stroke(Stroke::new(1.0_f32, colors().line))
        .corner_radius(8.0)
        .inner_margin(10)
}

fn notice(ui: &mut Ui, icon: Icon, message: &str) {
    card().show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(19.0, 19.0), egui::Sense::hover());
            icons::paint(ui.painter(), rect, icon, colors().accent, colors().accent);
            ui.add(
                egui::Label::new(RichText::new(message).color(colors().muted).size(12.0)).wrap(),
            );
        });
    });
}

struct Job {
    path: PathBuf,
    generation: u64,
}

struct Worker {
    pending: Arc<Mutex<Option<Job>>>,
    generation: Arc<AtomicU64>,
    wake: SyncSender<()>,
    results: Receiver<(u64, Content<ColorImage>)>,
}

impl Worker {
    fn start(ctx: Context) -> Self {
        let pending = Arc::new(Mutex::new(None::<Job>));
        let generation = Arc::new(AtomicU64::new(0));
        let thread_pending = Arc::clone(&pending);
        let thread_generation = Arc::clone(&generation);
        let (wake, requests) = mpsc::sync_channel(1);
        let (send, results) = mpsc::channel();
        std::thread::spawn(move || {
            while requests.recv().is_ok() {
                let job = thread_pending.lock().unwrap().take();
                let Some(job) = job else { continue };
                let cancelled = || thread_generation.load(Ordering::Acquire) != job.generation;
                if !cancelled() {
                    let content = load(&job.path, PANE, cancelled);
                    if !cancelled() {
                        if send.send((job.generation, content)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                }
            }
        });
        Self {
            pending,
            generation,
            wake,
            results,
        }
    }

    fn submit(&self, job: Job) {
        self.generation.store(job.generation, Ordering::Release);
        *self.pending.lock().unwrap() = Some(job);
        let _ = self.wake.try_send(());
    }
}

pub(super) struct Content<T> {
    bytes: Option<u64>,
    pub(super) body: Body<T>,
}

pub(super) enum Body<T> {
    Text { text: String, truncated: bool },
    Image { image: T, dimensions: [u32; 2] },
    Status(&'static str),
}

impl Content<ColorImage> {
    fn upload(self, ctx: &Context) -> Content<TextureHandle> {
        let body = match self.body {
            Body::Text { text, truncated } => Body::Text { text, truncated },
            Body::Image { image, dimensions } => Body::Image {
                image: ctx.load_texture("filewiz-preview", image, egui::TextureOptions::LINEAR),
                dimensions,
            },
            Body::Status(status) => Body::Status(status),
        };
        Content {
            bytes: self.bytes,
            body,
        }
    }
}

pub(super) fn load(
    path: &Path,
    bounds: Bounds,
    cancelled: impl Fn() -> bool,
) -> Content<ColorImage> {
    let (local, metadata, handles) = match local_file(path, &cancelled) {
        Ok(parts) => parts,
        Err(message) => {
            return Content {
                bytes: None,
                body: Body::Status(message),
            };
        }
    };
    let bytes = metadata.len();
    let body =
        read_content(&local, bytes, handles, bounds, &cancelled).unwrap_or_else(Body::Status);
    Content {
        bytes: Some(bytes),
        body,
    }
}

#[cfg(windows)]
fn local_file(
    path: &Path,
    cancelled: &impl Fn() -> bool,
) -> Result<(PathBuf, Metadata, Vec<File>), &'static str> {
    const LOCAL_ONLY: &str = "Preview is available for regular files on local fixed drives.";
    const UNAVAILABLE: &str = "This file is no longer available for preview.";
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(LOCAL_ONLY);
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(LOCAL_ONLY);
    };
    if components.next() != Some(Component::RootDir) {
        return Err(LOCAL_ONLY);
    }
    let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err(LOCAL_ONLY);
    }

    // Open each component without following reparse points. Keep the handles
    // without delete sharing until the data handle is open, so a checked
    // directory cannot be replaced by a junction while traversing the path.
    let mut local = PathBuf::from(OsString::from_wide(&[
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        root[0],
        root[1],
        root[2],
    ]));
    let mut handles = Vec::new();
    let mut components = components.peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(LOCAL_ONLY);
        };
        if cancelled()
            || handles.len() >= 128
            || name
                .encode_wide()
                .any(|unit| matches!(unit, 0 | 47 | 58 | 92))
        {
            return Err(UNAVAILABLE);
        }
        local.push(name);
        let handle = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(SAFE_OPEN_FLAGS | FILE_FLAG_BACKUP_SEMANTICS)
            .open(&local)
            .map_err(|_| UNAVAILABLE)?;
        let metadata = handle.metadata().map_err(|_| UNAVAILABLE)?;
        if metadata.file_attributes() & SKIP_ATTRIBUTES != 0 {
            return Err("Linked, offline, and cloud files are skipped.");
        }
        handles.push(handle);
        if components.peek().is_none() {
            return if metadata.is_file() {
                Ok((local, metadata, handles))
            } else {
                Err(LOCAL_ONLY)
            };
        }
        if !metadata.is_dir() {
            return Err(LOCAL_ONLY);
        }
    }
    Err(LOCAL_ONLY)
}

pub(super) enum Kind {
    Text,
    Image(ImageFormat),
}

pub(super) fn kind(path: &Path) -> Option<Kind> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some(Kind::Image(ImageFormat::Png)),
        "jpg" | "jpeg" | "jpe" => Some(Kind::Image(ImageFormat::Jpeg)),
        "txt" | "text" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl"
        | "toml" | "yaml" | "yml" | "xml" | "xaml" | "svg" | "ini" | "cfg" | "conf"
        | "properties" | "html" | "htm" | "css" | "scss" | "rs" | "c" | "h" | "cpp" | "hpp"
        | "cs" | "java" | "kt" | "go" | "swift" | "py" | "rb" | "php" | "js" | "mjs" | "cjs"
        | "ts" | "tsx" | "jsx" | "vue" | "svelte" | "ps1" | "psm1" | "bat" | "cmd" | "sh"
        | "bash" | "zsh" | "sql" | "lua" => Some(Kind::Text),
        "" => match path
            .file_name()
            .and_then(|value| value.to_str())?
            .to_ascii_lowercase()
            .as_str()
        {
            "readme" | "license" | "licence" | "notice" | "changelog" | "makefile"
            | "dockerfile" | ".gitignore" | ".gitattributes" | ".editorconfig" => Some(Kind::Text),
            _ => None,
        },
        _ => None,
    }
}

fn read_content(
    path: &Path,
    size: u64,
    handles: Vec<File>,
    bounds: Bounds,
    cancelled: &impl Fn() -> bool,
) -> Result<Body<ColorImage>, &'static str> {
    let kind = kind(path).ok_or("Preview supports text, PNG, and JPEG files.")?;
    let limit = match kind {
        Kind::Text => MAX_TEXT,
        Kind::Image(_) => bounds.file,
    };
    if matches!(kind, Kind::Image(_)) && size > limit as u64 {
        return Err(TOO_LARGE);
    }
    if cancelled() {
        return Err("Select a file to preview it.");
    }
    #[cfg(windows)]
    let file = {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(SAFE_OPEN_FLAGS)
            .open(path)
            .map_err(|_| "FileWiz could not read this file.")?;
        let metadata = file
            .metadata()
            .map_err(|_| "FileWiz could not read this file.")?;
        if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
            || metadata.file_attributes() & SKIP_ATTRIBUTES != 0
            || !metadata.is_file()
            || cancelled()
        {
            return Err("This file is no longer available for preview.");
        }
        file
    };
    #[cfg(target_os = "linux")]
    let file = open_data(path)?;
    drop(handles);
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "FileWiz could not read this file.")?;
    if cancelled() {
        return Err("Select a file to preview it.");
    }
    match kind {
        Kind::Text => {
            let truncated = bytes.len() > limit;
            bytes.truncate(limit);
            let text = decode_text(&bytes, truncated)
                .ok_or("This file does not look like plain UTF-8 or UTF-16 text.")?;
            Ok(Body::Text { text, truncated })
        }
        Kind::Image(format) => {
            if bytes.len() > limit {
                return Err(TOO_LARGE);
            }
            decode_image(&bytes, format, bounds)
        }
    }
}

fn decode_text(bytes: &[u8], truncated: bool) -> Option<String> {
    let text = if let Some(bytes) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(bytes, true, truncated)?
    } else if let Some(bytes) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(bytes, false, truncated)?
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) if truncated && error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
            }
            Err(_) => return None,
        };
        text.to_owned()
    };
    if text
        .chars()
        .any(|value| value.is_control() && !matches!(value, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn decode_utf16(bytes: &[u8], little_endian: bool, truncated: bool) -> Option<String> {
    let (units, trailing) = bytes.as_chunks::<2>();
    if !truncated && !trailing.is_empty() {
        return None;
    }
    let mut units: Vec<_> = units
        .iter()
        .map(|unit| {
            if little_endian {
                u16::from_le_bytes(*unit)
            } else {
                u16::from_be_bytes(*unit)
            }
        })
        .collect();
    if truncated
        && units
            .last()
            .is_some_and(|unit| (0xD800..=0xDBFF).contains(unit))
    {
        units.pop();
    }
    String::from_utf16(&units).ok()
}

const TOO_LARGE: &str = "This image is too large to preview.";

pub(super) fn decode_image(
    bytes: &[u8],
    format: ImageFormat,
    bounds: Bounds,
) -> Result<Body<ColorImage>, &'static str> {
    fn reader(bytes: &[u8], format: ImageFormat, bounds: Bounds) -> ImageReader<Cursor<&[u8]>> {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(bounds.edge);
        limits.max_image_height = Some(bounds.edge);
        limits.max_alloc = Some(bounds.memory);
        reader.limits(limits);
        reader
    }
    const CORRUPT: &str = "This image could not be decoded within the preview limits.";
    let (width, height) = reader(bytes, format, bounds)
        .into_dimensions()
        .map_err(|_| CORRUPT)?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > bounds.pixels {
        return Err("This image has too many pixels for preview.");
    }
    let (image, turned) = upright::decode(reader(bytes, format, bounds), bounds.memory, |image| {
        if width.max(height) > bounds.kept {
            image.thumbnail(bounds.kept, bounds.kept)
        } else {
            image
        }
    })
    .ok_or(CORRUPT)?;
    let image = image.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(Body::Image {
        image: ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
        dimensions: if turned {
            [height, width]
        } else {
            [width, height]
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_and_bom_marked_utf16() {
        assert_eq!(
            decode_text(b"\xef\xbb\xbfHello\r\nWiz", false).as_deref(),
            Some("Hello\nWiz")
        );
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'A', 0, 0xE9, 0], false).as_deref(),
            Some("Aé")
        );
        assert_eq!(
            decode_text(&[0xFE, 0xFF, 0, b'A', 0, 0xE9], false).as_deref(),
            Some("Aé")
        );
    }

    #[test]
    fn rejects_binary_and_only_allows_partial_characters_at_the_limit() {
        assert!(decode_text(b"PNG\0binary", false).is_none());
        assert!(decode_text(b"prefix\xc3", false).is_none());
        assert_eq!(decode_text(b"prefix\xc3", true).as_deref(), Some("prefix"));
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'A', 0, 0x3D, 0xD8], true).as_deref(),
            Some("A")
        );
    }

    #[test]
    fn decodes_a_small_png_and_rejects_non_image_bytes() {
        use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(&[255, 0, 0, 128], 1, 1, ExtendedColorType::Rgba8)
            .unwrap();
        let Ok(Body::Image { image, dimensions }) = decode_image(&png, ImageFormat::Png, PANE)
        else {
            panic!("valid PNG preview fixture was rejected");
        };
        assert_eq!(dimensions, [1, 1]);
        assert_eq!(image.pixels[0].a(), 128);
        assert!(decode_image(b"invalid image", ImageFormat::Jpeg, PANE).is_err());
    }
}
