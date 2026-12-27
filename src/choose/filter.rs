//! The kinds of files an app offers. A pattern or a MIME kind only ever
//! compares names, so nothing in a filter can run anything.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::Filter;

/// The patterns of each filter, ready to compare.
#[derive(Debug, Default)]
pub struct Kinds(Vec<Vec<Vec<char>>>);

/// What the system knows about MIME kinds.
#[derive(Default)]
struct Database {
    globs: HashMap<String, Vec<String>>,
    parents: HashMap<String, Vec<String>>,
    aliases: HashMap<String, String>,
}

impl Database {
    fn read(folders: &[PathBuf]) -> Self {
        let mut found = Self::default();
        for folder in folders {
            let read = |name: &str| {
                let path = folder.join("mime").join(name);
                let small = std::fs::metadata(&path).is_ok_and(|data| data.len() <= 2 << 20);
                small
                    .then(|| std::fs::read_to_string(path).ok())
                    .flatten()
                    .unwrap_or_default()
            };
            found.add(&read("globs2"), &read("subclasses"), &read("aliases"));
        }
        found
    }

    fn add(&mut self, globs: &str, parents: &str, aliases: &str) {
        for line in globs.lines().filter(|line| !line.starts_with('#')) {
            let mut fields = line.split(':').skip(1);
            if let (Some(mime), Some(glob)) = (fields.next(), fields.next()) {
                let known = self.globs.entry(mime.into()).or_default();
                known.push(glob.into());
            }
        }
        for (child, parent) in parents.lines().filter_map(|line| line.split_once(' ')) {
            let known = self.parents.entry(child.into()).or_default();
            known.push(parent.into());
        }
        for (old, new) in aliases.lines().filter_map(|line| line.split_once(' ')) {
            self.aliases.insert(old.into(), new.into());
        }
    }

    /// Whether files of `kind` are files of `wanted` too.
    fn is_a(&self, kind: &str, wanted: &str) -> bool {
        let mut seen = HashSet::new();
        let mut open = vec![kind];
        while let Some(kind) = open.pop() {
            let media = wanted.strip_suffix("/*");
            let same = kind == wanted
                || media.is_some_and(|media| kind.split('/').next() == Some(media))
                // Every kind of text is plain text too.
                || wanted == "text/plain" && kind.starts_with("text/");
            if same {
                return true;
            }
            if seen.insert(kind) {
                open.extend(
                    self.parents
                        .get(kind)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                );
            }
        }
        false
    }

    fn globs_of(&self, wanted: &str) -> impl Iterator<Item = &str> {
        let wanted = self.aliases.get(wanted).map_or(wanted, String::as_str);
        let wanted = wanted.to_owned();
        let kinds = self.globs.iter();
        kinds
            .filter(move |(kind, _)| self.is_a(kind, &wanted))
            .flat_map(|(_, globs)| globs.iter().map(String::as_str))
    }
}

fn folded(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

impl Kinds {
    /// Reads the system's kinds. Takes a moment.
    pub fn read(filters: &[Filter], data_dirs: &[PathBuf]) -> Self {
        let mime = filters
            .iter()
            .any(|filter| filter.rules.iter().any(|(sort, _)| *sort == 1));
        let database = if mime {
            Database::read(data_dirs)
        } else {
            Database::default()
        };
        Self::new(filters, &database)
    }

    fn new(filters: &[Filter], database: &Database) -> Self {
        let patterns = |filter: &Filter| {
            let mut found = HashSet::new();
            for (sort, rule) in &filter.rules {
                match sort {
                    0 => drop(found.insert(folded(rule))),
                    1 if rule == "application/octet-stream" || rule == "*/*" => {
                        found.insert(vec!['*']);
                    }
                    1 => found.extend(database.globs_of(rule).map(folded)),
                    _ => {}
                }
            }
            found.into_iter().collect()
        };
        Self(filters.iter().map(patterns).collect())
    }

    /// Whether a file of this name is shown under the filter at `place`. A
    /// filter that nothing is known about hides nothing.
    pub fn shows(&self, place: usize, name: &str) -> bool {
        let Some(patterns) = self.0.get(place).filter(|patterns| !patterns.is_empty()) else {
            return true;
        };
        let name = folded(name);
        patterns.iter().any(|pattern| matches(pattern, &name))
    }
}

/// Where the set that starts at `at` ends, and whether `letter` is in it.
fn set(pattern: &[char], at: usize, letter: char) -> Option<(usize, bool)> {
    let mut next = at + 1;
    let not = matches!(pattern.get(next), Some('!' | '^'));
    next += usize::from(not);
    let first = next;
    let mut found = false;
    loop {
        let &from = pattern.get(next)?;
        if from == ']' && next > first {
            return Some((next + 1, found != not));
        }
        match (pattern.get(next + 1), pattern.get(next + 2)) {
            (Some('-'), Some(&to)) if to != ']' => {
                found |= (from..=to).contains(&letter);
                next += 3;
            }
            _ => {
                found |= from == letter;
                next += 1;
            }
        }
    }
}

/// A shell pattern with `*`, `?` and sets. It only ever goes back to the last
/// `*`, so a hostile pattern cannot take long.
fn matches(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        let step = match pattern.get(p) {
            Some('*') => {
                star = Some((p + 1, n));
                p += 1;
                continue;
            }
            Some('?') => Some(p + 1),
            Some('[') => match set(pattern, p, name[n]) {
                Some((end, inside)) => inside.then_some(end),
                None => (name[n] == '[').then_some(p + 1),
            },
            Some(&letter) => (letter == name[n]).then_some(p + 1),
            None => None,
        };
        match (step, star) {
            (Some(next), _) => (p, n) = (next, n + 1),
            (None, Some((after, held))) => {
                star = Some((after, held + 1));
                (p, n) = (after, held + 1);
            }
            (None, None) => return false,
        }
    }
    pattern[p..].iter().all(|&letter| letter == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(sort: u32, rule: &str) -> Filter {
        Filter {
            name: String::new(),
            rules: vec![(sort, rule.into())],
        }
    }

    #[test]
    fn patterns_ignore_upper_and_lower_case() {
        let filters = [
            filter(0, "*.PNG"),
            filter(0, "*.[jJ][pP]g"),
            filter(0, "a?[0-9]*"),
        ];
        let kinds = Kinds::read(&filters, &[]);
        assert!(kinds.shows(0, "Photo.png") && !kinds.shows(0, "photo.png.txt"));
        assert!(kinds.shows(1, "A.JPG") && !kinds.shows(1, "a.gif"));
        assert!(kinds.shows(2, "ab7.txt") && !kinds.shows(2, "ab.txt"));
        assert!(kinds.shows(9, "anything"));
    }

    #[test]
    fn broken_and_hostile_patterns_are_only_names() {
        let hostile = "*a".repeat(60) + "b";
        let filters = [filter(0, "[abc"), filter(0, &hostile), filter(7, "$(rm)")];
        let kinds = Kinds::read(&filters, &[]);
        assert!(kinds.shows(0, "[abc") && !kinds.shows(0, "a"));
        assert!(!kinds.shows(1, &"a".repeat(255)));
        assert!(kinds.shows(2, "anything"));
    }

    #[test]
    fn mime_kinds_include_their_subclasses_and_aliases() {
        let mut database = Database::default();
        database.add(
            "50:text/x-python:*.py\n50:text/plain:*.txt\n50:image/png:*.png\n50:application/x-sh:*.sh",
            "application/x-sh text/plain",
            "text/x-old text/x-python",
        );
        let filters = [
            filter(1, "text/plain"),
            filter(1, "image/*"),
            filter(1, "text/x-old"),
            filter(1, "made/up"),
        ];
        let kinds = Kinds::new(&filters, &database);
        for name in ["a.txt", "a.PY", "a.sh"] {
            assert!(kinds.shows(0, name), "{name}");
        }
        assert!(!kinds.shows(0, "a.png"));
        assert!(kinds.shows(1, "a.png") && !kinds.shows(1, "a.txt"));
        assert!(kinds.shows(2, "a.py") && !kinds.shows(2, "a.txt"));
        assert!(kinds.shows(3, "a.txt"));
    }
}
