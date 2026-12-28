//! Installed Wiz applications. Commands use absolute executable paths and separate
//! arguments, even if a folder or filename contains shell metacharacters.
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use serde::Deserialize;

use super::{Hit, Report, Work};
use crate::archive::run::{self, Call};

/// Includes per-user installers even if FileWiz started before PATH changed.
/// Never resolve the program relative to the folder being browsed.
fn locate(products: &[&str], names: &[&str]) -> Option<PathBuf> {
    let mut folders = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            for product in products {
                folders.push(base.join("Programs").join(product));
                folders.push(base.join(product));
            }
        }
        if let Some(programs) = env::var_os("ProgramFiles") {
            for product in products {
                folders.push(PathBuf::from(&programs).join(product));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = products;
        if let Some(home) = env::var_os("HOME") {
            folders.push(PathBuf::from(home).join(".local/bin"));
        }
    }
    folders.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    folders
        .iter()
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            names
                .iter()
                .map(|name| dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
                .find(|exe| exe.is_file())
        })
}

pub(super) fn analyzer() -> Option<PathBuf> {
    locate(&["SpaceWiz"], &["spacewiz"])
}

pub(super) fn launch(mut command: Command) -> Result<(), String> {
    let mut process = command
        .spawn()
        .map_err(|error| format!("Couldn’t open the application ({error})."))?;
    // Reap the GUI child on Unix without delaying the file browser.
    let _ = thread::Builder::new()
        .name("filewiz-companion".into())
        .spawn(move || {
            let _ = process.wait();
        });
    Ok(())
}

pub(super) fn terminal(folder: &Path) -> Result<&'static str, String> {
    if let Some(exe) = locate(&["TermWiz"], &["termwiz"]) {
        let mut command = Command::new(exe);
        command.arg(folder);
        launch(command)?;
        return Ok("Opened TermWiz.");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        let root = env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("Install TermWiz to open this folder in a terminal.")?;
        let mut command = Command::new(root.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
        command
            .creation_flags(CREATE_NEW_CONSOLE)
            .arg("-NoProfile")
            .current_dir(folder);
        launch(command)?;
    }
    #[cfg(target_os = "linux")]
    {
        let exe = locate(
            &[],
            &["x-terminal-emulator", "gnome-terminal", "konsole", "xterm"],
        )
        .ok_or("Install TermWiz or a desktop terminal to open this folder.")?;
        let mut command = Command::new(exe);
        command.current_dir(folder);
        launch(command)?;
    }
    Ok("Opened the system terminal.")
}

#[derive(Deserialize)]
struct Response {
    results: Vec<Match>,
}

#[derive(Deserialize)]
struct Match {
    path: PathBuf,
    kind: String,
    #[cfg(windows)]
    path_utf16: Option<Vec<u16>>,
    #[cfg(unix)]
    path_bytes: Option<Vec<u8>>,
}

impl Match {
    fn into_hit(self) -> Option<Hit> {
        #[cfg(windows)]
        let path = {
            use std::os::windows::ffi::OsStringExt;
            self.path_utf16
                .map(|units| PathBuf::from(std::ffi::OsString::from_wide(&units)))
                .unwrap_or(self.path)
        };
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStringExt;
            self.path_bytes
                .map(|bytes| PathBuf::from(std::ffi::OsString::from_vec(bytes)))
                .unwrap_or(self.path)
        };
        if !path.is_absolute()
            || path.as_os_str().as_encoded_bytes().contains(&0)
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        let folder = match self.kind.as_str() {
            "directory" => true,
            "file" | "symlink" | "other" => false,
            _ => return None,
        };
        Some(Hit {
            path,
            folder,
            bytes: 0,
        })
    }
}

/// SearchWiz was named FindWiz. Both use the same read-only search interface.
pub(super) fn indexed(query: &str, work: &Work) -> Result<Report, String> {
    let cli = locate(
        &["SearchWiz", "FindWiz"],
        &["searchwiz-cli", "findwiz-cli", "srw", "fwz"],
    )
    .ok_or(
        "SearchWiz is unavailable. Select “This folder” to search here, or install SearchWiz.",
    )?;
    let mut command = Command::new(cli);
    command.args(["--json", "search", "--limit", "2001", "--", query]);
    let call = Call {
        command,
        password: None,
        most: 8 * 1024 * 1024,
        time: Some(Duration::from_secs(12)),
    };
    let bytes = run::run(call, &mut || !work.cancelled()).map_err(
        |_| "SearchWiz couldn’t read the index. Try a more specific name or search this folder.",
    )?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Report, String> {
    let response: Response =
        serde_json::from_slice(bytes).map_err(|_| "SearchWiz returned an unreadable response.")?;
    let mut report = Report {
        limited: response.results.len() > 2_000,
        ..Default::default()
    };
    for result in response.results.into_iter().take(2_000) {
        if let Some(hit) = result.into_hit() {
            report.hits.push(hit);
        } else {
            report.skipped += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_results_reject_relative_paths_and_preserve_kind() {
        let path = std::env::temp_dir().join("Sample folder");
        let body = serde_json::json!({"results": [
            {"path": "relative", "kind": "file"},
            {"path": path, "kind": "directory"},
            {"path": path.join("../escape"), "kind": "file"}
        ]});
        let found = parse(body.to_string().as_bytes()).unwrap();
        assert_eq!(found.skipped, 2);
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, path);
        assert!(found.hits[0].folder);
    }
}
