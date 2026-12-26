//! Copies files with CopyWiz, and shows how far a copy is.
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use copywiz_core::Live;
use eframe::egui::{self, Align2, Ui, vec2};
use wiz_ui::{
    Header, Product,
    transfer::{self, Action, Amount, Speed, State, Transfer},
};

/// One copy or move, from its first look at the files to the end. The clones
/// are one and the same.
#[derive(Clone, Default)]
pub struct Progress(Arc<Shared>);

#[derive(Default)]
struct Shared {
    live: Arc<Live>,
    work: Mutex<Work>,
}

#[derive(Default)]
struct Work {
    /// Set while it runs.
    begun: Option<Instant>,
    cut: bool,
    places: String,
    /// The folders the items are in.
    from: Vec<PathBuf>,
}

impl Progress {
    pub(crate) fn begin(&self, paths: &[PathBuf], destination: &Path, cut: bool) {
        let mut from: Vec<_> = (paths.iter())
            .filter_map(|path| path.parent().map(Path::to_owned))
            .collect();
        from.sort();
        from.dedup();
        let to = name(destination);
        let places = match from.as_slice() {
            [from] if from == destination => format!("In {to}"),
            [from] => format!("From {} to {to}", name(from)),
            _ => format!("To {to}"),
        };
        if let Ok(mut work) = self.0.work.lock() {
            *work = Work {
                begun: Some(Instant::now()),
                cut,
                places,
                from,
            };
        }
    }

    /// Everything that will be copied is known now.
    pub(crate) fn expect(&self, files: u64, bytes: u64) {
        self.0.live.expect(files, bytes);
    }

    pub(crate) fn finish(&self) {
        if let Ok(mut work) = self.0.work.lock() {
            work.begun = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn pause(&self) {
        self.0.live.pause();
    }

    #[cfg(all(test, windows))]
    pub(crate) fn resume(&self) {
        self.0.live.resume();
    }

    pub fn stop(&self) {
        self.0.live.stop();
    }

    pub fn stopping(&self) -> bool {
        self.0.live.is_stopped()
    }
}

/// The last part of a path, or all of it for a drive.
fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The part of a window that shows a copy: how far it is, a graph of its speed
/// and buttons to pause and stop it.
pub struct Card {
    progress: Progress,
    speed: Speed,
    details: bool,
    /// The height that its own window has room for.
    fitted: f32,
    /// Why it did not finish. It stays until the person closes it.
    failure: Option<String>,
}

impl Default for Card {
    fn default() -> Self {
        Self {
            progress: Progress::default(),
            speed: Speed::default(),
            details: true,
            fitted: WINDOW.y,
            failure: None,
        }
    }
}

/// What is done before this has passed needs no window.
const PATIENCE: Duration = Duration::from_millis(400);
/// The size of a new window.
const WINDOW: egui::Vec2 = vec2(470.0, 500.0);

impl Card {
    /// Starts to show another copy.
    pub fn follow(&mut self) -> Progress {
        self.progress = Progress::default();
        self.speed = Speed::default();
        self.fitted = WINDOW.y;
        self.failure = None;
        self.progress.clone()
    }

    /// Whether a copy has been running for long enough to be shown. Ask in every
    /// frame, because this also remembers how fast it goes.
    pub fn visible(&mut self, ctx: &egui::Context) -> bool {
        let shown = self.follow_up();
        if shown {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        shown
    }

    /// Like [`Self::visible`], for a program that has no window yet. Ask about
    /// ten times a second.
    pub fn follow_up(&mut self) -> bool {
        let begun = (self.progress.0.work.lock()).map_or(None, |work| work.begun);
        let Some(begun) = begun else {
            return self.failure.is_some();
        };
        let (amount, state) = self.now();
        let time = begun.elapsed();
        (self.speed).record(time.as_secs_f64(), amount, state != State::Running);
        time > PATIENCE
    }

    /// Shows why the copy did not finish, until the person closes it.
    pub fn fail(&mut self, why: String) {
        self.failure = Some(why);
    }

    pub fn failed(&self) -> bool {
        self.failure.is_some()
    }

    fn now(&self) -> (Amount, State) {
        let live = &self.progress.0.live;
        let amount = Amount {
            files: live.files(),
            bytes: live.bytes(),
        };
        let state = if self.failure.is_some() {
            State::Failed
        } else if live.is_stopped() {
            State::Stopping
        } else if live.is_paused() {
            State::Paused
        } else if amount.files.1 == 0 {
            State::Looking
        } else {
            State::Running
        };
        (amount, state)
    }

    /// Draws the copy, as wide as there is room. `roomy` is `false` where the
    /// graph and the numbers would not fit.
    pub fn show(&mut self, ui: &mut Ui, roomy: bool) {
        let (amount, state) = self.now();
        let shared = &self.progress.0;
        let live = &shared.live;
        let Ok(work) = shared.work.lock() else {
            return;
        };
        let verb = if work.cut { "Moving" } else { "Copying" };
        let title = match amount.files.1 {
            _ if self.failure.is_some() => "This did not finish".to_owned(),
            0 => format!("{verb} files"),
            files => format!("{verb} {}", transfer::files(files)),
        };
        let current = live.current();
        let inner = (work.from.iter()).find_map(|from| current.strip_prefix(from).ok());
        let transfer = Transfer {
            title: &title,
            places: &work.places,
            current: &match &self.failure {
                Some(why) => why.into(),
                None => inner.unwrap_or(&current).to_string_lossy(),
            },
            amount,
            speed: &self.speed,
            state,
            can_pause: true,
        };
        let mut details = self.details && roomy;
        let action = transfer.show(ui, &mut details);
        if roomy {
            self.details = details;
        }
        match action {
            Some(Action::Pause) => live.pause(),
            Some(Action::Resume) => live.resume(),
            Some(Action::Stop) => live.stop(),
            Some(Action::Close) => self.failure = None,
            None => {}
        }
    }

    /// Draws it in a window of its own. Closing that window stops the copy.
    pub fn show_window(&mut self, ctx: &egui::Context) {
        let id = egui::ViewportId::from_hash_of("filewiz-copy");
        let builder = wiz_ui::start::fit(self.window());
        ctx.show_viewport_immediate(id, builder, |ui, _| self.fill_window(ui));
    }

    /// The window that [`Self::fill_window`] is made for.
    pub fn window(&self) -> egui::ViewportBuilder {
        wiz_ui::frameless(egui::ViewportBuilder::default())
            .with_title(self.title().1)
            .with_inner_size(WINDOW)
            .with_min_inner_size([360.0, 190.0])
    }

    /// What it does, and that with how far it is.
    fn title(&self) -> (&'static str, String) {
        let cut = (self.progress.0.work.lock()).is_ok_and(|work| work.cut);
        let title = if cut { "Moving files" } else { "Copying files" };
        let share = (self.now().0.part() * 100.0).floor();
        (title, format!("{share:.0}% {title}"))
    }

    /// Draws the header and the copy in a window that has nothing else. Closing
    /// the window stops the copy, and the window stays until that is done.
    pub fn fill_window(&mut self, ui: &mut Ui) {
        if ui.input(|input| input.viewport().close_requested()) {
            self.failure = None;
            if (self.progress.0.work.lock()).is_ok_and(|work| work.begun.is_some()) {
                self.progress.stop();
                ui.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        let window = ui.max_rect().size();
        Header::new(Product::CopyWiz)
            .title(self.title().0)
            .window()
            .show_inside(ui, |_| {});
        let margin = 18.0;
        let frame = egui::Frame::new()
            .fill(wiz_ui::palette(ui.ctx()).panel)
            .inner_margin(margin);
        let used = egui::CentralPanel::default()
            .frame(frame)
            .show_inside(ui, |ui| {
                // The panel itself always fills the window.
                let view = ui.scope(|ui| self.show(ui, true));
                view.response.rect.height()
            })
            .inner;
        // The window follows the details, and is the person's own size until
        // they open or close.
        let height = (used + wiz_ui::header::HEIGHT + 2.0 * margin).ceil();
        if height != self.fitted {
            self.fitted = height;
            let size = vec2(window.x, height);
            ui.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }

    /// Draws it in a corner on top of the rest of the window.
    pub fn show_in_corner(&mut self, ctx: &egui::Context) {
        let colors = wiz_ui::palette(ctx);
        let margin = 16.0;
        let room = ctx.content_rect();
        let width = (room.width() - 4.0 * margin).min(420.0);
        let frame = egui::Frame::new()
            .fill(colors.panel)
            .stroke(egui::Stroke::new(1.0_f32, colors.line))
            .corner_radius(10)
            .inner_margin(margin)
            .shadow(egui::Shadow {
                offset: [0, 6],
                blur: 24,
                spread: 0,
                color: egui::Color32::from_black_alpha(90),
            });
        egui::Area::new("filewiz-copy".into())
            .anchor(Align2::RIGHT_BOTTOM, vec2(-margin, -44.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(width);
                    self.show(ui, room.height() > 540.0);
                });
            });
    }
}

/// Copies one file, or everything in a folder, to a new name. `checked` reads
/// both sides again and compares them. On an error some of it can be there.
pub(crate) fn copy(
    from: &Path,
    to: &Path,
    checked: bool,
    progress: &Progress,
) -> Result<(), String> {
    let small = std::fs::metadata(from)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() < 16 << 20);
    let options = copywiz_core::Options {
        // One small file does not need a team of threads.
        threads: usize::from(small),
        verify: checked,
        // The caller does this on Linux, together with tags and access lists.
        preserve_times: cfg!(windows),
        preserve_permissions: cfg!(windows),
        preserve_owner: false,
        // Only the copy of Windows itself keeps every stream of a file, such as
        // the mark that it came from the internet.
        force_strategy: cfg!(windows).then_some(copywiz_core::CopyStrategy::OsCopy),
        live: Some(progress.0.live.clone()),
        ..Default::default()
    };
    let summary = copywiz_core::copy(from, to, &options);
    if progress.stopping() {
        return Err(STOPPED.into());
    }
    let summary = summary.map_err(|error| failed(from, &error.to_string()))?;
    if summary.ok() {
        return Ok(());
    }
    Err(match summary.errors.first() {
        Some(error) => failed(Path::new(&error.path), &error.message),
        None if summary.verify_mismatches > 0 => failed(from, "the copy is not the same"),
        None => failed(from, &io::Error::other("it is incomplete").to_string()),
    })
}

/// What a copy says that the person has stopped.
pub(crate) const STOPPED: &str = "Stopped. Nothing was left half done.";

fn failed(path: &Path, why: &str) -> String {
    format!("Couldn’t copy “{}” ({why}).", name(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_shown_until_it_ends() {
        let context = egui::Context::default();
        let mut card = Card::default();
        assert!(!card.visible(&context));
        let progress = card.follow();
        let paths = [PathBuf::from("/home/me/Downloads/a"), "/b".into()];
        progress.begin(&paths[..1], Path::new("/media/Backup"), false);
        let work = || progress.0.work.lock().unwrap();
        assert_eq!(work().places, "From Downloads to Backup");
        assert!(!card.visible(&context));
        work().begun = Instant::now().checked_sub(PATIENCE * 2);
        assert!(card.visible(&context));
        progress.finish();
        assert!(!card.visible(&context));
        card.fail("The disk is full.".into());
        assert!(card.visible(&context) && card.failed());
        card.follow();
        assert!(!card.visible(&context));
        progress.begin(&paths, Path::new("/"), true);
        assert_eq!(work().places, "To /");
        progress.begin(&paths[..1], Path::new("/home/me/Downloads"), false);
        assert_eq!(work().places, "In Downloads");
    }

    #[test]
    fn a_folder_is_copied_and_checked() {
        let base = std::env::temp_dir().join(format!("filewiz-copying-{}", std::process::id()));
        let from = base.join("from");
        std::fs::create_dir_all(from.join("deep/er")).unwrap();
        std::fs::write(from.join("a.txt"), "one").unwrap();
        std::fs::write(from.join("deep/er/b.bin"), vec![7; 100_000]).unwrap();
        let progress = Progress::default();
        progress.expect(2, 100_003);
        copy(&from, &base.join("to"), true, &progress).unwrap();
        assert_eq!(std::fs::read(base.join("to/a.txt")).unwrap(), b"one");
        assert_eq!(
            std::fs::read(base.join("to/deep/er/b.bin")).unwrap().len(),
            100_000
        );
        let live = &progress.0.live;
        assert_eq!((live.files(), live.bytes()), ((2, 2), (100_003, 100_003)));
        assert!(copy(&base.join("missing"), &base.join("other"), false, &progress).is_err());
        progress.stop();
        let stopped = copy(&from, &base.join("third"), false, &progress).unwrap_err();
        assert_eq!(stopped, STOPPED);
        std::fs::remove_dir_all(base).unwrap();
    }
}
