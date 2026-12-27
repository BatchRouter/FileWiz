//! What is known about a folder, and where the window starts.
use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Apps whose last folder is kept.
const APPS: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct Folder {
    pub writable: bool,
    /// How many bytes a name can have here.
    pub name_max: usize,
}

/// Asks the system. A folder on a drive that hangs makes this wait.
pub fn look(path: &Path) -> Folder {
    let Ok(text) = CString::new(path.as_os_str().as_bytes()) else {
        return Folder {
            writable: false,
            name_max: 255,
        };
    };
    // SAFETY: `text` ends in a zero byte and outlives both calls.
    let (access, most) = unsafe {
        (
            libc::access(text.as_ptr(), libc::W_OK | libc::X_OK),
            libc::pathconf(text.as_ptr(), libc::_PC_NAME_MAX),
        )
    };
    Folder {
        writable: access == 0,
        name_max: usize::try_from(most).unwrap_or(255),
    }
}

type Kept = BTreeMap<String, Vec<u8>>;

fn read(file: &Path) -> Kept {
    let small = std::fs::metadata(file).is_ok_and(|data| data.len() <= 1 << 20);
    let text = small.then(|| std::fs::read(file).ok()).flatten();
    text.and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// Keeps the folder this app was answered from. Losing it does no harm.
pub fn remember(file: &Path, app: &str, folder: &Path) {
    let mut kept = read(file);
    while kept.len() >= APPS && !kept.contains_key(app) {
        kept.pop_first();
    }
    kept.insert(app.to_owned(), folder.as_os_str().as_bytes().to_vec());
    let saved = file
        .parent()
        .map(std::fs::create_dir_all)
        .and_then(Result::ok)
        .zip(serde_json::to_vec(&kept).ok())
        .map(|((), text)| std::fs::write(file, text));
    if let Some(Err(error)) = saved {
        crate::log(&format!("Keeping the last folder: {error}"));
    }
}

/// The folder asked for, else the one used last for this app, else the first
/// of the others that is there.
pub fn start(
    asked: Option<PathBuf>,
    file: &Path,
    app: &str,
    others: impl IntoIterator<Item = PathBuf>,
) -> PathBuf {
    let last = read(file)
        .remove(app)
        .and_then(|bytes| super::Request::path(&bytes));
    asked
        .into_iter()
        .chain(last)
        .chain(others)
        .find(|folder| folder.is_dir())
        .unwrap_or_else(|| "/".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_asked_folder_wins_over_the_last_one() {
        let root = std::env::temp_dir().join(format!("filewiz-choose-{}", std::process::id()));
        let (one, two) = (root.join("one"), root.join("two"));
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        let file = root.join("kept.json");
        let missing = root.join("missing");
        let others = || [missing.clone(), root.clone()];
        assert_eq!(start(None, &file, "app", others()), root);
        remember(&file, "app", &two);
        assert_eq!(start(None, &file, "app", others()), two);
        assert_eq!(start(Some(one.clone()), &file, "app", others()), one);
        assert_eq!(start(Some(missing.clone()), &file, "else", others()), root);
        assert!(look(&root).writable && look(&root).name_max >= 100);
        std::fs::remove_dir_all(root).unwrap();
    }
}
