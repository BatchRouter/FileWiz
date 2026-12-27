use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

/// A made-up home with a trash and a folder outside it that must stay as it is.
struct Fixture {
    base: PathBuf,
    cans: Vec<Can>,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!("filewiz-can-{name}-{}", std::process::id()));
        for folder in ["data/Trash/files", "data/Trash/info", "outside", "drive"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        let base = fs::canonicalize(base).unwrap();
        fs::write(base.join("outside/precious"), "keep").unwrap();
        let cans = cans_of(Some(&base.join("data")), &[], 0);
        Self { base, cans }
    }

    fn thrown(&self, name: &str, was: &str) -> PathBuf {
        let path = self.cans[0].files().join(name);
        fs::write(&path, "gone").unwrap();
        self.record(name, was);
        path
    }

    fn record(&self, name: &str, was: &str) {
        let body = format!("[Trash Info]\nPath={was}\nDeletionDate=2026-01-02T03:04:05\n");
        fs::write(self.cans[0].record(OsStr::new(name)), body).unwrap();
    }

    fn path(&self, rest: &str) -> String {
        self.base.join(rest).to_str().unwrap().to_owned()
    }

    fn kept(&self) {
        assert_eq!(
            fs::read(self.base.join("outside/precious")).unwrap(),
            b"keep"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = remove_partial(&self.base);
    }
}

#[test]
fn records_are_read_as_far_as_they_make_sense() {
    let (path, date) = parse_record(
        b"[Trash Info]\r\nPath=/home/demo/a%20b%C3%A9\r\nDeletionDate=2026-01-02T03:04:05\r\n",
    );
    assert_eq!(path, Some(PathBuf::from("/home/demo/a bé")));
    assert_eq!(date.as_deref(), Some("2026-01-02T03:04:05"));
    assert_eq!(parse_record(b"Path=/x\n"), (None, None));
    assert_eq!(
        parse_record(b"[Trash Info]\nPath=%zz\nDeletionDate=soon\n[Other]\nPath=/x"),
        (None, None)
    );
    let top = Path::new("/media/demo/stick");
    let of = |top, path: &str| original(top, PathBuf::from(path));
    assert_eq!(of(Some(top), "a/b"), Some(top.join("a/b")));
    assert_eq!(of(Some(top), "/etc/passwd"), None);
    assert_eq!(of(Some(top), "../up"), None);
    assert_eq!(of(None, "/home/demo/../other"), None);
    assert_eq!(of(None, "relative"), None);
    assert_eq!(of(None, "/"), None);
}

#[test]
fn deleting_takes_only_what_lies_directly_in_the_trash() {
    let fixture = Fixture::new("delete");
    let files = fixture.cans[0].files();
    let outside = fixture.base.join("outside");
    symlink(&outside, files.join("to-outside")).unwrap();
    symlink(outside.join("precious"), files.join("to-file")).unwrap();
    fs::create_dir_all(files.join("folder/locked")).unwrap();
    symlink(&outside, files.join("folder/locked/way-out")).unwrap();
    fs::set_permissions(
        files.join("folder/locked"),
        fs::Permissions::from_mode(0o500),
    )
    .unwrap();

    for wrong in [
        outside.join("precious"),
        files.join(".."),
        files.join("to-outside/precious"),
        files.join("../files/to-file/"),
        files.clone(),
        fixture.cans[0].info(),
        fixture.base.join("data/Trash"),
    ] {
        assert!(
            delete(&fixture.cans, std::slice::from_ref(&wrong)).is_err(),
            "{wrong:?}"
        );
    }
    let (items, all) = items_in(&fixture.cans, 10);
    assert!(all && items.len() == 3);
    let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
    assert_eq!(
        delete(&fixture.cans, &paths).unwrap(),
        "Deleted 3 items for good."
    );
    assert_eq!(fs::read_dir(&files).unwrap().count(), 0);
    fixture.kept();
}

#[test]
fn a_link_in_place_of_a_trash_folder_is_not_followed() {
    let fixture = Fixture::new("linked");
    let files = fixture.cans[0].files();
    let outside = fixture.base.join("outside");
    fs::remove_dir(&files).unwrap();
    symlink(&outside, &files).unwrap();
    // Also when the folder turns into a link after the list was made.
    assert!(delete(&fixture.cans, &[files.join("precious")]).is_err());
    assert!(cans_of(Some(&fixture.base.join("data")), &[], 0).is_empty());

    // A drive cannot bring a trash that is a link either.
    let drive = fixture.base.join("drive");
    let uid = unsafe { libc::geteuid() };
    symlink(
        fixture.base.join("data/Trash"),
        drive.join(format!(".Trash-{uid}")),
    )
    .unwrap();
    assert!(cans_of(None, std::slice::from_ref(&drive), uid).is_empty());
    fixture.kept();
}

#[test]
fn a_broken_record_leaves_the_item_in_the_list() {
    let fixture = Fixture::new("broken");
    let files = fixture.cans[0].files();
    fs::write(files.join("orphan"), "x").unwrap();
    fs::write(files.join("odd"), "x").unwrap();
    fs::write(
        fixture.cans[0].record(OsStr::new("odd")),
        b"\xff\x00nonsense",
    )
    .unwrap();
    let (items, _) = items_in(&fixture.cans, 10);
    assert!(items.len() == 2 && items.iter().all(|item| item.was.is_none()));
    assert!(
        put_back(&fixture.cans, &[files.join("orphan")])
            .unwrap_err()
            .contains("not known")
    );
    delete(&fixture.cans, &[files.join("odd"), files.join("orphan")]).unwrap();
    assert_eq!(fs::read_dir(fixture.cans[0].info()).unwrap().count(), 0);
}

#[test]
fn putting_back_makes_the_folder_again_and_replaces_nothing() {
    let fixture = Fixture::new("back");
    let lost = fixture.thrown("note.txt", &fixture.path("gone/deep/note.txt"));
    assert_eq!(
        put_back(&fixture.cans, &[lost]).unwrap(),
        "Put 1 item back."
    );
    assert_eq!(
        fs::read(fixture.base.join("gone/deep/note.txt")).unwrap(),
        b"gone"
    );

    let taken = fixture.thrown("precious.2", &fixture.path("outside/precious"));
    let status = put_back(&fixture.cans, &[taken]).unwrap();
    assert!(status.contains("new name"), "{status}");
    assert_eq!(
        fs::read(fixture.base.join("outside/precious (2)")).unwrap(),
        b"gone"
    );
    assert_eq!(fs::read_dir(fixture.cans[0].info()).unwrap().count(), 0);
    fixture.kept();
}

#[test]
fn a_drive_trash_puts_back_only_onto_its_drive() {
    let fixture = Fixture::new("drive");
    let drive = fixture.base.join("drive");
    let uid = unsafe { libc::geteuid() };
    let can = drive.join(format!(".Trash-{uid}"));
    fs::create_dir_all(can.join("files")).unwrap();
    fs::create_dir_all(can.join("info")).unwrap();
    fs::write(can.join("files/a"), "a").unwrap();
    symlink(fixture.base.join("outside"), drive.join("away")).unwrap();
    let record = |was: &str| {
        let body = format!("[Trash Info]\nPath={was}\n");
        fs::write(can.join("info/a.trashinfo"), body).unwrap();
    };
    let cans = cans_of(None, std::slice::from_ref(&drive), uid);
    let item = can.join("files/a");

    record("away/new/a");
    assert!(put_back(&cans, std::slice::from_ref(&item)).is_err());
    assert!(!fixture.base.join("outside/new").exists());
    record("kept/a");
    put_back(&cans, &[item]).unwrap();
    assert_eq!(fs::read(drive.join("kept/a")).unwrap(), b"a");
    fixture.kept();
}

#[test]
fn drives_that_are_not_drives_are_left_out() {
    let mounts = b"proc /proc proc rw 0 0\n/dev/a / ext4 rw 0 0\n/dev/b /media/demo/MY\\040STICK vfat rw 0 0\n";
    assert_eq!(
        tops(mounts),
        [PathBuf::from("/"), PathBuf::from("/media/demo/MY STICK")]
    );
}

#[test]
fn a_drive_that_hangs_holds_up_nothing() {
    static WAITING: Waiting = Mutex::new(Vec::new());
    let tops = || vec![PathBuf::from("/quick"), PathBuf::from("/hangs")];
    let ask = |top: PathBuf| {
        if top == Path::new("/hangs") {
            std::thread::sleep(Duration::from_secs(20));
        }
        top
    };
    let time = Duration::from_millis(200);
    let started = Instant::now();
    let (found, all) = ask_each(&WAITING, tops(), time, ask);
    assert_eq!((found, all), (vec![PathBuf::from("/quick")], false));
    std::thread::sleep(time);
    // The next time it is not even waited for.
    let again = Instant::now();
    let (found, all) = ask_each(&WAITING, tops(), Duration::from_millis(100), ask);
    assert_eq!((found.len(), all), (1, false));
    assert!(
        again.elapsed() < Duration::from_millis(90),
        "{:?}",
        again.elapsed()
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_record_that_was_just_written_is_kept() {
    let fixture = Fixture::new("new-record");
    let can = &fixture.cans[0];
    let record = |name: &str, age: u64| {
        fixture.record(name, "/somewhere");
        let file = fs::File::options()
            .write(true)
            .open(can.record(OsStr::new(name)))
            .unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(age);
        file.set_modified(at).unwrap();
    };
    record("old", 600);
    record("coming", 0);
    forget_records(can);
    assert!(!can.record(OsStr::new("old")).exists());
    assert!(can.record(OsStr::new("coming")).exists());
}

#[test]
fn addresses_of_other_programs_mean_a_folder() {
    use crate::files::addressed;
    assert_eq!(addressed("trash:///".into()), root().unwrap());
    assert_eq!(addressed("file:///a/b%20c".into()), Path::new("/a/b c"));
    for kept in ["/a/b%20c", "Documents", "file://other/x"] {
        assert_eq!(addressed(kept.into()), Path::new(kept));
    }
}
