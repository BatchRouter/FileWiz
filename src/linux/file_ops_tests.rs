use super::*;
use std::os::unix::net::UnixListener;
use std::time::SystemTime;

/// A private folder, removed afterwards even when it holds read-only folders.
struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        Self::in_folder(&std::env::temp_dir())
    }

    fn in_folder(base: &Path) -> Self {
        let root = base.join(format!(
            "filewiz-test-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn file(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// A second file system, when this machine has one at /dev/shm.
    fn other_device(&self) -> Option<Fixture> {
        let shm = Path::new("/dev/shm");
        let other = fs::metadata(shm).ok()?.dev();
        if other == fs::metadata(&self.0).unwrap().dev() {
            eprintln!("skipped: /dev/shm is on the same file system");
            return None;
        }
        Some(Fixture::in_folder(shm))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = remove_partial(&self.0);
    }
}

fn transfer(destination: &Path, paths: Vec<PathBuf>, cut: bool) -> Result<String, String> {
    super::transfer(destination, paths, cut, &Progress::default())
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn names(folder: &Path) -> Vec<OsString> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn old_time() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

fn set_time(path: &Path) {
    File::open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old_time()))
        .unwrap();
}

/// A folder with a nested file, a read-only folder, links and old times.
fn tree(fixture: &Fixture) -> PathBuf {
    let root = fixture.dir("tree");
    let file = fixture.file("tree/deep/run.sh", "script");
    set_mode(&file, 0o751);
    set_time(&file);
    fixture.file("tree/locked/kept.txt", "kept");
    fixture.file("outside.txt", "outside");
    fixture.dir("outside-folder");
    fixture.file("outside-folder/safe.txt", "safe");
    symlink(fixture.0.join("outside.txt"), root.join("file-link")).unwrap();
    symlink(fixture.0.join("outside-folder"), root.join("folder-link")).unwrap();
    symlink("nowhere", root.join("broken-link")).unwrap();
    set_time(&root.join("locked"));
    set_mode(&root.join("locked"), 0o555);
    set_time(&root);
    root
}

fn check_tree(copy: &Path, fixture: &Fixture) {
    let file = copy.join("deep/run.sh");
    assert_eq!(read(&file), "script");
    assert_eq!(mode(&file), 0o751);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), old_time());
    assert_eq!(mode(&copy.join("locked")), 0o555);
    assert_eq!(read(&copy.join("locked/kept.txt")), "kept");
    for folder in [copy.to_path_buf(), copy.join("locked")] {
        assert_eq!(
            fs::metadata(folder).unwrap().modified().unwrap(),
            old_time()
        );
    }
    assert_eq!(
        fs::read_link(copy.join("file-link")).unwrap(),
        fixture.0.join("outside.txt")
    );
    assert_eq!(
        fs::read_link(copy.join("folder-link")).unwrap(),
        fixture.0.join("outside-folder")
    );
    assert_eq!(
        fs::read_link(copy.join("broken-link")).unwrap(),
        Path::new("nowhere")
    );
}

#[test]
fn names_allow_everything_but_slash_and_nul() {
    for invalid in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256)] {
        assert!(validate_name(invalid).is_err(), "{invalid:?}");
    }
    for valid in ["a:b*?<>|\"\\", "NUL", "trailing ", "trailing.", ".hidden"] {
        assert!(validate_name(valid).is_ok(), "{valid:?}");
    }
}

#[test]
fn free_names_follow_windows_and_stay_within_the_limit() {
    let name = |name: &str, number, same, dir| {
        numbered(OsStr::new(name), number, same, dir, MAX_NAME_BYTES)
            .into_string()
            .unwrap()
    };
    assert_eq!(name("a.txt", 1, true, false), "a - Copy.txt");
    assert_eq!(name("a.txt", 2, true, false), "a - Copy (2).txt");
    assert_eq!(name("a.txt", 1, false, false), "a (2).txt");
    assert_eq!(name(".bashrc", 1, false, false), ".bashrc (2)");
    assert_eq!(name("v1.0", 1, true, true), "v1.0 - Copy");
    let long = name(&format!("{}.txt", "é".repeat(125)), 1, true, false);
    assert!(long.len() <= 255 && long.ends_with("é - Copy.txt"));
    let odd = numbered(OsStr::from_bytes(b"\xff.txt"), 1, false, false, 255);
    assert_eq!(odd.as_bytes(), b"\xff (2).txt");
}

#[test]
fn new_folder_and_rename_never_replace_anything() {
    let fixture = Fixture::new();
    let first = fixture.file("first.txt", "first");
    let second = fixture.file("second.txt", "second");
    fixture.dir("taken");
    assert!(
        new_folder(&fixture.0, "taken")
            .unwrap_err()
            .contains("already exists")
    );
    assert!(new_folder(&fixture.0, "first.txt").is_err());
    assert!(
        rename(&first, "second.txt")
            .unwrap_err()
            .contains("already exists")
    );
    assert!(rename(&fixture.0.join("taken"), "first.txt").is_err());
    // An empty folder is what a plain rename would silently replace.
    fixture.dir("empty");
    assert!(rename(&fixture.0.join("taken"), "empty").is_err());
    symlink("nowhere", fixture.0.join("dangling")).unwrap();
    assert!(rename(&first, "dangling").is_err());
    assert_eq!(
        (read(&first), read(&second)),
        ("first".into(), "second".into())
    );
    rename(&first, "third.txt").unwrap();
    assert_eq!(read(&fixture.0.join("third.txt")), "first");
    assert!(rename_checked(&second, &fixture.0.join("third.txt")).is_err());
    rename_checked(&second, &fixture.0.join("fourth.txt")).unwrap();
    assert_eq!(read(&fixture.0.join("fourth.txt")), "second");
}

#[test]
fn names_that_are_not_utf8_survive_every_operation() {
    let fixture = Fixture::new();
    let name = OsStr::from_bytes(b"odd-\xff\xfe.txt");
    let file = fixture.0.join(name);
    fs::write(&file, "odd").unwrap();
    let destination = fixture.dir("to");
    // Accepting the shown text in the rename prompt changes nothing.
    assert_eq!(
        rename(&file, &crate::native::shown(name)).unwrap(),
        "Name unchanged."
    );
    transfer(&destination, vec![file.clone()], false).unwrap();
    assert_eq!(read(&destination.join(name)), "odd");
    transfer(&fixture.dir("moved"), vec![file.clone()], true).unwrap();
    assert_eq!(read(&fixture.0.join("moved").join(name)), "odd");
}

#[test]
fn a_copy_keeps_links_modes_and_times_and_gets_a_new_name() {
    let fixture = Fixture::new();
    let root = tree(&fixture);
    let destination = fixture.dir("to");
    transfer(&destination, vec![root.clone()], false).unwrap();
    check_tree(&destination.join("tree"), &fixture);
    check_tree(&root, &fixture);
    let status = transfer(&destination, vec![root.clone()], false).unwrap();
    assert!(status.contains("new name"), "{status}");
    check_tree(&destination.join("tree (2)"), &fixture);
    // Beside the original the new name says it is a copy.
    let file = fixture.file("same.txt", "same");
    transfer(&fixture.0, vec![file.clone()], false).unwrap();
    transfer(&fixture.0, vec![file.clone()], false).unwrap();
    assert_eq!(read(&fixture.0.join("same - Copy.txt")), "same");
    assert_eq!(read(&fixture.0.join("same - Copy (2).txt")), "same");
    // Moving onto a taken name keeps both.
    let other = fixture.file("from/same.txt", "other");
    transfer(&fixture.0, vec![other.clone()], true).unwrap();
    assert_eq!(read(&file), "same");
    assert_eq!(read(&fixture.0.join("same (2).txt")), "other");
    assert!(!other.exists());
    assert!(
        names(&destination)
            .iter()
            .all(|n| !n.to_string_lossy().contains(PARTIAL))
    );
}

#[test]
fn a_private_folder_is_private_before_it_gets_its_name() {
    let fixture = Fixture::new();
    fixture.file("private/secret.txt", "secret");
    let folder = fixture.0.join("private");
    for (original, staged) in [(0o700, 0o700), (0o550, 0o750)] {
        set_mode(&folder, original);
        let mut found = Vec::new();
        scan(&folder, &mut found, &Progress::default()).unwrap();
        let copy = fixture.0.join(format!("copy-{original:o}"));
        copy_tree(&folder, &copy, &found, false, &Progress::default()).unwrap();
        assert_eq!(mode(&copy), staged);
    }
}

#[test]
fn a_drive_may_refuse_permissions_and_times() {
    let result = |code| if_supported(Err(io::Error::from_raw_os_error(code)));
    for refused in [libc::EPERM, libc::EOPNOTSUPP, libc::ENOSYS] {
        assert!(result(refused).is_ok());
    }
    assert!(result(libc::EIO).is_err());
}

#[test]
fn a_folder_cannot_go_into_itself() {
    let fixture = Fixture::new();
    let folder = fixture.dir("folder");
    let inner = fixture.dir("folder/inner");
    symlink(&inner, fixture.0.join("alias")).unwrap();
    for destination in [folder.clone(), inner.clone(), fixture.0.join("alias")] {
        for cut in [false, true] {
            let error = transfer(&destination, vec![folder.clone()], cut).unwrap_err();
            assert!(error.contains("into itself"), "{error}");
        }
    }
    assert_eq!(names(&folder), ["inner"]);
    assert!(names(&inner).is_empty());
}

#[test]
fn a_slash_after_a_link_does_not_mean_the_folder_behind_it() {
    let fixture = Fixture::new();
    let kept = fixture.file("real/kept.txt", "kept");
    let to = fixture.dir("to");
    let other = fixture.other_device();
    for destination in [Some(&to), other.as_ref().map(|other| &other.0)] {
        let Some(destination) = destination else {
            continue;
        };
        let link = fixture.0.join("link");
        symlink("real", &link).unwrap();
        let mut slash = link.clone().into_os_string();
        slash.push("/");
        transfer(destination, vec![slash.into()], true).unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(
            fs::read_link(destination.join("link")).unwrap(),
            Path::new("real")
        );
        assert_eq!(read(&kept), "kept");
    }
}

#[test]
fn a_stop_ends_the_look_ahead_and_every_move() {
    let fixture = Fixture::new();
    let root = tree(&fixture);
    let link = root.join("file-link");
    let to = fixture.dir("to");
    let stopped = Progress::default();
    stopped.stop();
    let mut found = Vec::new();
    assert_eq!(scan(&root, &mut found, &stopped), Err(STOPPED.to_owned()));
    assert!(found.is_empty());
    for (path, cut) in [(&root, true), (&link, true), (&link, false)] {
        let result = super::transfer(&to, vec![path.clone()], cut, &stopped);
        assert_eq!(result, Err(STOPPED.to_owned()));
    }
    assert!(names(&to).is_empty());
    check_tree(&root, &fixture);
}

#[test]
fn special_files_are_refused_before_anything_changes() {
    let fixture = Fixture::new();
    let good = fixture.file("good.txt", "good");
    let folder = fixture.dir("folder");
    let _socket = UnixListener::bind(folder.join("socket")).unwrap();
    let pipe = fixture.0.join("pipe");
    let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let destination = fixture.dir("to");
    for special in [folder.clone(), pipe.clone()] {
        let error = transfer(&destination, vec![good.clone(), special], false).unwrap_err();
        assert!(error.contains("pipe or socket"), "{error}");
        assert!(names(&destination).is_empty());
    }
}

#[test]
fn a_failed_copy_leaves_no_partial_item() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new();
    fixture.file("folder/a.txt", "a");
    let secret = fixture.file("folder/sub/secret.txt", "secret");
    set_mode(&secret, 0o000);
    let destination = fixture.dir("to");
    let error = transfer(&destination, vec![fixture.0.join("folder")], false).unwrap_err();
    assert!(error.contains("secret.txt"), "{error}");
    assert!(names(&destination).is_empty());
    assert_eq!(read(&fixture.0.join("folder/a.txt")), "a");
}

#[test]
fn a_move_to_another_file_system_copies_everything_then_removes() {
    let fixture = Fixture::new();
    let Some(other) = fixture.other_device() else {
        return;
    };
    let root = tree(&fixture);
    let status = transfer(&other.0, vec![root.clone()], true).unwrap();
    assert_eq!(status, "Moved 1 item here.");
    check_tree(&other.0.join("tree"), &fixture);
    assert!(!root.exists());
    // Links were moved as links; what they point to is untouched.
    assert_eq!(read(&fixture.0.join("outside.txt")), "outside");
    assert_eq!(read(&fixture.0.join("outside-folder/safe.txt")), "safe");
    assert_eq!(names(&other.0), ["tree"]);
}

#[test]
fn a_failed_move_to_another_file_system_keeps_the_original() {
    let fixture = Fixture::new();
    let Some(other) = fixture.other_device() else {
        return;
    };
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    fixture.file("folder/a.txt", "a");
    set_mode(&fixture.file("folder/secret.txt", "secret"), 0o000);
    assert!(transfer(&other.0, vec![fixture.0.join("folder")], true).is_err());
    assert_eq!(read(&fixture.0.join("folder/a.txt")), "a");
    assert!(fixture.0.join("folder/secret.txt").exists());
    assert!(names(&other.0).is_empty());

    let file = fixture.file("locked/file.txt", "locked");
    set_mode(&fixture.0.join("locked"), 0o555);
    let error = transfer(&other.0, vec![file.clone()], true).unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    assert!(file.exists() && names(&other.0).is_empty());
}

#[test]
fn originals_that_changed_after_copying_are_kept() {
    let fixture = Fixture::new();
    let folder = fixture.dir("folder");
    let changed = fixture.file("folder/changed.txt", "before");
    fixture.file("folder/same.txt", "same");
    let mut originals = Vec::new();
    scan(&folder, &mut originals, &Progress::default()).unwrap();
    let copy = fixture.0.join("copy");
    copy_tree(&folder, &copy, &originals, false, &Progress::default()).unwrap();
    fs::write(&changed, "written while moving").unwrap();
    fixture.file("folder/new.txt", "new");
    assert_eq!(remove_originals(&originals), 2);
    assert_eq!(names(&folder), ["changed.txt", "new.txt"]);
}

#[test]
fn a_copy_that_lost_a_name_is_refused() {
    let fixture = Fixture::new();
    let folder = fixture.dir("folder");
    fixture.file("folder/a.txt", "one");
    fixture.file("folder/A.txt", "two");
    let mut originals = Vec::new();
    scan(&folder, &mut originals, &Progress::default()).unwrap();
    // What a drive that ignores letter case leaves behind.
    let copy = fixture.dir("copy");
    fixture.file("copy/a.txt", "two");
    let error = every_name_kept(&folder, &copy, &originals).unwrap_err();
    assert!(error.contains("letter case"), "{error}");
    fixture.file("copy/A.txt", "one");
    every_name_kept(&folder, &copy, &originals).unwrap();
}

#[test]
fn mount_points_are_noticed() {
    assert!(holds_mount(Path::new("/proc")));
    assert!(holds_mount(Path::new("/dev")));
    assert!(!holds_mount(&Fixture::new().0));
}

/// `gio` with its own home, so nothing can reach the real Trash.
fn private_gio(home: &Path) -> Command {
    let mut gio = Command::new("gio");
    gio.env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("GIO_USE_VFS", "local");
    gio
}

fn check_trashed(fixture: &Fixture, gio: impl Fn() -> Command) {
    let data = fixture.dir("data");
    let file = fixture.file("work/note #1.txt", "note");
    let folder = fixture.dir("work/folder");
    fixture.file("work/folder/inner.txt", "inner");
    let target = fixture.file("work/target.txt", "target");
    let link = fixture.0.join("work/link");
    symlink(&target, &link).unwrap();
    let items = [file.clone(), folder.clone(), link.clone()];
    let status = recycle_into(&items, &data, gio()).unwrap();
    assert_eq!(status, "Moved 3 items to the Trash.");
    assert!(!file.exists() && !folder.exists() && fs::symlink_metadata(&link).is_err());
    assert_eq!(read(&target), "target");
    let trashed = data.join("Trash/files");
    assert_eq!(read(&trashed.join("note #1.txt")), "note");
    assert_eq!(read(&trashed.join("folder/inner.txt")), "inner");
    assert_eq!(fs::read_link(trashed.join("link")).unwrap(), target);
    let info = read(&data.join("Trash/info/note #1.txt.trashinfo"));
    assert!(info.contains("note%20%231.txt") && info.contains("DeletionDate="));
    // A second item of the same name does not replace the first.
    let again = fixture.file("work/note #1.txt", "again");
    recycle_into(std::slice::from_ref(&again), &data, gio()).unwrap();
    assert_eq!(read(&trashed.join("note #1.txt")), "note");
    assert_eq!(names(&trashed).len(), 4);
    // What is in the Trash, or holds it, stays where it is.
    let inside = trashed.join("note #1.txt");
    assert!(recycle_into(std::slice::from_ref(&inside), &data, gio()).is_err());
    assert!(recycle_into(std::slice::from_ref(&data), &data, gio()).is_err());
    assert!(inside.exists() && data.exists());
}

#[test]
fn trashing_with_gio_lands_in_the_private_trash() {
    if Command::new("gio").arg("version").output().is_err() {
        return;
    }
    let fixture = Fixture::new();
    check_trashed(&fixture, || private_gio(&fixture.0));
}

#[test]
fn trashing_without_gio_follows_the_spec() {
    let fixture = Fixture::new();
    check_trashed(&fixture, || Command::new("filewiz-no-such-program"));
    // What a closed folder in PATH makes of a missing program.
    let closed = Fixture::new();
    let file = closed.file("gio", "");
    check_trashed(&closed, || Command::new(&file));
}

#[test]
fn the_longest_names_fit_in_the_trash() {
    let fixture = Fixture::new();
    let data = fixture.dir("data");
    let name = format!("{}.txt", "n".repeat(251));
    for text in ["one", "two"] {
        let file = fixture.file(&name, text);
        let gio = Command::new("filewiz-no-such-program");
        recycle_into(std::slice::from_ref(&file), &data, gio).unwrap();
        assert!(!file.exists());
    }
    let trash = data.join("Trash");
    let (first, second) = ("n".repeat(241), "n".repeat(237) + " (2)");
    assert_eq!(read(&trash.join(format!("files/{first}.txt"))), "one");
    assert_eq!(read(&trash.join(format!("files/{second}.txt"))), "two");
    let info = read(&trash.join(format!("info/{second}.txt.trashinfo")));
    assert!(info.contains(&name));
}

#[test]
fn a_refused_trash_never_deletes() {
    let fixture = Fixture::new();
    let data = fixture.dir("data");
    let file = fixture.file("file.txt", "keep");
    let error =
        recycle_into(std::slice::from_ref(&file), &data, Command::new("false")).unwrap_err();
    assert!(error.contains("left in place"), "{error}");
    assert_eq!(read(&file), "keep");
    if let Some(other) = fixture.other_device() {
        let file = other.file("far.txt", "far");
        let gio = Command::new("filewiz-no-such-program");
        assert!(recycle_into(std::slice::from_ref(&file), &data, gio).is_err());
        assert_eq!(read(&file), "far");
    }
}

#[test]
fn an_in_app_paste_of_a_cut_moves_once() {
    let fixture = Fixture::new();
    let file = fixture.file("file.txt", "cut");
    let destination = fixture.dir("to");
    perform(
        0,
        Operation::Clipboard {
            paths: vec![file.clone()],
            cut: true,
        },
    )
    .unwrap();
    let paste = || {
        perform(
            0,
            Operation::Paste {
                destination: destination.clone(),
            },
        )
    };
    paste().unwrap();
    assert_eq!(read(&destination.join("file.txt")), "cut");
    assert!(!file.exists());
    assert!(paste().unwrap_err().contains("clipboard"));
}
