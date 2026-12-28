//! Sidebar-only settings. Folder labels and colors never rename the actual folder.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wiz_base::folders::{self, Base};

const RECENT_LIMIT: usize = 12;

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(super) enum Tint {
    #[default]
    Default,
    Blue,
    Gold,
    Red,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Favorite {
    pub path: PathBuf,
    pub alias: String,
    pub tint: Tint,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Places {
    pub pins: Vec<Favorite>,
    pub recent: Vec<PathBuf>,
    pub pause: bool,
    pub servers: Vec<String>,
}

fn valid(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some_and(|s| !s.contains('\0'))
}

fn remember<T: Eq>(items: &mut Vec<T>, value: T) {
    items.retain(|p| *p != value);
    items.insert(0, value);
    items.truncate(RECENT_LIMIT);
}

impl Places {
    fn read(path: &Path) -> Result<Self, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Reading sidebar settings: {e}")),
        };
        let mut places: Self =
            serde_json::from_slice(&bytes).map_err(|e| format!("Reading sidebar settings: {e}"))?;
        places.pins.retain(|pin| valid(&pin.path));
        places.pins.truncate(24);
        places.recent.retain(|p| valid(p));
        places.recent.truncate(RECENT_LIMIT);
        places
            .servers
            .retain(|share| super::network::parse(share).is_ok());
        places.servers.truncate(RECENT_LIMIT);
        Ok(places)
    }

    pub fn path(verify: bool) -> Option<PathBuf> {
        if verify {
            return None;
        }
        folders::base(Base::Local).map(|p| p.join("FileWiz/sidebar.json"))
    }

    pub fn load(profile: Option<&Path>) -> Self {
        profile
            .and_then(|path| Self::read(path).ok())
            .unwrap_or_default()
    }

    pub fn change(
        &mut self,
        profile: Option<&Path>,
        edit: impl FnOnce(&mut Self),
    ) -> Result<(), String> {
        let Some(profile) = profile else {
            edit(self);
            return Ok(());
        };
        // Apply just the requested edit to the latest history from other windows.
        let mut latest = Self::read(profile)?;
        edit(&mut latest);
        let folder = profile.parent().ok_or("Missing FileWiz settings folder.")?;
        std::fs::create_dir_all(folder).map_err(|e| format!("Creating sidebar settings: {e}"))?;
        let body =
            serde_json::to_vec_pretty(&latest).map_err(|e| format!("Encoding sidebar: {e}"))?;
        wiz_base::save::replace(profile, &body).map_err(|e| format!("Saving sidebar: {e}"))?;
        *self = latest;
        Ok(())
    }

    pub fn visit(&mut self, path: PathBuf) {
        if !self.pause && valid(&path) {
            remember(&mut self.recent, path);
        }
    }

    pub fn remember_share(&mut self, address: String) {
        remember(&mut self.servers, address);
    }

    pub fn favorites(&self, favorites: &[PathBuf]) -> Vec<Favorite> {
        let mut list = Vec::new();
        for pin in &self.pins {
            if favorites.contains(&pin.path) && !list.iter().any(|f: &Favorite| f.path == pin.path)
            {
                list.push(pin.clone());
            }
        }
        for path in favorites {
            if !list.iter().any(|p| p.path == *path) {
                list.push(Favorite {
                    path: path.clone(),
                    ..Default::default()
                });
            }
        }
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chooser_fixture_does_not_read_or_write_the_real_sidebar() {
        let mut demo = Places::load(Places::path(true).as_deref());
        assert!(demo.recent.is_empty());
        assert!(Places::path(true).is_none());
        let root = std::env::temp_dir();
        for name in 0..16 {
            demo.visit(root.join(name.to_string()));
        }
        demo.visit(root.join("7"));
        assert_eq!(demo.recent.len(), RECENT_LIMIT);
        assert_eq!(demo.recent[0], root.join("7"));
        demo.pause = true;
        demo.visit(root.join("paused"));
        assert_eq!(demo.recent[0], root.join("7"));
    }

    #[test]
    fn pin_order_and_appearance_survive_a_new_favorite() {
        let root = std::env::temp_dir();
        let paths = ["red", "blue", "other"].map(|name| root.join(name));
        let mut places = Places {
            pins: Places::default().favorites(&paths[..2]),
            ..Default::default()
        };
        places.pins.swap(0, 1);
        places.pins[0].alias = "Projects".into();
        places.pins[0].tint = Tint::Blue;
        let pins = places.favorites(&paths);
        assert_eq!(pins[0].path, paths[1]);
        assert_eq!(pins[0].alias, "Projects");
        assert!(pins[0].tint == Tint::Blue);
        assert_eq!(pins[2].path, paths[2]);
    }
}
