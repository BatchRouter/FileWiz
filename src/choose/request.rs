//! One request as JSON. It comes from another app, so every text is data:
//! lengths are limited here, and texts are cleaned before they are shown.
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const MOST_BYTES: usize = 4 << 20;
const MOST_FILTERS: usize = 64;
const MOST_RULES: usize = 128;
const MOST_CHOICES: usize = 16;
const MOST_OPTIONS: usize = 64;
const MOST_FILES: usize = 256;
const MOST_PATTERN: usize = 256;
const MOST_ID: usize = 256;
const MOST_PATH: usize = 4096;
/// More characters than this make no sense in a label.
const MOST_LABEL: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Mode {
    #[default]
    Open,
    Save,
    /// Several names into one folder.
    SaveInto,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Filter {
    pub name: String,
    /// 0 is a pattern such as `*.png`, 1 a MIME kind.
    pub rules: Vec<(u32, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// Empty for a box to tick, whose value is `true` or `false`.
    pub options: Vec<(String, String)>,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Request {
    pub mode: Mode,
    pub app: String,
    /// Such as `x11:1a00003`.
    pub parent: String,
    pub title: String,
    /// What the app wants on the button.
    pub accept: String,
    pub multiple: bool,
    /// Folders are chosen, not files.
    pub folder: bool,
    pub filters: Vec<Filter>,
    /// The place of the filter to start with.
    pub filter: usize,
    pub choices: Vec<Choice>,
    pub current_folder: Vec<u8>,
    pub current_name: String,
    pub current_file: Vec<u8>,
    pub files: Vec<Vec<u8>>,
}

/// Only what the person chose.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Answer {
    pub uris: Vec<String>,
    /// The place of the chosen filter, when there were any.
    pub filter: Option<usize>,
    pub choices: Vec<(String, String)>,
}

/// A text of another app as one short line without control characters or
/// marks that turn the reading direction around.
pub fn clean(text: &str, most: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{200b}'..='\u{200f}')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    let spaced: String = text
        .chars()
        .take(most.saturating_mul(4))
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    words.join(" ").chars().take(most).collect()
}

/// A label, without the `_` that marks a key in other toolkits.
pub fn label(text: &str) -> String {
    let marked = clean(text, MOST_LABEL * 2);
    let mut plain = String::new();
    let mut letters = marked.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '_' {
            plain.push(letter);
        } else if letters.next_if_eq(&'_').is_some() {
            plain.push('_');
        }
    }
    plain.chars().take(MOST_LABEL).collect()
}

/// A path as sent, up to the zero byte that ends it.
fn bytes(mut path: Vec<u8>) -> Vec<u8> {
    let end = path.iter().position(|&byte| byte == 0);
    path.truncate(end.unwrap_or(path.len()));
    path
}

impl Request {
    pub fn read(text: &[u8]) -> Result<Self, String> {
        const BROKEN: &str = "The request cannot be read.";
        if text.len() > MOST_BYTES {
            return Err(BROKEN.into());
        }
        let mut request: Self = serde_json::from_slice(text).map_err(|_| BROKEN)?;
        request.limit()?;
        Ok(request)
    }

    fn limit(&mut self) -> Result<(), String> {
        self.filters.truncate(MOST_FILTERS);
        for filter in &mut self.filters {
            filter.rules.retain(|(_, rule)| rule.len() <= MOST_PATTERN);
            filter.rules.truncate(MOST_RULES);
        }
        self.filter = self.filter.min(self.filters.len().saturating_sub(1));
        self.choices.retain(|choice| {
            let short = |text: &String| text.len() <= MOST_ID;
            short(&choice.id) && choice.options.iter().all(|(id, _)| short(id))
        });
        self.choices.truncate(MOST_CHOICES);
        for choice in &mut self.choices {
            choice.options.truncate(MOST_OPTIONS);
            let known = choice.options.iter().any(|(id, _)| *id == choice.value);
            if choice.options.is_empty() {
                choice.value = (choice.value == "true").to_string();
            } else if !known {
                choice.value = choice.options[0].0.clone();
            }
        }
        for path in [&mut self.current_folder, &mut self.current_file] {
            *path = bytes(std::mem::take(path));
            if path.len() > MOST_PATH {
                path.clear();
            }
        }
        if self.files.len() > MOST_FILES {
            return Err("Too many files were named.".into());
        }
        for file in &mut self.files {
            *file = bytes(std::mem::take(file));
            let plain = !matches!(file.as_slice(), b"" | b"." | b"..") && !file.contains(&b'/');
            if !plain {
                return Err("A file name in the request is not valid.".into());
            }
        }
        if self.mode == Mode::SaveInto && self.files.is_empty() {
            return Err("No file was named.".into());
        }
        Ok(())
    }

    /// The names to save into the chosen folder.
    pub fn file_names(&self) -> Vec<OsString> {
        let names = self.files.iter().cloned();
        names.map(OsString::from_vec).collect()
    }

    /// An absolute path the app named, if it did.
    pub fn path(bytes: &[u8]) -> Option<PathBuf> {
        let path = PathBuf::from(OsString::from_vec(bytes.to_vec()));
        path.is_absolute().then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_limited_and_its_paths_end_at_the_zero_byte() {
        let long = "x".repeat(MOST_PATTERN + 1);
        let text = format!(
            r#"{{"mode":"Save","filter":9,"filters":[{{"name":"a","rules":[[0,"*.a"],[0,"{long}"]]}}],
               "choices":[{{"id":"c","label":"C","options":[["1","One"]],"value":"7"}},
                          {{"id":"b","label":"B","options":[],"value":"yes"}}],
               "current_folder":[47,255,0,1]}}"#
        );
        let request = Request::read(text.as_bytes()).unwrap();
        assert_eq!(request.filter, 0);
        assert_eq!(request.filters[0].rules.len(), 1);
        assert_eq!(request.choices[0].value, "1");
        assert_eq!(request.choices[1].value, "false");
        assert_eq!(request.current_folder, [47, 255]);
        assert!(Request::path(&request.current_folder).is_some());
        assert!(Request::path(b"here").is_none());
    }

    #[test]
    fn broken_requests_and_names_with_slashes_are_refused() {
        assert!(Request::read(b"{").is_err());
        assert!(Request::read(br#"{"mode":"SaveInto"}"#).is_err());
        for name in ["[46,46]", "[97,47,98]", "[]"] {
            let text = format!(r#"{{"mode":"SaveInto","files":[{name}]}}"#);
            assert!(Request::read(text.as_bytes()).is_err(), "{name}");
        }
        let fine = Request::read(br#"{"mode":"SaveInto","files":[[97,0]]}"#).unwrap();
        assert_eq!(fine.file_names(), ["a"]);
    }

    #[test]
    fn texts_of_apps_are_one_clean_line() {
        assert_eq!(clean("a\nb\t\u{202e}c\u{0}", 80), "a b c");
        assert_eq!(clean(&"y".repeat(500), 10).len(), 10);
        assert_eq!(label("_Open"), "Open");
        assert_eq!(label("a__b"), "a_b");
    }
}
