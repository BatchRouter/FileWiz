use std::time::{Duration, Instant};

use eframe::egui::{Context, RawInput};

use super::*;

/// A folder of made-up files. Their insides do not matter for the order.
fn folder(name: &str, files: &[&str]) -> PathBuf {
    let base = std::env::temp_dir().join(format!("filewiz-view-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    for file in files {
        std::fs::write(base.join(file), "x").unwrap();
    }
    base
}

fn settle(viewer: &mut Viewer, ctx: &Context) {
    let until = Instant::now() + Duration::from_secs(5);
    while viewer.listing {
        viewer.poll(ctx);
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn open(base: &Path, name: &str) -> (Viewer, Context) {
    let ctx = Context::default();
    let _ = ctx.run_ui(RawInput::default(), |_| {});
    let mut viewer = Viewer::new(base.join(name), 0, &ctx, false).unwrap();
    viewer.watcher = None;
    settle(&mut viewer, &ctx);
    (viewer, ctx)
}

fn names(viewer: &Viewer) -> Vec<String> {
    viewer.files.iter().map(|item| title(&item.path)).collect()
}

#[test]
fn the_arrows_go_through_pictures_and_pdf_files_in_name_order() {
    let base = folder(
        "order",
        &["c.pdf", "B.png", "a.jpg", "notes.txt", ".hidden.png"],
    );
    std::fs::create_dir(base.join("z.png")).unwrap();
    let (mut viewer, ctx) = open(&base, "B.png");
    // A dot hides a file everywhere but on Windows.
    let pictures = |viewer: &Viewer| {
        let mut names = names(viewer);
        names.retain(|name| !cfg!(windows) || name != ".hidden.png");
        names
    };
    assert_eq!(pictures(&viewer), ["a.jpg", "B.png", "c.pdf"]);
    viewer.run(&ctx, Command::Step(isize::MAX));
    assert_eq!(title(viewer.path()), "c.pdf");
    viewer.run(&ctx, Command::Step(1));
    assert_eq!(title(viewer.path()), "c.pdf");
    assert!(viewer.said.is_some());
    viewer.run(&ctx, Command::Step(isize::MIN));
    let first = if cfg!(windows) {
        ".hidden.png"
    } else {
        "a.jpg"
    };
    assert_eq!(title(viewer.path()), first);
    assert!(viewer.said.is_none());
    // A hidden file that was asked for is there, with its hidden neighbours.
    let (hidden, _) = open(&base, ".hidden.png");
    assert_eq!(names(&hidden)[0], ".hidden.png");
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_new_file_starts_fitted_and_unturned() {
    let base = folder("fresh", &["a.png", "b.png"]);
    let (mut viewer, ctx) = open(&base, "a.png");
    viewer.run(&ctx, Command::Turn(3));
    viewer.zoom = Some(2.0);
    assert_eq!(viewer.turns, 3);
    viewer.run(&ctx, Command::Step(1));
    assert_eq!((viewer.turns, viewer.zoom, viewer.page), (0, None, 1));
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_file_deleted_or_changed_outside_is_seen() {
    let base = folder("outside", &["a.png", "b.png", "c.png"]);
    let (mut viewer, ctx) = open(&base, "b.png");
    std::fs::write(base.join("b.png"), "longer").unwrap();
    viewer.list();
    settle(&mut viewer, &ctx);
    assert!(!viewer.gone);
    assert_eq!(viewer.files[1].stamp.unwrap().1, 6);
    std::fs::remove_file(base.join("b.png")).unwrap();
    viewer.list();
    settle(&mut viewer, &ctx);
    assert!(viewer.gone);
    assert_eq!(names(&viewer), ["a.png", "b.png", "c.png"]);
    viewer.run(&ctx, Command::Step(1));
    assert_eq!(title(viewer.path()), "c.png");
    assert_eq!(names(&viewer), ["a.png", "c.png"]);
    assert!(!viewer.gone);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn after_the_trash_comes_the_next_file_and_then_nothing() {
    let base = folder("trash", &["a.png", "b.png", "c.png"]);
    let (mut viewer, ctx) = open(&base, "b.png");
    viewer.remove(&base.join("b.png"));
    assert_eq!(title(viewer.path()), "c.png");
    viewer.remove(&base.join("c.png"));
    assert_eq!(title(viewer.path()), "a.png");
    viewer.remove(&base.join("a.png"));
    assert!(viewer.empty);
    viewer.run(&ctx, Command::Trash);
    assert!(!viewer.asking);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_pages_of_a_pdf_stop_at_both_ends() {
    let base = folder("pages", &["a.pdf"]);
    let (mut viewer, _) = open(&base, "a.pdf");
    viewer.turn_page(-1);
    assert_eq!(viewer.page, 1);
    viewer.pages = Some(3);
    viewer.turn_page(9);
    assert_eq!(viewer.page, 3);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_key_with_shift_or_ctrl_wins_over_the_key_alone() {
    for (place, (modifiers, key, _)) in KEYS.iter().enumerate() {
        if *modifiers != Modifiers::NONE {
            let alone = KEYS
                .iter()
                .position(|(other, same, _)| same == key && *other == Modifiers::NONE);
            assert!(alone.is_none_or(|alone| alone > place), "{key:?}");
        }
    }
}
