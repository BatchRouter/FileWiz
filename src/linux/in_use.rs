//! Reads from /proc what the programs of this user have open.
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Holder, Users};

const TIME: Duration = Duration::from_secs(3);
const MAX_MAP_BYTES: u64 = 4 << 20;

/// Parts of a running desktop that must not be closed from here.
const SYSTEM: [&str; 24] = [
    "systemd",
    "init",
    "dbus-daemon",
    "dbus-broker",
    "Xorg",
    "Xwayland",
    "gnome-shell",
    "gnome-session-binary",
    "cinnamon",
    "cinnamon-session",
    "plasmashell",
    "kwin_x11",
    "kwin_wayland",
    "muffin",
    "mutter",
    "labwc",
    "shellwiz",
    "wiz-lock",
    "pipewire",
    "wireplumber",
    "pulseaudio",
    "gvfsd",
    "nemo-desktop",
    "xfce4-session",
];

/// Whether something a process has is the item or lies in it.
fn holds(seen: &Path, items: &[PathBuf]) -> bool {
    items.iter().any(|item| seen.starts_with(item))
}

/// The file of one line of `maps`, which the kernel writes with "\012" for a
/// new line in a name.
fn mapped(line: &[u8]) -> Option<PathBuf> {
    let at = line.iter().position(|&byte| byte == b'/')?;
    let text = &line[at..];
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    Some(PathBuf::from(OsString::from_vec(text.to_vec())))
}

struct Process {
    id: u32,
    folder: PathBuf,
}

impl Process {
    /// The parent and the moment it started.
    fn status(&self) -> Option<(u32, u64)> {
        let text = fs::read(self.folder.join("stat")).ok()?;
        // The name is in brackets and can hold anything, so count from the end.
        let after = text.iter().rposition(|&byte| byte == b')')?;
        let rest = String::from_utf8_lossy(&text[after + 1..]);
        let fields: Vec<_> = rest.split_ascii_whitespace().collect();
        Some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
    }

    fn program(&self) -> String {
        let exe = fs::read_link(self.folder.join("exe")).ok();
        let file = exe
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().replace(" (deleted)", ""));
        file.or_else(|| {
            let comm = fs::read_to_string(self.folder.join("comm")).ok()?;
            Some(comm.trim().to_owned())
        })
        .unwrap_or_else(|| format!("Program {}", self.id))
    }

    /// `Ok(true)` when it has one of the items open. An error means that not all
    /// of it could be seen.
    fn has(&self, items: &[PathBuf], deadline: Instant) -> io::Result<bool> {
        let cwd = fs::read_link(self.folder.join("cwd"))?;
        if holds(&cwd, items) {
            return Ok(true);
        }
        for open in fs::read_dir(self.folder.join("fd"))? {
            if Instant::now() > deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Ok(target) = open.and_then(|open| fs::read_link(open.path()))
                && holds(&target, items)
            {
                return Ok(true);
            }
        }
        let maps = fs::File::open(self.folder.join("maps"))?;
        let mut maps = BufReader::new(maps.take(MAX_MAP_BYTES));
        let mut line = Vec::new();
        while maps.read_until(b'\n', &mut line)? > 0 {
            if mapped(&line).is_some_and(|file| holds(&file, items)) {
                return Ok(true);
            }
            line.clear();
        }
        Ok(false)
    }
}

fn processes(proc: &Path, user: u32) -> Vec<Process> {
    let Ok(entries) = fs::read_dir(proc) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_str()?.parse().ok()?;
            let own = entry.metadata().ok()?.uid() == user;
            own.then(|| Process {
                id,
                folder: entry.path(),
            })
        })
        .collect()
}

/// This process and the ones that started it, such as a terminal.
fn family() -> HashSet<u32> {
    let mut family = HashSet::new();
    let mut id = std::process::id();
    while id > 1 && family.insert(id) {
        let process = Process {
            id,
            folder: PathBuf::from(format!("/proc/{id}")),
        };
        id = process.status().map_or(0, |status| status.0);
    }
    family
}

/// The names that apps give themselves, by the program that each one starts.
fn app_names() -> Vec<(String, String)> {
    let data = std::env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let own = crate::native::xdg("XDG_DATA_HOME", ".local/share");
    let mut names = Vec::new();
    for base in own.into_iter().chain(std::env::split_paths(&data)) {
        let Ok(entries) = fs::read_dir(base.join("applications")) else {
            continue;
        };
        for entry in entries.flatten().take(2_000) {
            let mut text = String::new();
            let read = fs::File::open(entry.path())
                .and_then(|file| file.take(64 * 1024).read_to_string(&mut text));
            if read.is_ok()
                && let Some(found) = app_name(&text)
            {
                names.push(found);
            }
        }
    }
    names
}

/// The program and the name in one desktop entry. Entries that only start a
/// shell or another starter say nothing about the program.
fn app_name(text: &str) -> Option<(String, String)> {
    let mut lines = text
        .lines()
        .skip_while(|line| line.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['));
    let mut name = None;
    let mut program = None;
    let hidden = lines.try_for_each(|line| {
        if let Some(value) = line.strip_prefix("Name=") {
            name = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("Exec=") {
            let first = value.split_whitespace().next()?.trim_matches('"');
            program = Path::new(first)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
        } else if line == "NoDisplay=true" {
            return None;
        }
        Some(())
    });
    hidden?;
    let program = program.filter(|program| {
        !["env", "sh", "bash", "flatpak", "snap", "python3"].contains(&program.as_str())
    })?;
    Some((program, name.filter(|name| !name.is_empty())?))
}

fn look(proc: &Path, items: &[PathBuf], skip: &HashSet<u32>) -> Users {
    // Where the links really lead, which is what /proc shows.
    let items: Vec<_> = items
        .iter()
        .map(|item| fs::canonicalize(item).unwrap_or_else(|_| item.clone()))
        .collect();
    let user = unsafe { libc::getuid() };
    let deadline = Instant::now() + TIME;
    let mut users = Users::default();
    let mut names = None;
    let mut ancestors = family();
    ancestors.extend(skip.iter().copied());
    let own = std::process::id();
    for process in processes(proc, user) {
        if Instant::now() > deadline {
            users.more = true;
            break;
        }
        if process.id == own {
            continue;
        }
        match process.has(&items, deadline) {
            Ok(false) => continue,
            Ok(true) => {}
            // One that has just ended has nothing open.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                users.more = true;
                continue;
            }
        }
        let program = process.program();
        let closable = process.id > 1
            && !ancestors.contains(&process.id)
            && !SYSTEM.contains(&program.as_str())
            && !program.starts_with("gvfsd")
            && !program.starts_with("xdg-")
            && program != "filewiz";
        let name = names
            .get_or_insert_with(app_names)
            .iter()
            .find(|(exe, _)| *exe == program)
            .map_or_else(|| program.clone(), |(_, name)| name.clone());
        let started = process.status().map_or(0, |status| status.1);
        users.add(name, (process.id, started), closable);
    }
    users
        .holders
        .sort_by_key(|holder| holder.name.to_lowercase());
    users
}

pub(crate) fn find(items: &[PathBuf]) -> Users {
    let mut users = look(Path::new("/proc"), items, &HashSet::new());
    // What belongs to others is often used by programs that cannot be seen.
    let own = unsafe { libc::getuid() };
    users.more |= items
        .iter()
        .any(|item| fs::metadata(item).is_ok_and(|item| item.uid() != own));
    users
}

/// A polite request only. The program decides what to do with it.
pub(crate) fn ask_to_close(holder: &Holder) -> Result<(), String> {
    let mut asked = 0;
    for &(id, started) in &holder.processes {
        let process = Process {
            id,
            folder: PathBuf::from(format!("/proc/{id}")),
        };
        let same = process.status().is_some_and(|status| status.1 == started);
        if holder.closable
            && same
            && let Ok(id) = libc::pid_t::try_from(id)
            && id > 1
            && unsafe { libc::kill(id, libc::SIGTERM) } == 0
        {
            asked += 1;
        }
    }
    if asked > 0 {
        Ok(())
    } else {
        Err(format!("“{}” could not be asked to close.", holder.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_held_by_itself_or_by_what_is_in_it() {
        let items = [PathBuf::from("/a/b")];
        assert!(holds(Path::new("/a/b"), &items));
        assert!(holds(Path::new("/a/b/c"), &items));
        assert!(!holds(Path::new("/a/bc"), &items));
        assert!(!holds(Path::new("/a"), &items));
        let line = b"7f00-7f01 r--p 0 08:01 12 /a/b c\n";
        assert_eq!(mapped(line), Some(PathBuf::from("/a/b c")));
        assert_eq!(mapped(b"7f00-7f01 rw-p 0 00:00 0 [heap]\n"), None);
    }

    #[test]
    fn a_desktop_entry_names_its_program() {
        let entry = "[Desktop Entry]\nName=Text Editor\nExec=/usr/bin/xed %U\n[Desktop Action n]\nName=New\n";
        assert_eq!(app_name(entry), Some(("xed".into(), "Text Editor".into())));
        assert_eq!(app_name("[Desktop Entry]\nName=A\nExec=sh -c x\n"), None);
        let hidden = "[Desktop Entry]\nName=A\nExec=a\nNoDisplay=true\n";
        assert_eq!(app_name(hidden), None);
    }

    #[test]
    fn a_program_in_a_folder_is_found_and_asked_to_close() {
        let folder = std::env::temp_dir().join(format!("filewiz-used-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .current_dir(&folder)
            .spawn()
            .unwrap();
        let users = find(std::slice::from_ref(&folder));
        let holder = users
            .holders
            .iter()
            .find(|holder| holder.processes.iter().any(|p| p.0 == child.id()))
            .unwrap();
        assert!(holder.closable);
        ask_to_close(holder).unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(ask_to_close(holder).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}
