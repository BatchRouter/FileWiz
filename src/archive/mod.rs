//! Archives, read and written by the `zwz` program when it is installed. This
//! part decides: what an archive is, what is in one, and what names are safe.
pub(crate) mod jobs;
pub(crate) mod run;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

pub(crate) use run::installed;

/// What the list of one archive may hold before the rest is left out.
const MAX_ENTRIES: usize = 200_000;

pub(crate) const LOCKED: &str = "This archive is locked with a password.";
pub(crate) const UNSAFE: &str = "This archive holds names or links that are not safe.";
pub(crate) const BROKEN: &str = "This archive could not be read. It may be damaged.";

/// Files that are shown like a folder. Others that are archives inside, such as
/// documents, open in their own app.
pub(crate) fn is_archive(path: &Path) -> bool {
    extension(path).is_some()
}

fn extension(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    [
        ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".zip", ".7z", ".rar", ".zwz", ".tar",
        ".tgz", ".tbz2", ".txz", ".tzst", ".gz", ".bz2", ".xz", ".zst",
    ]
    .into_iter()
    .find(|end| name.len() > end.len() && name.ends_with(end))
}

/// The name without what says it is an archive: "photos" for "photos.tar.gz".
pub(crate) fn stem(path: &Path) -> String {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    let cut = extension(path).map_or(0, str::len);
    let stem = &name[..name.len().saturating_sub(cut)];
    if stem.trim_matches(['.', ' ']).is_empty() {
        "Archive".to_owned()
    } else {
        stem.to_owned()
    }
}

/// A place in an archive: the archive file and the folder in it, with "/"
/// between the parts and nothing for the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub archive: PathBuf,
    pub inner: String,
}

/// Finds the archive that an address goes into. `is_file` asks the disk, so
/// call this away from drawing.
pub(crate) fn split_with(path: &Path, is_file: impl Fn(&Path) -> bool) -> Option<Place> {
    let archive = path
        .ancestors()
        .find(|at| is_archive(at) && is_file(at))?
        .to_path_buf();
    let mut parts = Vec::new();
    for part in path.strip_prefix(&archive).ok()?.components() {
        match part {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    Some(Place {
        inner: parts.join("/"),
        archive,
    })
}

pub(crate) fn split(path: &Path) -> Option<Place> {
    if !installed() {
        return None;
    }
    split_with(path, Path::is_file)
}

/// Whether a name can only ever mean something below the folder it is put in.
pub(crate) fn safe_member(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', '\0'])
        && !(cfg!(windows) && name.contains(':'))
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// "name", "name (2)", "name (3)": the ending of a file stays at the end.
pub(crate) fn numbered(name: &str, number: u32, folder: bool) -> String {
    if number == 0 {
        return name.to_owned();
    }
    let dot = name
        .rfind('.')
        .filter(|&dot| !folder && dot > 0)
        .unwrap_or(name.len());
    let (stem, ending) = name.split_at(dot);
    format!("{stem} ({}){ending}", number + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub folder: bool,
    pub size: u64,
    /// Seconds since 1970, when the archive says it.
    pub modified: Option<i64>,
}

/// What is in an archive, folder by folder.
#[derive(Debug, Default)]
pub(crate) struct Index {
    folders: BTreeMap<String, BTreeMap<String, Node>>,
    /// More was there than is kept.
    pub limited: bool,
}

impl Index {
    pub fn folder(&self, inner: &str) -> Option<&BTreeMap<String, Node>> {
        self.folders.get(inner)
    }

    pub fn node(&self, member: &str) -> Option<&Node> {
        let (folder, name) = member.rsplit_once('/').unwrap_or(("", member));
        self.folders.get(folder)?.get(name)
    }

    /// The bytes and files that taking out these members writes. No members
    /// means all of it.
    pub fn size_of(&self, members: &[String]) -> u64 {
        let below = |path: &str| {
            members.is_empty()
                || members.iter().any(|member| {
                    path.strip_prefix(member.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
        };
        let mut bytes = 0_u64;
        for (folder, names) in &self.folders {
            for (name, node) in names.iter().filter(|(_, node)| !node.folder) {
                let path = if folder.is_empty() {
                    name.clone()
                } else {
                    format!("{folder}/{name}")
                };
                if below(&path) {
                    bytes = bytes.saturating_add(node.size);
                }
            }
        }
        bytes
    }

    fn add(&mut self, entry: Raw) {
        let mut folder = String::new();
        let mut parts = entry.name.split('/').peekable();
        while let Some(part) = parts.next() {
            let last = parts.peek().is_none();
            let is_folder = !last || entry.is_dir;
            let names = self.folders.entry(folder.clone()).or_default();
            let node = names.entry(part.to_owned()).or_insert(Node {
                folder: is_folder,
                size: 0,
                modified: None,
            });
            if last {
                node.size = if is_folder { 0 } else { entry.size };
                node.modified = entry.modified_unix_seconds;
            }
            if !folder.is_empty() {
                folder.push('/');
            }
            folder.push_str(part);
        }
        if entry.is_dir {
            self.folders.entry(folder).or_default();
        }
    }
}

#[derive(Deserialize)]
struct Raw {
    name: String,
    size: u64,
    is_dir: bool,
    #[serde(default)]
    modified_unix_seconds: Option<i64>,
}

/// Reads what `zwz list --json` writes.
pub(crate) fn parse(json: &[u8]) -> Result<Index, &'static str> {
    let entries: Vec<Raw> = serde_json::from_slice(json).map_err(|_| BROKEN)?;
    let mut index = Index {
        limited: entries.len() > MAX_ENTRIES,
        ..Index::default()
    };
    index.folders.entry(String::new()).or_default();
    for entry in entries.into_iter().take(MAX_ENTRIES) {
        if !safe_member(&entry.name) {
            return Err(UNSAFE);
        }
        index.add(entry);
    }
    Ok(index)
}

/// One plain sentence for what `zwz` wrote when it failed.
pub(crate) fn sentence(said: &str) -> &'static str {
    let said = said.to_ascii_lowercase();
    // The names of files can be in the message, so look at the reason only.
    let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
    if has(&[
        "password required",
        "passwordrequired",
        "password is incorrect",
        "maybebadpassword",
        "badpassword",
    ]) {
        LOCKED
    } else if has(&[
        "cannot be represented portably",
        "invalid archive member name",
        "unsupported zip member type",
        "symbolic link or reparse point:",
        "differ only by case",
        "name collision",
        "duplicate archive member",
    ]) {
        UNSAFE
    } else if has(&["device or resource busy", "used by another process"]) {
        "Something there is in use."
    } else if has(&["no space left", "os error 28", "not enough space"]) {
        "There is not enough room on the drive."
    } else if has(&[
        "permission denied",
        "access is denied",
        "read-only file system",
    ]) {
        "You are not allowed to write or read there."
    } else {
        BROKEN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_are_known_by_their_ending() {
        for name in ["a.zip", "a.TAR.gz", "a.7z", "a.zwz", "a.rar", "a.gz"] {
            assert!(is_archive(Path::new(name)), "{name}");
        }
        for name in ["a.docx", "a.jar", "zip", ".zip", "a.txt"] {
            assert!(!is_archive(Path::new(name)), "{name}");
        }
        assert_eq!(stem(Path::new("/x/photos.tar.gz")), "photos");
        assert_eq!(stem(Path::new("...zip")), "Archive");
    }

    #[test]
    fn an_address_goes_into_the_archive_it_passes() {
        let file = |path: &Path| path == Path::new("/a/b.zip");
        let place = split_with(Path::new("/a/b.zip/c/d"), file).unwrap();
        assert_eq!(place.archive, Path::new("/a/b.zip"));
        assert_eq!(place.inner, "c/d");
        assert_eq!(split_with(Path::new("/a/b.zip"), file).unwrap().inner, "");
        assert_eq!(split_with(Path::new("/a/folder.zip/c"), file), None);
        assert_eq!(split_with(Path::new("/a/b.zip/../c"), file), None);
    }

    #[test]
    fn names_that_lead_out_are_refused() {
        for name in ["../a", "a/../b", "/etc/x", "a//b", "a\\b", "", "a/."] {
            assert!(!safe_member(name), "{name}");
            let json = serde_json::json!([{ "name": name, "size": 1, "is_dir": false }]);
            assert_eq!(parse(json.to_string().as_bytes()).unwrap_err(), UNSAFE);
        }
        assert!(safe_member("a/..b/c.txt"));
    }

    #[test]
    fn folders_are_made_from_the_names_and_sizes_add_up() {
        let json = br#"[
            {"name":"d/sub/b","size":7,"is_dir":false,"modified_unix_seconds":5},
            {"name":"d/a","size":5,"is_dir":false},
            {"name":"empty","size":0,"is_dir":true},
            {"name":"dx","size":100,"is_dir":false}]"#;
        let index = parse(json).unwrap();
        let names = |inner| {
            let folder: &BTreeMap<String, Node> = index.folder(inner).unwrap();
            folder.keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["d", "dx", "empty"]);
        assert_eq!(names("d"), ["a", "sub"]);
        assert!(names("empty").is_empty());
        assert!(index.folder("d/a").is_none());
        assert_eq!(index.node("d/sub/b").unwrap().modified, Some(5));
        assert!(index.node("d/sub").unwrap().folder);
        assert_eq!(index.size_of(&[]), 112);
        assert_eq!(index.size_of(&["d".into()]), 12);
        assert_eq!(parse(b"[]").unwrap().folder("").unwrap().len(), 0);
        assert_eq!(parse(b"[{").unwrap_err(), BROKEN);
    }

    #[test]
    fn a_taken_name_gets_a_number_before_its_ending() {
        assert_eq!(numbered("a.zip", 0, false), "a.zip");
        assert_eq!(numbered("a.zip", 1, false), "a (2).zip");
        assert_eq!(numbered("v1.2", 2, true), "v1.2 (3)");
        assert_eq!(numbered(".env", 1, false), ".env (2)");
    }

    #[test]
    fn what_zwz_says_becomes_one_sentence() {
        for said in [
            "zwz: could not list a.7z: PasswordRequired",
            "password required for ZIP member \"s\"",
            "provided password is incorrect",
            "MaybeBadPassword(Custom",
        ] {
            assert_eq!(sentence(said), LOCKED, "{said}");
        }
        assert_eq!(sentence("unsupported ZIP member type: \"l\""), UNSAFE);
        assert_eq!(sentence("invalid Zip archive: Could not find EOCD"), BROKEN);
        assert_eq!(sentence("could not list password.zip: bad data"), BROKEN);
    }
}
