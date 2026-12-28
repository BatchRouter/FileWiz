//! Only request visible items. Two bounded workers keep image decoding and system
//! icon lookups off the render thread, including on slow or disconnected mounts.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender};

use super::super::{model::Row, preview};
use crate::catalog::Kind;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

const CACHE: usize = 192;
const QUEUE: usize = 24;
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Key {
    Photo(PathBuf, u64, u64),
    Folder,
    Association(String),
}

impl Key {
    fn load(&self) -> Option<ColorImage> {
        match self {
            Self::Photo(path, ..) => match preview::load(path, preview::THUMBNAIL, || false).body {
                preview::Body::Image { image, .. } => Some(image),
                _ => None,
            },
            Self::Folder => platform::icon(None),
            Self::Association(extension) => platform::icon(Some(extension)),
        }
    }

    fn from_row(row: &Row, thumbnail: bool) -> Self {
        let path = &row.entry.path;
        if row.entry.kind == Kind::Folder {
            return Self::Folder;
        }
        if thumbnail
            && row.bytes <= preview::THUMBNAIL.file()
            && matches!(preview::kind(path), Some(preview::Kind::Image(_)))
        {
            return Self::Photo(path.clone(), row.modified, row.bytes);
        }
        // Query by association. A crafted path must never be treated as a
        // command, shortcut, network name, or a request for file contents.
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| {
                s.len() <= 32
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
            })
            .unwrap_or("")
            .to_ascii_lowercase();
        Self::Association(ext)
    }
}

struct Queue {
    requests: SyncSender<Key>,
    results: Receiver<(Key, Option<ColorImage>)>,
    pending: HashSet<Key>,
}

impl Queue {
    fn start(ctx: &Context) -> Option<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Key>(QUEUE);
        let (send, results) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("filewiz-art".into())
            .spawn(move || {
                #[cfg(windows)]
                let _apartment = platform::Apartment::new();
                for key in jobs {
                    let image = key.load();
                    if send.send((key, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self {
            requests,
            results,
            pending: HashSet::new(),
        })
    }
}

#[derive(Default)]
pub(in crate::files) struct Pictures {
    icons: Option<Queue>,
    photos: Option<Queue>,
    cache: HashMap<Key, (u64, Option<TextureHandle>)>,
    tick: u64,
    requested: usize,
}

impl Pictures {
    pub fn poll(&mut self, ctx: &Context) {
        self.tick = self.tick.wrapping_add(1);
        self.requested = 0;
        for queue in [&mut self.icons, &mut self.photos].into_iter().flatten() {
            while let Ok((key, result)) = queue.results.try_recv() {
                queue.pending.remove(&key);
                let texture = result.map(|pixels| {
                    ctx.load_texture("filewiz-list-art", pixels, TextureOptions::LINEAR)
                });
                if self.cache.len() >= CACHE
                    && let Some(old) = self
                        .cache
                        .iter()
                        .min_by_key(|(_, (age, _))| *age)
                        .map(|(key, _)| key.clone())
                {
                    self.cache.remove(&old);
                }
                self.cache.insert(key, (self.tick, texture));
            }
        }
    }

    pub fn get(&mut self, ctx: &Context, row: &Row, thumbnail: bool) -> Option<TextureHandle> {
        let key = Key::from_row(row, thumbnail);
        // A very large monitor can show more tiles than the entire cache.
        // Leave the excess as placeholders instead of decoding them in a loop.
        if self.requested >= CACHE && matches!(key, Key::Photo(..)) {
            return None;
        }
        self.requested += 1;
        if let Some((age, texture)) = self.cache.get_mut(&key) {
            *age = self.tick;
            return texture.clone();
        }
        let queue = if matches!(key, Key::Photo(..)) {
            &mut self.photos
        } else {
            &mut self.icons
        };
        if queue.is_none() {
            *queue = Queue::start(ctx);
        }
        let worker = queue.as_mut()?;
        if worker.pending.len() < QUEUE
            && !worker.pending.contains(&key)
            && worker.requests.try_send(key.clone()).is_ok()
        {
            worker.pending.insert(key);
        }
        None
    }
}
