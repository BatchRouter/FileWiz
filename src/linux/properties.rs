//! The Properties dialog. Folder sizes are counted off the paint thread.
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText, vec2};
use wiz_ui::{Product, fonts};

use super::model::byte_size;

#[derive(Clone, Default)]
struct Details {
    /// Label and value, in the order shown.
    rows: Vec<(&'static str, String)>,
    contents: Option<Contents>,
    error: Option<String>,
    done: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Contents {
    files: u64,
    folders: u64,
    bytes: u64,
    unreadable: u64,
}

/// A dialog with the details of one item, for any window of the suite.
pub struct Properties {
    path: PathBuf,
    details: Arc<Mutex<Details>>,
    closed: Arc<AtomicBool>,
    started: bool,
}

impl Drop for Properties {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

impl Properties {
    pub fn open(path: PathBuf) -> Self {
        Self {
            path,
            details: Arc::default(),
            closed: Arc::default(),
            started: false,
        }
    }

    fn start(&self, ctx: &egui::Context) {
        let path = self.path.clone();
        let details = self.details.clone();
        let closed = self.closed.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let update = |change: &dyn Fn(&mut Details)| {
                if let Ok(mut details) = details.lock() {
                    change(&mut details);
                }
                ctx.request_repaint();
            };
            match describe(&path) {
                Ok((rows, is_dir)) => {
                    update(&|details| details.rows = rows.clone());
                    if is_dir {
                        let mut shown = Instant::now();
                        let contents = count(&path, &closed, |contents| {
                            if shown.elapsed() > Duration::from_millis(100) {
                                shown = Instant::now();
                                update(&|details| details.contents = Some(contents));
                            }
                        });
                        update(&|details| details.contents = Some(contents));
                    }
                }
                Err(error) => update(&|details| details.error = Some(error.clone())),
            }
            update(&|details| details.done = true);
        });
    }

    /// False once the dialog is closed.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        // Starting here gives the thread a context to repaint.
        if !std::mem::replace(&mut self.started, true) {
            self.start(ctx);
        }
        let details = self
            .details
            .lock()
            .map(|details| details.clone())
            .unwrap_or_default();
        let colors = wiz_ui::theme::current(Product::FileWiz);
        let mut close = false;
        let dialog = egui::Modal::new(egui::Id::new("filewiz-properties")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(fonts::heading(ui.ctx(), "Properties").size(19.0));
            ui.add_space(9.0);
            if let Some(error) = &details.error {
                ui.label(error);
            }
            egui::Grid::new("filewiz-property-rows")
                .num_columns(2)
                .spacing(vec2(16.0, 7.0))
                .show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, label: &str, value: &str| {
                        ui.label(RichText::new(label).color(colors.muted));
                        ui.add(egui::Label::new(value).wrap().selectable(true));
                        ui.end_row();
                    };
                    for (label, value) in &details.rows {
                        row(ui, label, value);
                    }
                    if let Some(contents) = details.contents {
                        let counting = if details.done { "" } else { " (counting…)" };
                        row(
                            ui,
                            "Contains",
                            &format!("{}{counting}", summary(contents.files, contents.folders)),
                        );
                        row(
                            ui,
                            "Size",
                            &format!("{}{counting}", size_text(contents.bytes)),
                        );
                        if contents.unreadable > 0 {
                            row(
                                ui,
                                "Not counted",
                                &format!("{} that could not be read", contents.unreadable),
                            );
                        }
                    }
                });
            ui.add_space(13.0);
            close = ui.button("Close").clicked();
        });
        !close && !dialog.should_close()
    }
}

type Rows = Vec<(&'static str, String)>;

fn describe(path: &Path) -> Result<(Rows, bool), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Couldn’t read the properties. {error}"))?;
    let kind = metadata.file_type();
    let mut rows = vec![(
        "Name",
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned(),
    )];
    let name = if kind.is_dir() {
        "Folder"
    } else if kind.is_symlink() {
        "Link"
    } else if kind.is_file() {
        "File"
    } else {
        "Special file (device, pipe or socket)"
    };
    rows.push(("Type", name.to_owned()));
    if let Some(parent) = path.parent() {
        rows.push(("Location", parent.to_string_lossy().into_owned()));
    }
    if kind.is_symlink() {
        let target =
            fs::read_link(path).map_err(|error| format!("Couldn’t read the link. {error}"))?;
        rows.push(("Points to", target.to_string_lossy().into_owned()));
    } else if kind.is_file() {
        rows.push(("Size", size_text(metadata.len())));
    }
    rows.push(("Modified", crate::native::date_label(metadata.mtime())));
    rows.push(("Permissions", permissions(metadata.mode())));
    rows.push((
        "Owner",
        format!(
            "{} : {}",
            account("/etc/passwd", metadata.uid()),
            account("/etc/group", metadata.gid())
        ),
    ));
    Ok((rows, kind.is_dir()))
}

/// Counts a folder without following links or entering other file systems.
fn count(folder: &Path, closed: &AtomicBool, mut progress: impl FnMut(Contents)) -> Contents {
    let mut contents = Contents::default();
    let device = fs::symlink_metadata(folder).map_or(0, |metadata| metadata.dev());
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        if closed.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            contents.unreadable += 1;
            continue;
        };
        for entry in entries {
            let Ok((path, metadata)) =
                entry.and_then(|entry| Ok((entry.path(), entry.metadata()?)))
            else {
                contents.unreadable += 1;
                continue;
            };
            if metadata.is_dir() {
                contents.folders += 1;
                if metadata.dev() == device {
                    pending.push(path);
                }
            } else {
                contents.files += 1;
                contents.bytes += metadata.len();
            }
        }
        progress(contents);
    }
    contents
}

fn summary(files: u64, folders: u64) -> String {
    let word =
        |count, one: &str, many: &str| format!("{count} {}", if count == 1 { one } else { many });
    format!(
        "{}, {}",
        word(files, "file", "files"),
        word(folders, "folder", "folders")
    )
}

fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        byte_size(bytes)
    } else {
        format!("{} ({bytes} bytes)", byte_size(bytes))
    }
}

/// Like `rwxr-xr-x (755)`.
fn permissions(mode: u32) -> String {
    let letters: String = (0..9)
        .map(|bit| {
            if mode & (0o400 >> bit) != 0 {
                ['r', 'w', 'x'][bit % 3]
            } else {
                '-'
            }
        })
        .collect();
    format!("{letters} ({:o})", mode & 0o7777)
}

/// Looks the ID up in a local account file; network accounts show as numbers.
fn account(file: &str, id: u32) -> String {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let mut fields = line.split(':');
                let name = fields.next()?;
                (fields.nth(1)?.parse() == Ok(id)).then(|| name.to_owned())
            })
        })
        .unwrap_or_else(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_counted_without_following_links() {
        let folder = std::env::temp_dir().join(format!("filewiz-count-{}", std::process::id()));
        fs::create_dir_all(folder.join("a/b")).unwrap();
        fs::write(folder.join("a/b/file"), "12345").unwrap();
        std::os::unix::fs::symlink("..", folder.join("a/loop")).unwrap();
        let contents = count(&folder, &AtomicBool::new(false), |_| {});
        assert_eq!(
            contents,
            Contents {
                files: 2,
                folders: 2,
                bytes: 7,
                unreadable: 0
            }
        );
        assert_eq!(permissions(0o100754), "rwxr-xr-- (754)");
        fs::remove_dir_all(folder).unwrap();
    }
}
