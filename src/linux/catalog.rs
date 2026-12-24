//! Places and opening files on Linux.
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub label: String,
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Folder,
    File,
}

pub(crate) fn places() -> Vec<Entry> {
    let Some(home) = crate::native::home() else {
        return Vec::new();
    };
    let dirs = crate::native::xdg("XDG_CONFIG_HOME", ".config")
        .and_then(|config| fs::read_to_string(config.join("user-dirs.dirs")).ok())
        .unwrap_or_default();
    user_places(&home, &dirs)
        .into_iter()
        .filter(|(_, path)| path.is_dir())
        .map(|(label, path)| Entry {
            label: label.to_owned(),
            path,
            kind: Kind::Folder,
        })
        .collect()
}

/// Reads `XDG_*_DIR="$HOME/Name"` lines. A folder set to the home folder itself
/// is how xdg-user-dirs turns one off.
fn user_places(home: &Path, dirs: &str) -> Vec<(&'static str, PathBuf)> {
    let mut places = vec![("Home", home.to_path_buf())];
    for (label, key) in [
        ("Desktop", "DESKTOP"),
        ("Documents", "DOCUMENTS"),
        ("Downloads", "DOWNLOAD"),
        ("Pictures", "PICTURES"),
        ("Music", "MUSIC"),
        ("Videos", "VIDEOS"),
    ] {
        let configured = dirs.lines().find_map(|line| {
            let value = line
                .trim()
                .strip_prefix("XDG_")?
                .strip_prefix(key)?
                .strip_prefix("_DIR=\"")?
                .strip_suffix('"')?
                .replace('\\', "");
            match value.strip_prefix("$HOME") {
                Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
                None => Some(PathBuf::from(value)).filter(|path| path.is_absolute()),
            }
        });
        let path = configured.unwrap_or_else(|| home.join(label));
        if path.components().ne(home.components()) {
            places.push((label, path));
        }
    }
    places
}

/// Opens a file with its default app. A program or script is never run just
/// because it has the execute bit: the desktop's file type decides.
pub(crate) fn launch(entry: &Entry) -> Result<(), String> {
    if !entry.path.is_absolute() {
        return Err("The selected item has an invalid path.".into());
    }
    let metadata = fs::metadata(&entry.path)
        .map_err(|error| format!("Couldn’t open the selected item. {error}"))?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err("This is a device, pipe or socket, not a file to open.".into());
    }
    let mut gio = Command::new("gio");
    gio.arg("open");
    let mut child = match start(gio, &entry.path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            start(Command::new("xdg-open"), &entry.path)
        }
        result => result,
    }
    .map_err(|error| format!("Couldn’t start gio or xdg-open ({error})."))?;
    // Give a missing association time to be reported. An opener that stays
    // with its app is left running and only reaped.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("No app could open this file.".into()),
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(format!("Couldn’t open the selected item. {error}")),
        }
    }
    thread::spawn(move || child.wait());
    Ok(())
}

/// Detached: its own process group and no tie to FileWiz's terminal or pipes.
fn start(mut command: Command, path: &Path) -> std::io::Result<std::process::Child> {
    command
        .arg(path)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_folders_follow_the_xdg_file_and_skip_disabled_ones() {
        let dirs = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Skrivbord\"\nXDG_MUSIC_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=\"/srv/videos\"\nXDG_PICTURES_DIR=\"relative\"\n";
        let places = user_places(Path::new("/home/demo"), dirs);
        let find = |label| places.iter().find(|place| place.0 == label).map(|p| &p.1);
        assert_eq!(
            find("Desktop"),
            Some(&PathBuf::from("/home/demo/Skrivbord"))
        );
        assert_eq!(find("Videos"), Some(&PathBuf::from("/srv/videos")));
        assert_eq!(
            find("Pictures"),
            Some(&PathBuf::from("/home/demo/Pictures"))
        );
        assert_eq!(find("Music"), None);
    }

    #[test]
    fn a_pipe_is_refused_instead_of_opened() {
        let folder = std::env::temp_dir().join(format!("filewiz-open-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let pipe = folder.join("pipe");
        let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let entry = Entry {
            label: "pipe".into(),
            path: pipe.clone(),
            kind: Kind::File,
        };
        assert!(launch(&entry).unwrap_err().contains("pipe"));
        fs::remove_file(pipe).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
