//! One drag can visit a row, sidebar, tab or breadcrumb before it leaves the window.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Context, CursorIcon, DragAndDrop, Pos2, Response, Ui};

use super::{Browser, Prompt, is_trash};

struct Files(Vec<PathBuf>);

// egui hit-tests the last pointer position in a frame. A fast drag may
// already be over a different row when its initial press is processed.
#[derive(Default)]
pub(super) struct Gesture {
    press: Option<Pos2>,
    pub origin: Option<Pos2>,
}

impl Gesture {
    fn update(&mut self, input: &egui::InputState) {
        self.origin = None;
        for event in &input.raw.events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => self.press = Some(*pos),
                egui::Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                }
                | egui::Event::WindowFocused(false) => self.press = None,
                _ => {}
            }
        }
        if let (Some(start), Some(end)) = (self.press, input.pointer.interact_pos())
            && start.distance(end) > 6.0
        {
            self.origin = self.press.take();
        }
        if !input.pointer.primary_down() {
            self.press = None;
        }
    }
}

#[derive(Clone)]
struct Hover {
    pos: Pos2,
    destination: Option<PathBuf>,
}

fn hover_id() -> egui::Id {
    egui::Id::new("filewiz-drop-position")
}

pub(super) fn target(ui: &Ui, response: &Response, path: &Path) {
    let rect = response.rect.intersect(ui.clip_rect());
    let hit = ui.ctx().data_mut(|data| {
        let Some(hover) = data
            .get_temp_mut_or_default::<Option<Hover>>(hover_id())
            .as_mut()
        else {
            return false;
        };
        if !rect.contains(hover.pos) {
            return false;
        }
        hover.destination = Some(path.to_owned());
        true
    });
    if hit {
        let accent = wiz_ui::palette(ui.ctx()).accent;
        ui.painter()
            .rect_stroke(rect, 5.0, (2.0, accent), egui::StrokeKind::Inside);
        ui.ctx().set_cursor_icon(CursorIcon::Copy);
    }
}

fn sources<'a>(
    path: &Path,
    selection: &HashSet<PathBuf>,
    visible: impl Iterator<Item = &'a Path>,
) -> Vec<PathBuf> {
    if !selection.contains(path) {
        return vec![path.to_owned()];
    }
    // A filename filter may hide part of a previous selection.
    visible
        .filter(|p| selection.contains(*p))
        .map(Path::to_owned)
        .collect()
}

pub(super) fn begin(ctx: &Context, path: &Path, tab: &super::Tab, visible: &[&super::model::Row]) {
    let paths = sources(
        path,
        &tab.selection,
        visible.iter().map(|r| r.entry.path.as_path()),
    );
    DragAndDrop::set_payload(ctx, Files(paths));
    ctx.request_repaint();
}

fn incoming(input: &egui::InputState) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    input
        .raw
        .dropped_files
        .iter()
        .filter_map(|file| file.path.as_ref())
        .filter(|path| path.is_absolute() && seen.insert(*path))
        .cloned()
        .collect()
}

// During a Windows OLE drag winit reports files but may not send cursor moves.
#[cfg(windows)]
fn client_pointer(ctx: &Context, owner: isize) -> Option<Pos2> {
    use windows_sys::Win32::{
        Foundation::POINT, Graphics::Gdi::ScreenToClient, UI::WindowsAndMessaging::GetCursorPos,
    };
    let mut pt = POINT::default();
    if owner == 0
        || unsafe { GetCursorPos(&mut pt) == 0 || ScreenToClient(owner as _, &mut pt) == 0 }
    {
        return None;
    }
    Some(egui::pos2(pt.x as f32, pt.y as f32) / ctx.pixels_per_point())
}

impl Browser {
    pub(super) fn can_drag(&self) -> bool {
        self.probe.is_none()
            && !self.settings_open
            && !self.choosing()
            && !self.dialog_open()
            && !self.quick_is_open()
            && self.available()
            && !is_trash(&self.tab().path)
            && self.inside().is_none()
    }

    pub(super) fn prepare_drop(&mut self, ctx: &Context) {
        let internal = DragAndDrop::has_payload_of_type::<Files>(ctx);
        if !internal && self.can_drag() {
            ctx.input(|i| self.gesture.update(i));
        } else {
            self.gesture = Gesture::default();
        }
        let external =
            ctx.input(|i| !i.raw.hovered_files.is_empty() || !i.raw.dropped_files.is_empty());
        let mut pos = None;
        if (internal || external || self.gesture.origin.is_some()) && self.can_drag() {
            pos = ctx.pointer_latest_pos();
            #[cfg(windows)]
            if external {
                pos = client_pointer(ctx, self.owner).or(pos);
                ctx.request_repaint_after(std::time::Duration::from_millis(32));
            }
        } else if internal {
            DragAndDrop::clear_payload(ctx);
        }
        ctx.data_mut(|d| {
            d.insert_temp(
                hover_id(),
                pos.map(|pos| Hover {
                    pos,
                    destination: None,
                }),
            )
        });
    }

    pub(super) fn finish_drop(&mut self, ctx: &Context) {
        if !self.can_drag() {
            return;
        }
        let internal = DragAndDrop::payload::<Files>(ctx);
        let hover = ctx
            .data_mut(|d| d.remove_temp::<Option<Hover>>(hover_id()))
            .flatten();
        if let Some(files) = internal {
            if ctx.input(|i| i.pointer.primary_released()) {
                DragAndDrop::clear_payload(ctx);
                if let Some(destination) = hover.and_then(|h| h.destination) {
                    self.confirm_drop(files.0.clone(), destination);
                }
                return;
            }
            if !ctx.input(|i| i.pointer.primary_down()) {
                DragAndDrop::clear_payload(ctx);
                return;
            }
            #[cfg(windows)]
            if client_pointer(ctx, self.owner).is_some_and(|p| !ctx.viewport_rect().contains(p)) {
                DragAndDrop::clear_payload(ctx);
                ctx.stop_dragging();
                self.drag_release = Some(ctx.pointer_latest_pos().unwrap_or(Pos2::ZERO));
                if let Err(message) = super::native_drag::start(self.owner, &files.0) {
                    self.status = Some((message, true));
                }
                ctx.request_repaint();
                return;
            }
            if let Some(h) = hover {
                let name = match files.0.as_slice() {
                    [path] => path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    many => format!("{} items", many.len()),
                };
                let label = if h.destination.is_some() {
                    format!("Copy {name}")
                } else {
                    name
                };
                let painter =
                    ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, hover_id()));
                let colors = wiz_ui::palette(ctx);
                let text =
                    painter.layout_no_wrap(label, egui::FontId::proportional(13.0), colors.text);
                let pos = h.pos + egui::vec2(18.0, 20.0);
                painter.rect_filled(
                    egui::Rect::from_min_size(pos, text.size()).expand(6.0),
                    5.0,
                    colors.active,
                );
                painter.galley(pos, text, colors.text);
            }
        } else {
            let paths = ctx.input(incoming);
            if !paths.is_empty() {
                let destination = hover
                    .and_then(|h| h.destination)
                    .unwrap_or_else(|| self.tab().path.clone());
                self.confirm_drop(paths, destination);
            }
        }
    }

    fn confirm_drop(&mut self, paths: Vec<PathBuf>, destination: PathBuf) {
        if paths.is_empty() || is_trash(&destination) {
            return;
        }
        if paths.iter().any(|source| destination.starts_with(source)) {
            self.status = Some((
                "Choose a destination outside the dragged folder.".into(),
                true,
            ));
            return;
        }
        self.prompt = Some(Prompt::CopyDrop { paths, destination });
    }

    #[cfg(windows)]
    pub(super) fn release_drag(&mut self, raw: &mut egui::RawInput) {
        // The native drag loop consumes the final mouse-up, even on cancellation.
        if let Some(pos) = self.drag_release.take() {
            raw.events.insert(
                0,
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: raw.modifiers,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_drop_targets_the_hovered_folder_once_and_requires_confirmation() {
        let ctx = Context::default();
        let root = std::env::temp_dir();
        let mut browser = Browser::new(root.clone(), 0, &ctx, true).unwrap();
        let tab = browser.tab_mut();
        tab.apply_listing(Ok(super::super::model::Listing {
            rows: vec![],
            folders: 0,
            limited: false,
            skipped: 0,
            archive: None,
        }));
        let folder = root.join("destination");
        let file = root.join("example.txt");
        let input = egui::RawInput {
            events: vec![egui::Event::PointerMoved(egui::pos2(32.0, 32.0))],
            dropped_files: [file.clone(), file.clone(), PathBuf::from("relative")]
                .map(|path| egui::DroppedFile {
                    path: Some(path),
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            browser.prepare_drop(ui.ctx());
            let response = ui.allocate_response(egui::vec2(100.0, 100.0), egui::Sense::click());
            target(ui, &response, &folder);
            browser.finish_drop(ui.ctx());
        });
        assert!(
            matches!(browser.prompt.take(), Some(Prompt::CopyDrop { paths, destination })
            if paths == [file] && destination == folder)
        );
        assert!(!browser.operating);
        browser.confirm_drop(vec![folder.clone()], folder.join("child"));
        assert!(browser.prompt.is_none());
    }

    #[test]
    fn drag_follows_visible_selection_in_listing_order() {
        let paths = ["photo2", "photo10", "hidden"].map(PathBuf::from);
        let selection = HashSet::from(paths.clone());
        let visible = || paths[..2].iter().map(PathBuf::as_path);
        assert_eq!(sources(&paths[1], &selection, visible()), paths[..2]);
        let other = Path::new("another");
        assert_eq!(sources(other, &selection, visible()), vec![other]);
    }
}
