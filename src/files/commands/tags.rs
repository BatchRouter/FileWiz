//! Tags are private to the FileWiz profile. No writes to files, shares or sidecars.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use wiz_base::folders::{self, Base};

use super::super::model::Tab;

type Records = BTreeMap<PathBuf, Tag>;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
pub(super) enum Hue {
    #[default]
    Green,
    Blue,
    Amber,
    Red,
    Violet,
    Pink,
}

impl Hue {
    pub(super) const ALL: [Self; 6] = [
        Self::Green,
        Self::Blue,
        Self::Amber,
        Self::Red,
        Self::Violet,
        Self::Pink,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Amber => "Amber",
            Self::Red => "Red",
            Self::Violet => "Violet",
            Self::Pink => "Pink",
        }
    }

    pub(super) fn color(self) -> Color32 {
        match self {
            Self::Green => Color32::from_rgb(44, 172, 115),
            Self::Blue => Color32::from_rgb(72, 143, 237),
            Self::Amber => Color32::from_rgb(236, 158, 36),
            Self::Red => Color32::from_rgb(231, 82, 77),
            Self::Violet => Color32::from_rgb(158, 107, 223),
            Self::Pink => Color32::from_rgb(225, 86, 155),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tag {
    pub label: String,
    pub hue: Hue,
}

impl Tag {
    pub(super) fn key(&self) -> String {
        self.label
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
    }

    pub(super) fn valid(&self) -> bool {
        !self.label.trim().is_empty()
            && self.label.chars().count() <= 32
            && self
                .label
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
    }
}

#[derive(Default)]
pub(super) struct Tags {
    file: Option<PathBuf>,
    entries: Records,
    changed: bool,
    isolated: bool,
}

impl Tags {
    pub(super) fn load(isolated: bool) -> Self {
        if isolated {
            return Self {
                isolated: true,
                ..Self::default()
            };
        }
        let file = folders::base(Base::Local).map(|p| p.join("FileWiz/tags.json"));
        let entries = file
            .as_deref()
            .and_then(|path| read(path).ok())
            .unwrap_or_default();
        Self {
            file,
            entries,
            ..Self::default()
        }
    }

    pub(super) fn get(&self, path: &Path) -> Option<&Tag> {
        self.entries.get(path)
    }

    pub(super) fn choices(&self) -> Vec<&Tag> {
        self.entries
            .values()
            .map(|tag| (tag.key(), tag))
            .collect::<BTreeMap<_, _>>()
            .into_values()
            .collect()
    }

    pub(super) fn reload(&mut self) -> Result<(), String> {
        if let Some(file) = &self.file {
            let fresh = read(file)?;
            if self.entries != fresh {
                self.entries = fresh;
                self.changed = true;
            }
        }
        Ok(())
    }

    /// Keep a window's edits local until the replacement succeeds. Merge the changes
    /// into the latest profile so tabs in different windows can tag different items.
    fn edit(&mut self, change: impl FnOnce(&mut Records)) -> Result<(), String> {
        if self.isolated {
            change(&mut self.entries);
        } else {
            let path = self
                .file
                .as_ref()
                .ok_or("FileWiz cannot find its local tags folder.")?;
            let parent = path
                .parent()
                .ok_or("The tag profile needs a parent folder.")?;
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create the tags folder ({e})."))?;
            let lock = fs::File::options()
                .create(true)
                .write(true)
                .truncate(false)
                .open(path.with_extension("lock"))
                .map_err(|e| format!("Could not open the tags lock ({e})."))?;
            lock.try_lock()
                .map_err(|_| "Another FileWiz window is saving tags. Try again.")?;
            let mut latest = read(path)?;
            change(&mut latest);
            let body = serde_json::to_vec(&latest)
                .map_err(|e| format!("Could not encode these tags ({e})."))?;
            wiz_base::save::replace(path, &body)
                .map_err(|e| format!("Could not save tags ({e})."))?;
            self.entries = latest;
        }
        self.changed = true;
        Ok(())
    }

    pub(super) fn assign(&mut self, paths: &[PathBuf], tag: Option<Tag>) -> Result<(), String> {
        if !paths
            .iter()
            .all(|path| path.is_absolute() && path.to_str().is_some())
        {
            return Err("FileWiz can only store tags for complete Unicode paths.".into());
        }
        self.edit(|entries| {
            if let Some(tag) = tag {
                entries.extend(paths.iter().cloned().map(|path| (path, tag.clone())));
            } else {
                for path in paths {
                    entries.remove(path);
                }
            }
        })
    }

    pub(super) fn rename(&mut self, changes: &[(PathBuf, PathBuf)]) -> Result<(), String> {
        if changes.is_empty()
            || (self.entries.is_empty()
                && (self.isolated || self.file.as_deref().is_none_or(|path| !path.exists())))
        {
            return Ok(());
        }
        self.edit(|entries| {
            // Derive every destination from the original map so a swap keeps both labels.
            let changes: BTreeMap<_, _> = changes
                .iter()
                .map(|(from, to)| (from.as_path(), to.as_path()))
                .collect();
            let moves: Vec<_> = entries
                .keys()
                .filter_map(|path| {
                    let from = path
                        .ancestors()
                        .find(|ancestor| changes.contains_key(ancestor))?;
                    let to = changes.get(from)?;
                    let rest = path.strip_prefix(from).ok()?;
                    let next = if rest.as_os_str().is_empty() {
                        to.to_path_buf()
                    } else {
                        to.join(rest)
                    };
                    Some((path.clone(), next))
                })
                .collect();
            let moved: Vec<_> = moves
                .into_iter()
                .filter_map(|(from, to)| entries.remove(&from).map(|tag| (to, tag)))
                .collect();
            entries.extend(moved);
        })
    }

    /// Associate tags only on a fresh directory listing or after edits. Filtering
    /// on each frame then costs a borrowed string comparison per visible item.
    pub(super) fn tag_rows(&self, tab: &mut Tab) {
        let Some(listing) = &mut tab.listing else {
            return;
        };
        for row in &mut listing.rows {
            row.tag = self.get(&row.entry.path).map(Tag::key);
        }
        if tab.filter.trim().starts_with('#') {
            let visible = listing
                .filtered(&tab.filter)
                .into_iter()
                .map(|row| row.entry.path.as_path())
                .collect::<std::collections::HashSet<_>>();
            tab.selection.retain(|p| visible.contains(p.as_path()));
            tab.anchor = tab.anchor.take().filter(|p| visible.contains(p.as_path()));
            tab.cursor = tab.cursor.take().filter(|p| visible.contains(p.as_path()));
            tab.reveal = None;
        }
    }

    pub(super) fn update(&mut self, tabs: &mut [Tab]) {
        if std::mem::take(&mut self.changed) {
            for tab in tabs {
                self.tag_rows(tab);
            }
        }
    }
}

fn read(path: &Path) -> Result<Records, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Records::new()),
        Err(error) => return Err(format!("Could not read the file tags ({error}).")),
    };
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("Could not read tags from {} ({error}).", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_edits_merge_and_invalid_data_is_left_intact() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let demo =
            std::env::temp_dir().join(format!("filewiz-tags-{}-{nonce}", std::process::id()));
        fs::create_dir(&demo).unwrap();
        let file = demo.join("tags.json");
        let mut a = Tags {
            file: Some(file.clone()),
            ..Default::default()
        };
        let mut b = Tags {
            file: Some(file.clone()),
            ..Default::default()
        };
        let paths = [demo.join("a"), demo.join("b")];
        let tag = Tag {
            label: "Draft".into(),
            hue: Hue::Amber,
        };
        a.assign(&paths[..1], Some(tag.clone())).unwrap();
        b.assign(&paths[1..], Some(tag.clone())).unwrap();
        a.reload().unwrap();
        assert!(paths.iter().all(|p| a.get(p) == Some(&tag)));
        fs::write(&file, b"{").unwrap();
        assert!(a.assign(&paths, None).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"{");
        fs::remove_file(file.with_extension("lock")).unwrap();
        fs::remove_file(file).unwrap();
        fs::remove_dir(demo).unwrap();
    }

    #[test]
    fn swapping_two_folders_keeps_their_children_tagged() {
        let mut tags = Tags::load(true);
        assert!(tags.file.is_none());
        let root = std::env::temp_dir();
        let a = root.join("a");
        let b = root.join("b");
        let one = a.join("one");
        let two = b.join("one");
        let tag = Tag {
            label: "Waiting for review".into(),
            hue: Hue::Violet,
        };
        tags.assign(std::slice::from_ref(&one), Some(tag.clone()))
            .unwrap();
        tags.assign(
            std::slice::from_ref(&two),
            Some(Tag {
                label: "Approved".into(),
                hue: Hue::Blue,
            }),
        )
        .unwrap();
        tags.rename(&[(a.clone(), b.clone()), (b, a)]).unwrap();
        assert_eq!(tags.get(&two).unwrap().key(), "waiting-for-review");
        assert_eq!(tags.get(&one).unwrap().key(), "approved");
        tags.assign(&[one.clone(), two.clone()], None).unwrap();
        assert!(tags.get(&one).is_none() && tags.get(&two).is_none());
    }
}
