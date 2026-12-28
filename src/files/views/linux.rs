//! Resolve freedesktop MIME icons without passing document paths to a process.
use eframe::egui::ColorImage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Default)]
struct Theme {
    folders: Vec<PathBuf>,
    mime: HashMap<String, String>,
}

fn read_text(path: &Path) -> Option<String> {
    let info = path.metadata().ok()?;
    if !info.is_file() || info.len() > 2_000_000 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn theme() -> Theme {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|p| p.join(".config")));
    let active = config
        .and_then(|folder| read_text(&folder.join("gtk-3.0/settings.ini")))
        .and_then(|settings| {
            settings.lines().find_map(|line| {
                let (k, v) = line.split_once('=')?;
                (k.trim() == "gtk-icon-theme-name").then(|| v.trim().trim_matches('"').to_owned())
            })
        })
        .filter(|s| !s.contains('/') && !s.starts_with('.'));
    let mut roots: Vec<PathBuf> = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|p| p.join(".local/share")))
        .into_iter()
        .collect();
    if let Some(paths) = std::env::var_os("XDG_DATA_DIRS") {
        roots.extend(
            std::env::split_paths(&paths)
                .filter(|p| p.is_absolute())
                .take(16),
        );
    }
    roots.extend([
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/share"),
    ]);
    let mut theme = Theme::default();
    for root in &roots {
        if let Some(globs) = read_text(&root.join("mime/globs2")) {
            for line in globs.lines() {
                let mut fields = line.split(':');
                let (_, Some(mime), Some(pattern)) = (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                let Some(ext) = pattern.strip_prefix("*.") else {
                    continue;
                };
                let name = mime.replace('/', "-");
                if name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '_' | '.'))
                {
                    theme.mime.entry(ext.to_ascii_lowercase()).or_insert(name);
                }
            }
        }
    }
    for name in active
        .as_deref()
        .into_iter()
        .chain(["Adwaita", "hicolor", "Yaru"])
    {
        for root in &roots {
            for size in ["48x48", "64x64", "32x32", "24x24", "16x16", "96x96"] {
                let path = root.join("icons").join(name).join(size);
                if path.is_dir() && !theme.folders.contains(&path) {
                    theme.folders.push(path);
                }
            }
        }
    }
    theme
}

fn read_icon(path: &Path) -> Option<ColorImage> {
    let info = path.metadata().ok()?;
    if !info.is_file() || info.len() > 512 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(192);
    limits.max_image_height = Some(192);
    limits.max_alloc = Some(2 * 1024 * 1024);
    reader.limits(limits);
    let pixels = reader.decode().ok()?.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

pub(super) fn icon(ext: Option<&str>) -> Option<ColorImage> {
    static THEME: OnceLock<Theme> = OnceLock::new();
    let theme = THEME.get_or_init(theme);
    let Some(ext) = ext else {
        return theme
            .folders
            .iter()
            .find_map(|dir| read_icon(&dir.join("places/folder.png")));
    };
    let mime = theme
        .mime
        .get(ext)
        .map(String::as_str)
        .unwrap_or("application-octet-stream");
    let category = mime.split('-').next().unwrap_or("application");
    for name in [
        mime.to_owned(),
        format!("{category}-x-generic"),
        "text-x-generic".into(),
    ] {
        if let Some(image) = theme
            .folders
            .iter()
            .find_map(|dir| read_icon(&dir.join(format!("mimetypes/{name}.png"))))
        {
            return Some(image);
        }
    }
    None
}
