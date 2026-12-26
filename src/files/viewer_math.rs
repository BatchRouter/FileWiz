//! What the viewer works out: order, zoom and turning. Nothing here draws.
use std::path::{Path, PathBuf};

use eframe::egui::{Pos2, Vec2, pos2, vec2};

use super::quick_load::{Class, classify};

/// How much one step of zoom changes.
pub(super) const ZOOM_STEP: f32 = 1.25;
/// The most that one pixel of a picture is stretched.
const MOST: f32 = 8.0;

/// Whether the viewer goes to a file with the arrow keys.
pub(super) fn counts(path: &Path, folder: bool) -> bool {
    matches!(classify(path, folder), Class::Picture | Class::Pdf)
}

/// The name of a file as a title. A name that is not text still gets one.
pub(super) fn title(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c == '\u{fffd}' || c.is_control() {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// One file of the folder, placed as the list of the folder places it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub path: PathBuf,
    pub key: String,
    /// When it was written and how long it is, to see that it changed.
    pub stamp: Option<(u64, u64)>,
}

impl Item {
    pub fn new(path: PathBuf) -> Self {
        let key = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .to_lowercase();
        Self {
            path,
            key,
            stamp: None,
        }
    }
}

/// Puts `shown` into a list in name order that lacks it, so that the arrows
/// still know what comes before and after. Returns its place.
pub(super) fn place(files: &mut Vec<Item>, shown: &Item) -> usize {
    if let Some(at) = files.iter().position(|item| item.path == shown.path) {
        return at;
    }
    let order = |item: &Item| (&item.key, &item.path) < (&shown.key, &shown.path);
    let at = files.partition_point(order);
    files.insert(at, shown.clone());
    at
}

/// The place `by` steps away, or `None` at an end of the folder.
pub(super) fn step(count: usize, at: usize, by: isize) -> Option<usize> {
    let to = at.saturating_add_signed(by).min(count.checked_sub(1)?);
    (to != at).then_some(to)
}

/// The size as it is seen after `turns` quarters.
pub(super) fn turned(size: Vec2, turns: u8) -> Vec2 {
    if turns % 2 == 1 {
        vec2(size.y, size.x)
    } else {
        size
    }
}

/// Where each corner of the picture comes from, from the top left and around,
/// after `turns` quarters to the right.
pub(super) fn corners(turns: u8) -> [Pos2; 4] {
    let plain = [
        pos2(0.0, 0.0),
        pos2(1.0, 0.0),
        pos2(1.0, 1.0),
        pos2(0.0, 1.0),
    ];
    std::array::from_fn(|n| plain[(n + 4 - usize::from(turns % 4)) % 4])
}

/// The scales, in points for one pixel of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scales {
    /// As large as fits, and never larger than it is.
    pub fit: f32,
    /// One pixel of the picture on one of the screen.
    pub real: f32,
    pub most: f32,
}

pub(super) fn scales(own: Vec2, room: Vec2, pixels_per_point: f32) -> Scales {
    let real = 1.0 / pixels_per_point;
    let fit = (room.x / own.x).min(room.y / own.y).min(real).max(1e-4);
    Scales {
        fit,
        real,
        most: real * MOST,
    }
}

impl Scales {
    /// The next scale from `now`. `None` means that it fits again.
    pub fn zoomed(&self, now: f32, factor: f32) -> Option<f32> {
        let next = (now * factor).min(self.most);
        (next > self.fit * 1.001).then_some(next)
    }
}

/// Where the middle of the picture goes so that the point at `at` stays under
/// the pointer. Both are counted from the middle of the room.
pub(super) fn around(pan: Vec2, at: Vec2, from: f32, to: f32) -> Vec2 {
    at - (at - pan) * (to / from)
}

/// A picture is never dragged further than to its own edge.
pub(super) fn held(pan: Vec2, size: Vec2, room: Vec2) -> Vec2 {
    let most = ((size - room) / 2.0).max(Vec2::ZERO);
    pan.clamp(-most, most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<Item> {
        names.iter().map(|name| Item::new(name.into())).collect()
    }

    #[test]
    fn pictures_and_pdf_files_count_and_nothing_else() {
        for name in ["a.png", "B.JPG", "c.jpeg", "d.pdf"] {
            assert!(counts(Path::new(name), false), "{name}");
        }
        for name in ["a.txt", "b.mp4", "c", "d.svg"] {
            assert!(!counts(Path::new(name), false), "{name}");
        }
        assert!(!counts(Path::new("folder.png"), true));
    }

    #[test]
    fn the_folder_has_two_ends_and_does_not_start_over() {
        assert_eq!(step(3, 0, 1), Some(1));
        assert_eq!(step(3, 2, 1), None);
        assert_eq!(step(3, 0, -1), None);
        assert_eq!(step(3, 1, isize::MAX), Some(2));
        assert_eq!(step(3, 1, isize::MIN), Some(0));
        assert_eq!(step(0, 0, 1), None);
    }

    #[test]
    fn a_file_that_is_gone_keeps_its_place_by_name() {
        let shown = Item::new("B.png".into());
        let mut list = files(&["a.png", "c.png"]);
        assert_eq!(place(&mut list, &shown), 1);
        assert_eq!(list, files(&["a.png", "B.png", "c.png"]));
        assert_eq!(place(&mut list, &shown), 1);
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn a_fitted_picture_is_never_made_larger_than_it_is() {
        let room = vec2(800.0, 600.0);
        assert_eq!(scales(vec2(100.0, 50.0), room, 1.0).fit, 1.0);
        assert_eq!(scales(vec2(1600.0, 600.0), room, 1.0).fit, 0.5);
        let twice = scales(vec2(100.0, 50.0), room, 2.0);
        assert_eq!((twice.fit, twice.real, twice.most), (0.5, 0.5, 4.0));
        assert!(scales(vec2(10.0, 10.0), vec2(-1.0, 0.0), 1.0).fit > 0.0);
    }

    #[test]
    fn zoom_stops_at_both_limits() {
        let scales = scales(vec2(1600.0, 1200.0), vec2(800.0, 600.0), 1.0);
        assert_eq!(scales.zoomed(0.5, 2.0), Some(1.0));
        assert_eq!(scales.zoomed(7.0, 2.0), Some(8.0));
        assert_eq!(scales.zoomed(0.6, 0.5), None);
    }

    #[test]
    fn the_point_under_the_pointer_stays_there() {
        let (pan, at) = (vec2(30.0, -10.0), vec2(120.0, 80.0));
        let next = around(pan, at, 0.5, 2.0);
        // The same pixel of the picture is under the pointer before and after.
        assert_eq!((at - pan) / 0.5, (at - next) / 2.0);
    }

    #[test]
    fn a_picture_is_dragged_no_further_than_its_edge() {
        let room = vec2(800.0, 600.0);
        let pan = vec2(900.0, -900.0);
        assert_eq!(held(pan, vec2(1000.0, 500.0), room), vec2(100.0, 0.0));
        assert_eq!(held(pan, vec2(100.0, 100.0), room), Vec2::ZERO);
    }

    #[test]
    fn turning_swaps_the_sides_and_moves_the_corners() {
        assert_eq!(turned(vec2(4.0, 3.0), 1), vec2(3.0, 4.0));
        assert_eq!(turned(vec2(4.0, 3.0), 2), vec2(4.0, 3.0));
        // A quarter to the right puts the bottom left corner at the top left.
        assert_eq!(corners(1)[0], pos2(0.0, 1.0));
        assert_eq!(corners(1)[1], pos2(0.0, 0.0));
        assert_eq!(corners(3)[0], pos2(1.0, 0.0));
        assert_eq!(corners(4), corners(0));
    }

    #[test]
    fn every_name_makes_a_title() {
        assert_eq!(title(Path::new("/a/Résumé 1.pdf")), "Résumé 1.pdf");
        assert_eq!(title(Path::new("/a/two\nlines.png")), "two?lines.png");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b"/a/caf\xe9.jpg");
            assert_eq!(title(Path::new(name)), "caf?.jpg");
        }
    }
}
