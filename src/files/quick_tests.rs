use std::fs;
use std::time::{Duration, Instant};

use super::*;
use crate::files::model::{Event, Request};

#[test]
fn keys_and_steps_stop_at_the_ends() {
    assert_eq!(step(3, 0, -1), 0);
    assert_eq!(step(3, 0, 1), 1);
    assert_eq!(step(3, 2, 1), 2);
    assert_eq!(step(0, 0, 1), 0);
    let of = |key| {
        KEYS.iter()
            .find(|entry| entry.0 == key)
            .map(|entry| entry.1)
    };
    assert_eq!(of(Key::Space), Some(Command::Close));
    assert_eq!(of(Key::Escape), Some(Command::Close));
    assert_eq!(of(Key::ArrowRight), Some(Command::Step(1)));
    assert_eq!(of(Key::Delete), None);
}

/// A window on a folder with three files, without a screen.
fn browser(name: &str) -> (Browser, Context, PathBuf) {
    let base = std::env::temp_dir().join(format!("filewiz-look-{name}-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();
    for file in ["a.png", "b.txt", "c.png"] {
        fs::write(base.join(file), "x").unwrap();
    }
    let ctx = Context::default();
    let mut browser = Browser::new(base.clone(), 0, &ctx, true).unwrap();
    let (requests, jobs) = std::sync::mpsc::channel();
    let (updates, events) = std::sync::mpsc::channel();
    let real = std::mem::replace(&mut browser.requests, requests);
    let listed = std::mem::replace(&mut browser.events, events);
    browser.dispatch();
    let Ok(Request::List {
        tab,
        revision,
        path,
        ..
    }) = jobs.try_recv()
    else {
        panic!("the folder was not asked for");
    };
    real.send(Request::List {
        tab,
        revision,
        path,
        show_hidden: false,
    })
    .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let event = listed.recv_timeout(until - Instant::now()).unwrap();
        let done = matches!(event, Event::Listed { .. });
        updates.send(event).unwrap();
        if done {
            break;
        }
    }
    browser.poll();
    (browser, ctx, base)
}

#[test]
fn the_selection_goes_along_and_only_pictures_are_read_ahead() {
    let (mut browser, ctx, base) = browser("one");
    browser.quick_open(&ctx);
    assert!(!browser.quick_is_open(), "nothing is selected");
    browser.select_path(base.join("a.png"), false, false);
    browser.quick_open(&ctx);
    assert!(browser.quick_is_open());

    let (current, beside) = browser.quick_wishes().unwrap();
    assert_eq!(current.path, base.join("a.png"));
    assert!(beside.is_empty(), "text is not read ahead");
    browser.quick_command(Command::Step(1));
    assert_eq!(browser.tab().cursor, Some(base.join("b.txt")));
    assert!(browser.tab().selection.contains(&base.join("b.txt")));
    assert_eq!(browser.quick_wishes().unwrap().1.len(), 2);
    browser.quick_command(Command::Close);
    assert!(!browser.quick_is_open());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn several_selected_items_stay_selected() {
    let (mut browser, ctx, base) = browser("set");
    browser.select_path(base.join("a.png"), false, false);
    browser.select_path(base.join("c.png"), true, false);
    browser.quick_open(&ctx);
    assert_eq!(browser.quick_row().unwrap().1, Some((2, 2)));
    browser.quick_command(Command::Step(-1));
    assert_eq!(
        browser.quick_row().unwrap().0.entry.path,
        base.join("a.png")
    );
    assert_eq!(browser.tab().selection.len(), 2);
    // Another folder ends it.
    browser.tab_mut().navigate(base.join("elsewhere"));
    assert!(browser.quick_wishes().is_none());
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn pages_stay_between_the_first_and_the_last() {
    let (mut browser, ctx, base) = browser("pages");
    browser.select_path(base.join("a.png"), false, false);
    browser.quick_open(&ctx);
    let quick = browser.quick.as_mut().unwrap();
    quick.turn(-1);
    assert_eq!(quick.page, 1);
    quick.turn(1);
    quick.turn(1);
    assert_eq!(quick.page, 3);
    quick.last_page = Some(3);
    quick.turn(1);
    assert_eq!(quick.page, 3);
    fs::remove_dir_all(base).unwrap();
}
