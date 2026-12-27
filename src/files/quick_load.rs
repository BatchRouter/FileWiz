//! Reads what quick look shows, on a thread of its own. A new wish gives up the
//! one before.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, ColorImage, Context, TextureHandle};
#[cfg(target_os = "linux")]
use image::ImageFormat;

use super::preview::{self, Body};
use crate::archive::{self, Place, jobs};

#[cfg(target_os = "linux")]
#[path = "../linux/media.rs"]
mod media;

const MAX_COUNT: usize = 10_000;

/// What can be shown of an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Class {
    Folder,
    Picture,
    Text,
    Pdf,
    Video,
    Sound,
    Other,
}

pub(super) fn classify(path: &Path, folder: bool) -> Class {
    if folder {
        return Class::Folder;
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "pdf" => Class::Pdf,
        "mp4" | "m4v" | "mkv" | "mov" | "webm" | "avi" | "mpg" | "mpeg" | "ogv" | "wmv" => {
            Class::Video
        }
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" => Class::Sound,
        _ => match preview::kind(path) {
            Some(preview::Kind::Image(_)) => Class::Picture,
            Some(preview::Kind::Text) => Class::Text,
            None => Class::Other,
        },
    }
}

/// One thing to read: an item and, for a PDF, its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wish {
    pub path: PathBuf,
    pub class: Class,
    pub page: u32,
    pub hidden: bool,
    /// The longest side the viewer wants kept, to zoom into. 0 for quick look.
    pub detail: u32,
}

impl Wish {
    fn bounds(&self) -> preview::Bounds {
        match self.detail {
            0 => preview::LARGE,
            kept => preview::zoomable(kept),
        }
    }
}

pub(super) enum Found<T> {
    /// A picture and its size in pixels.
    Picture(T, [u32; 2]),
    Text {
        text: String,
        truncated: bool,
    },
    Folder {
        count: usize,
        more: bool,
    },
    /// A page of a PDF, and how many there are when the viewer asked.
    Page(T, Option<u32>),
    Frame(T),
    /// Seconds of sound, when the file says it.
    Sound(Option<u64>),
    /// Only its icon and facts.
    Nothing,
    Problem(&'static str),
    /// The page before was the last one.
    PastEnd,
}

impl<T> Found<T> {
    pub fn map<U>(self, upload: impl FnOnce(T) -> U) -> Found<U> {
        match self {
            Self::Picture(image, size) => Found::Picture(upload(image), size),
            Self::Page(image, pages) => Found::Page(upload(image), pages),
            Self::Frame(image) => Found::Frame(upload(image)),
            Self::Text { text, truncated } => Found::Text { text, truncated },
            Self::Folder { count, more } => Found::Folder { count, more },
            Self::Sound(seconds) => Found::Sound(seconds),
            Self::Nothing => Found::Nothing,
            Self::Problem(message) => Found::Problem(message),
            Self::PastEnd => Found::PastEnd,
        }
    }
}

pub(super) struct Loader {
    jobs: Sender<(u64, Wish)>,
    newest: Arc<AtomicU64>,
    results: Receiver<(u64, Wish, Found<ColorImage>)>,
    busy: Option<Wish>,
}

impl Loader {
    pub fn start(ctx: Context) -> Self {
        let (jobs, requests) = mpsc::channel::<(u64, Wish)>();
        let (send, results) = mpsc::channel();
        let newest = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&newest);
        // The thread ends when the loader is dropped and its channel closes.
        let requests = Mutex::new(requests);
        std::thread::spawn(move || {
            let Ok(requests) = requests.lock() else {
                return;
            };
            while let Ok((generation, wish)) = requests.recv() {
                let cancelled = || seen.load(Ordering::Acquire) != generation;
                if cancelled() {
                    continue;
                }
                let found = read(&wish, &cancelled);
                if !cancelled() {
                    if send.send((generation, wish, found)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Self {
            jobs,
            newest,
            results,
            busy: None,
        }
    }

    /// Gives up what is being read when nobody waits for it any more, which
    /// also stops a program that reads it.
    pub fn keep(&mut self, wanted: &[Wish]) {
        if self
            .busy
            .as_ref()
            .is_some_and(|wish| !wanted.contains(wish))
        {
            self.newest.fetch_add(1, Ordering::AcqRel);
            self.busy = None;
        }
    }

    /// Reads this next, unless it is being read already.
    pub fn want(&mut self, wish: Wish) {
        if self.busy.as_ref() == Some(&wish) {
            return;
        }
        let generation = self.newest.fetch_add(1, Ordering::AcqRel) + 1;
        if self.jobs.send((generation, wish.clone())).is_ok() {
            self.busy = Some(wish);
        }
    }

    pub fn take(&mut self) -> Option<(Wish, Found<ColorImage>)> {
        while let Ok((generation, wish, found)) = self.results.try_recv() {
            if generation == self.newest.load(Ordering::Acquire) {
                self.busy = None;
                return Some((wish, found));
            }
        }
        None
    }
}

/// What was read and is still wanted: the shown item and the ones beside it.
pub(super) struct Shelf {
    seen: Vec<(Wish, Found<TextureHandle>)>,
    loader: Loader,
}

impl Shelf {
    pub fn new(ctx: Context) -> Self {
        Self {
            seen: Vec::new(),
            loader: Loader::start(ctx),
        }
    }

    pub fn found(&self, path: &Path, page: u32) -> Option<&Found<TextureHandle>> {
        self.seen
            .iter()
            .find(|(wish, _)| wish.path == path && wish.page == page)
            .map(|(_, found)| found)
    }

    /// Drops what was read of a file that has changed.
    pub fn forget(&mut self, path: &Path) {
        self.seen.retain(|(wish, _)| wish.path != path);
        self.loader.keep(&[]);
    }

    /// Reads what is shown and then what is beside it, and lets go of
    /// everything else. `true` when the shown page is past the last one.
    pub fn read(&mut self, ctx: &Context, current: Wish, beside: Vec<Wish>) -> bool {
        let mut past_end = false;
        let mut wanted = vec![current.clone()];
        wanted.extend(beside);
        while let Some((wish, found)) = self.loader.take() {
            if matches!(found, Found::PastEnd) {
                past_end |= wish == current;
            } else if wanted.contains(&wish) {
                // Smaller copies keep a large photo smooth when it is fitted.
                let options = egui::TextureOptions {
                    mipmap_mode: (wish.detail > 0).then_some(egui::TextureFilter::Linear),
                    ..egui::TextureOptions::LINEAR
                };
                let found = found.map(|image| ctx.load_texture("filewiz-quick", image, options));
                self.seen.push((wish, found));
            }
        }
        self.seen.retain(|(wish, _)| wanted.contains(wish));
        self.loader.keep(&wanted);
        let missing = wanted
            .into_iter()
            .find(|wish| self.seen.iter().all(|(seen, _)| seen != wish));
        if let Some(wish) = missing.filter(|wish| !(past_end && *wish == current)) {
            self.loader.want(wish);
        }
        past_end
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        // Gives up what is being read, and stops a program that reads it.
        self.newest.fetch_add(1, Ordering::AcqRel);
    }
}

/// Shows a file of an archive through a copy of it, for pictures and text.
fn read_inside(place: &Place, wish: &Wish, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    let index = match jobs::list(&place.archive, cancelled) {
        Ok(index) => index,
        Err(message) => return Found::Problem(message),
    };
    match wish.class {
        Class::Folder => {
            let names = index.folder(&place.inner);
            Found::Folder {
                count: names.map_or(0, |names| names.len()),
                more: false,
            }
        }
        Class::Picture | Class::Text => {
            let size = index.node(&place.inner).map_or(0, |node| node.size);
            if size > preview::LARGE.file() {
                return Found::Problem("This file is too large to show.");
            }
            match jobs::take_out(&place.archive, &place.inner, cancelled) {
                Ok(copy) => read_file(
                    &Wish {
                        path: copy,
                        ..wish.clone()
                    },
                    cancelled,
                ),
                Err(archive::LOCKED) => {
                    Found::Problem("This is locked. Open it to enter the password.")
                }
                Err(message) => Found::Problem(message),
            }
        }
        _ => Found::Nothing,
    }
}

fn read(wish: &Wish, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    match archive::split(&wish.path) {
        Some(place) if !place.inner.is_empty() => read_inside(&place, wish, cancelled),
        _ => read_file(wish, cancelled),
    }
}

fn read_file(wish: &Wish, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    match wish.class {
        Class::Folder => count(&wish.path, wish.hidden, cancelled),
        Class::Picture | Class::Text => {
            match preview::load(&wish.path, wish.bounds(), cancelled).body {
                Body::Text { text, truncated } => Found::Text { text, truncated },
                Body::Image { image, dimensions } => Found::Picture(image, dimensions),
                Body::Status(message) => Found::Problem(message),
            }
        }
        #[cfg(target_os = "linux")]
        Class::Pdf => pdf(wish, cancelled),
        #[cfg(target_os = "linux")]
        Class::Video => video(&wish.path, wish.bounds(), cancelled),
        #[cfg(target_os = "linux")]
        Class::Sound => Found::Sound(sound_length(&wish.path, cancelled)),
        _ => Found::Nothing,
    }
}

/// A file that the reader would open: not a link and not one in the cloud.
#[cfg(target_os = "linux")]
fn openable(path: &Path, cancelled: &impl Fn() -> bool) -> Result<PathBuf, &'static str> {
    preview::local_file(path, cancelled).map(|(local, ..)| local)
}

#[cfg(target_os = "linux")]
fn picture(png: &[u8], bounds: preview::Bounds) -> Result<ColorImage, &'static str> {
    match preview::decode_image(png, ImageFormat::Png, bounds)? {
        Body::Image { image, .. } => Ok(image),
        _ => Err("No picture could be made of this file."),
    }
}

#[cfg(target_os = "linux")]
fn pdf(wish: &Wish, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    const CANNOT: &str = "A PDF cannot be shown here.";
    let path = match openable(&wish.path, cancelled) {
        Ok(path) => path,
        Err(message) => return Found::Problem(message),
    };
    let zoomed = wish.detail > 0;
    let side = if zoomed { 2400 } else { 1600 };
    match media::pdf_page(&path, wish.page, side, cancelled) {
        Ok(png) => picture(&png, wish.bounds()).map_or_else(Found::Problem, |image| {
            let pages = zoomed.then(|| media::pdf_pages(&path, cancelled)).flatten();
            Found::Page(image, pages)
        }),
        Err(media::Stop::Missing) => {
            Found::Problem("Showing a PDF needs a program that is not installed.")
        }
        Err(media::Stop::Failed) if wish.page > 1 => Found::PastEnd,
        Err(media::Stop::TooSlow) => Found::Problem("This page takes too long to show."),
        Err(_) => Found::Problem(CANNOT),
    }
}

#[cfg(target_os = "linux")]
fn video(path: &Path, bounds: preview::Bounds, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    let Ok(path) = openable(path, cancelled) else {
        return Found::Nothing;
    };
    media::video_picture(&path, cancelled)
        .ok()
        .and_then(|png| picture(&png, bounds).ok())
        .map_or(Found::Nothing, Found::Frame)
}

#[cfg(target_os = "linux")]
fn sound_length(path: &Path, cancelled: &impl Fn() -> bool) -> Option<u64> {
    use std::io::Read;
    let path = openable(path, cancelled).ok()?;
    let file = preview::open_data(&path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut head = Vec::new();
    file.take(4096).read_to_end(&mut head).ok()?;
    seconds(&head, size)
}

/// The length that the start of a WAV or FLAC file states. Other kinds would
/// have to be read through.
#[cfg(any(target_os = "linux", test))]
fn seconds(head: &[u8], size: u64) -> Option<u64> {
    let number = |at: usize, bytes: usize| -> Option<u64> {
        let part = head.get(at..at + bytes)?;
        Some(part.iter().rev().fold(0, |sum, &b| sum << 8 | u64::from(b)))
    };
    if head.starts_with(b"fLaC") {
        // The first block is always the one about the stream.
        let part = head.get(18..26)?;
        let bits = u64::from_be_bytes(part.try_into().ok()?);
        let (rate, samples) = (bits >> 44, bits & 0xF_FFFF_FFFF);
        return (rate > 0 && samples > 0).then(|| samples / rate);
    }
    if !head.starts_with(b"RIFF") || head.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut rate) = (12, 0);
    loop {
        let name = head.get(at..at + 4)?;
        let length = number(at + 4, 4)?;
        if name == b"fmt " {
            rate = number(at + 16, 4)?;
        } else if name == b"data" {
            let here = size.saturating_sub(at as u64 + 8);
            return (rate > 0).then(|| length.min(here) / rate);
        }
        at = at.checked_add(8 + usize::try_from(length + length % 2).ok()?)?;
    }
}

/// How many items a folder holds, as its own list would show them.
fn count(path: &Path, hidden: bool, cancelled: &impl Fn() -> bool) -> Found<ColorImage> {
    const UNREADABLE: &str = "This folder cannot be read.";
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() && !recalls(&metadata) => {}
        Ok(_) => return Found::Problem("Links and cloud folders are not looked into."),
        Err(_) => return Found::Problem(UNREADABLE),
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return Found::Problem(UNREADABLE);
    };
    let mut count = 0;
    for entry in entries {
        if cancelled() {
            break;
        }
        let Ok(entry) = entry else { continue };
        if !hidden && is_hidden(&entry) {
            continue;
        }
        if count == MAX_COUNT {
            return Found::Folder { count, more: true };
        }
        count += 1;
    }
    Found::Folder { count, more: false }
}

#[cfg(windows)]
fn recalls(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Offline, a reparse point, or fetched when opened or read.
    metadata.file_attributes() & (0x1000 | 0x400 | 0x0004_0000 | 0x0040_0000) != 0
}

#[cfg(not(windows))]
fn recalls(_: &std::fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Hidden or system, which the list leaves out.
    entry
        .metadata()
        .is_ok_and(|metadata| metadata.file_attributes() & (0x2 | 0x4) != 0)
}

#[cfg(not(windows))]
fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, Instant};

    #[test]
    fn each_kind_of_item_gets_its_own_view() {
        let of = |name: &str| classify(Path::new(name), false);
        assert_eq!(of("a.JPG"), Class::Picture);
        assert_eq!(of("notes.md"), Class::Text);
        assert_eq!(of("a.pdf"), Class::Pdf);
        assert_eq!(of("a.mkv"), Class::Video);
        assert_eq!(of("a.flac"), Class::Sound);
        assert_eq!(of("a.bin"), Class::Other);
        assert_eq!(classify(Path::new("a.pdf"), true), Class::Folder);
    }

    #[test]
    fn wav_and_flac_say_how_long_they_are() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        wav.extend([1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x80, 0x3E, 0, 0, 2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(32_000_u32.to_le_bytes());
        assert_eq!(seconds(&wav, 32_044), Some(2));
        // A file that was cut off is as long as what is there.
        assert_eq!(seconds(&wav, 16_044), Some(1));
        let mut flac = b"fLaC\0\0\0\x22".to_vec();
        flac.extend([0; 10]);
        flac.extend(((44_100_u64 << 44) | (44_100 * 3)).to_be_bytes());
        assert_eq!(seconds(&flac, 100), Some(3));
        assert_eq!(seconds(b"ID3", 3), None);
        assert_eq!(seconds(b"RIFF\0\0\0\0WAVEfmt \xff\xff\xff\xff", 20), None);
    }

    #[test]
    fn the_newest_wish_wins_and_a_folder_is_counted() {
        let base = std::env::temp_dir().join(format!("filewiz-quick-{}", std::process::id()));
        fs::create_dir_all(base.join("folder")).unwrap();
        for name in ["one", "two", ".hidden"] {
            fs::write(base.join("folder").join(name), "").unwrap();
        }
        let wish = |path: PathBuf, hidden| Wish {
            path,
            class: Class::Folder,
            page: 1,
            hidden,
            detail: 0,
        };
        let mut loader = Loader::start(Context::default());
        loader.want(wish(base.clone(), false));
        loader.want(wish(base.join("folder"), false));
        let until = Instant::now() + Duration::from_secs(5);
        let (seen, found) = loop {
            if let Some(result) = loader.take() {
                break result;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(seen.path, base.join("folder"));
        // A dot hides a file everywhere but on Windows.
        let shown = if cfg!(windows) { 3 } else { 2 };
        assert!(matches!(found, Found::Folder { count, more: false } if count == shown));
        assert!(matches!(
            count(&base.join("folder"), true, &|| false),
            Found::Folder { count: 3, .. }
        ));
        assert!(matches!(
            count(&base.join("gone"), true, &|| false),
            Found::Problem(_)
        ));
        fs::remove_dir_all(base).unwrap();
    }
}
