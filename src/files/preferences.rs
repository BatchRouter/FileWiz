use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const FAVORITES_LIMIT: usize = 24;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub favorites: Vec<PathBuf>,
    pub show_preview: bool,
    pub show_hidden: bool,
    pub compact: bool,
    #[serde(skip)]
    profile: Option<PathBuf>,
    /// The switches as last read or saved, to tell which ones this window changed.
    #[serde(skip)]
    stored: [bool; 3],
}

impl Preferences {
    pub fn load(verify: bool) -> Self {
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        #[cfg(target_os = "linux")]
        let base = crate::native::xdg("XDG_CONFIG_HOME", ".config");
        let profile = base.map(|path| path.join("FileWiz").join("settings.json"));
        Self::load_profile(profile, verify)
    }

    fn load_profile(profile: Option<PathBuf>, verify: bool) -> Self {
        if verify {
            return Self::default();
        }
        let mut settings = profile.as_deref().and_then(Self::read).unwrap_or_default();
        settings.stored = settings.switches();
        settings.profile = profile;
        settings
    }

    fn read(profile: &Path) -> Option<Self> {
        let bytes = fs::read(profile).ok()?;
        let mut settings: Self = serde_json::from_slice(&bytes).ok()?;
        // Old favorites can point to drives or shares that are offline.
        // Deduplicate and validate their shape without looking them up.
        let loaded = std::mem::take(&mut settings.favorites);
        for path in loaded {
            if settings.favorites.len() == FAVORITES_LIMIT {
                break;
            }
            if valid_path(&path) && !settings.is_favorite(&path) {
                settings.favorites.push(path);
            }
        }
        Some(settings)
    }

    fn switches(&self) -> [bool; 3] {
        [self.show_preview, self.show_hidden, self.compact]
    }

    pub fn save(&mut self) -> Result<(), String> {
        self.store(|_| Ok(()))
    }

    /// Every window is a program of its own, so only what this one changed goes
    /// into the stored settings. The rest stays as another window saved it.
    fn store(
        &mut self,
        change: impl FnOnce(&mut Vec<PathBuf>) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(profile) = &self.profile else {
            return change(&mut self.favorites);
        };
        let mut latest = Self::read(profile).unwrap_or_else(|| Self {
            favorites: self.favorites.clone(),
            show_preview: self.show_preview,
            show_hidden: self.show_hidden,
            compact: self.compact,
            ..Self::default()
        });
        let switches = self.switches();
        if switches[0] != self.stored[0] {
            latest.show_preview = switches[0];
        }
        if switches[1] != self.stored[1] {
            latest.show_hidden = switches[1];
        }
        if switches[2] != self.stored[2] {
            latest.compact = switches[2];
        }
        change(&mut latest.favorites)?;
        latest.write(profile)?;
        self.favorites = latest.favorites;
        self.stored = switches;
        Ok(())
    }

    fn write(&self, profile: &Path) -> Result<(), String> {
        let parent = profile
            .parent()
            .ok_or("FileWiz settings have no profile directory.")?;
        let body = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("Encoding FileWiz settings: {error}"))?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("Creating the FileWiz settings directory: {error}"))?;

        let temporary = parent.join(format!("settings.{}.tmp", temporary_suffix()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| format!("Creating temporary FileWiz settings: {error}"))?;
        let written = file.write_all(&body).and_then(|()| file.sync_all());
        drop(file);
        let saved = written.and_then(|()| fs::rename(&temporary, profile));
        if let Err(error) = saved {
            let _ = fs::remove_file(&temporary);
            return Err(format!("Saving FileWiz settings: {error}"));
        }
        Ok(())
    }

    pub fn toggle_favorite(&mut self, path: &Path) -> Result<(), String> {
        if !valid_path(path) {
            return Err("A favorite must have a valid absolute folder path.".into());
        }
        // What this window shows decides, even if another one got there first.
        let pinned = self.is_favorite(path);
        if !pinned && !path.is_dir() {
            return Err("The selected favorite is not an accessible folder.".into());
        }
        self.store(|favorites| {
            if pinned {
                favorites.retain(|saved| !same_path(saved, path));
            } else if !favorites.iter().any(|saved| same_path(saved, path)) {
                if favorites.len() >= FAVORITES_LIMIT {
                    return Err(format!(
                        "FileWiz supports up to {FAVORITES_LIMIT} favorite folders."
                    ));
                }
                favorites.push(path.to_owned());
            }
            Ok(())
        })
    }

    pub fn is_favorite(&self, path: &Path) -> bool {
        valid_path(path) && self.favorites.iter().any(|saved| same_path(saved, path))
    }
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|text| !text.contains('\0'))
}

fn same_path(left: &Path, right: &Path) -> bool {
    // Windows names ignore case; Linux names do not.
    let key = |component: std::path::Component<'_>| {
        let name = component.as_os_str().to_string_lossy();
        if cfg!(windows) {
            name.to_lowercase()
        } else {
            name.into_owned()
        }
    };
    left.components().map(key).eq(right.components().map(key))
}

fn temporary_suffix() -> String {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{}-{time}-{sequence}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ProfileDirectory(PathBuf);

    impl ProfileDirectory {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join(format!("FileWiz-preferences-test-{}", temporary_suffix()));
            fs::create_dir(&root).expect("create an exclusive temporary profile directory");
            Self(root)
        }

        fn path(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }

    impl Drop for ProfileDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.path());
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn round_trips_settings_and_favorites_in_a_temporary_profile() {
        let directory = ProfileDirectory::new();
        let profile = directory.path();
        let mut settings = Preferences::load_profile(Some(profile.clone()), false);
        settings.show_preview = true;
        settings.show_hidden = true;
        settings.compact = true;
        settings.toggle_favorite(&directory.0).unwrap();
        settings.save().unwrap();

        let mut restored = Preferences::load_profile(Some(profile.clone()), false);
        assert!(restored.show_preview);
        assert!(restored.show_hidden);
        assert!(restored.compact);
        assert_eq!(
            restored.favorites.as_slice(),
            std::slice::from_ref(&directory.0)
        );
        assert!(restored.toggle_favorite(&profile).is_err());
        let case_variant = PathBuf::from(directory.0.to_str().unwrap().to_uppercase());
        assert_eq!(restored.is_favorite(&case_variant), cfg!(windows));
        let case_variant = if cfg!(windows) {
            case_variant
        } else {
            directory.0.clone()
        };
        restored.toggle_favorite(&case_variant).unwrap();
        assert!(
            Preferences::load_profile(Some(profile), false)
                .favorites
                .is_empty()
        );
    }

    #[test]
    fn saving_keeps_what_another_window_saved() {
        let directory = ProfileDirectory::new();
        let profile = directory.path();
        let mut first = Preferences::load_profile(Some(profile.clone()), false);
        let mut second = Preferences::load_profile(Some(profile.clone()), false);
        first.toggle_favorite(&directory.0).unwrap();
        first.compact = true;
        first.save().unwrap();
        second.show_preview = true;
        second.save().unwrap();

        let restored = Preferences::load_profile(Some(profile), false);
        assert!(restored.is_favorite(&directory.0));
        assert!(restored.compact && restored.show_preview);
        assert!(second.is_favorite(&directory.0));
    }

    #[test]
    fn malformed_settings_fall_back_without_rewriting_the_profile() {
        let directory = ProfileDirectory::new();
        let profile = directory.path();
        let malformed = br#"{"favorites":"broken","show_preview":true}"#;
        fs::write(&profile, malformed).unwrap();

        let settings = Preferences::load_profile(Some(profile.clone()), false);
        assert!(!settings.show_preview);
        assert!(!settings.show_hidden);
        assert!(!settings.compact);
        assert!(settings.favorites.is_empty());
        assert_eq!(fs::read(profile).unwrap(), malformed);
    }

    #[test]
    fn stored_favorites_are_filtered_without_probing_their_locations() {
        let directory = ProfileDirectory::new();
        let profile = directory.path();
        let first = directory.0.join("Offline Ä");
        let mut favorites = vec![
            first.clone(),
            directory.0.join(if cfg!(windows) {
                "offline ä"
            } else {
                "Offline Ä"
            }),
            PathBuf::from("relative"),
        ];
        favorites.extend((0..FAVORITES_LIMIT).map(|index| directory.0.join(index.to_string())));
        fs::write(
            &profile,
            serde_json::json!({ "favorites": favorites }).to_string(),
        )
        .unwrap();

        let mut settings = Preferences::load_profile(Some(profile), false);
        assert_eq!(settings.favorites.len(), FAVORITES_LIMIT);
        assert_eq!(settings.favorites[0], first);
        assert!(settings.toggle_favorite(&directory.0).is_err());
        settings
            .toggle_favorite(&directory.0.join(if cfg!(windows) {
                "offline ä"
            } else {
                "Offline Ä"
            }))
            .unwrap();
        assert_eq!(settings.favorites.len(), FAVORITES_LIMIT - 1);
    }

    #[test]
    fn verification_ignores_and_never_writes_settings() {
        let directory = ProfileDirectory::new();
        let profile = directory.path();
        let existing = br#"{"show_preview":true,"show_hidden":true,"compact":true}"#;
        fs::write(&profile, existing).unwrap();

        let mut settings = Preferences::load_profile(Some(profile.clone()), true);
        assert!(!settings.show_preview);
        assert!(!settings.show_hidden);
        assert!(!settings.compact);
        settings.toggle_favorite(&directory.0).unwrap();
        settings.show_preview = true;
        settings.save().unwrap();
        assert_eq!(fs::read(&profile).unwrap(), existing);

        let missing = directory.0.join("unused").join("settings.json");
        Preferences::load_profile(Some(missing.clone()), true)
            .save()
            .unwrap();
        assert!(!missing.parent().unwrap().exists());
    }
}
