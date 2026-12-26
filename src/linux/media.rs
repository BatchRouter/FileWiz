//! What other programs can show of a file: a page of a PDF and a picture of a
//! video. Each one gets the file as a full path, never through a shell, has a
//! limit for time and for output, and is stopped when nobody waits for it.
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_OUTPUT: u64 = 24 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(10);
const SIDE: &str = "1600";
/// What a program may say about a file.
const MAX_FACTS: u64 = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// The program is not installed.
    Missing,
    /// It could not do it, or gave too much.
    Failed,
    TooSlow,
    Cancelled,
}

/// One page as a PNG. Fails for a page past the last one.
pub(super) fn pdf_page(
    path: &Path,
    page: u32,
    side: u32,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>, Stop> {
    let mut command = Command::new("pdftoppm");
    let page = page.to_string();
    command
        .args(["-png", "-singlefile", "-scale-to", &side.to_string()])
        .args(["-f", &page, "-l", &page, "--"])
        .arg(path);
    run(command, MAX_OUTPUT, TIME, cancelled)
}

/// How many pages there are, when the program that says it is there.
pub(super) fn pdf_pages(path: &Path, cancelled: &impl Fn() -> bool) -> Option<u32> {
    let mut command = Command::new("pdfinfo");
    command.arg("--").arg(path);
    pages(&run(command, MAX_FACTS, TIME, cancelled).ok()?)
}

fn pages(facts: &[u8]) -> Option<u32> {
    String::from_utf8_lossy(facts)
        .lines()
        .find_map(|line| line.strip_prefix("Pages:")?.trim().parse().ok())
        .filter(|&pages| pages > 0)
}

/// One picture of a video as a PNG, from the first of two programs that is there.
pub(super) fn video_picture(path: &Path, cancelled: &impl Fn() -> bool) -> Result<Vec<u8>, Stop> {
    let mut command = Command::new("ffmpegthumbnailer");
    command
        .arg("-i")
        .arg(path)
        .args(["-o", "-", "-c", "png", "-s", SIDE]);
    match run(command, MAX_OUTPUT, TIME, cancelled) {
        Err(Stop::Missing) => totem(path, cancelled),
        result => result,
    }
}

/// totem only writes to a file, so it gets a private folder of its own.
fn totem(path: &Path, cancelled: &impl Fn() -> bool) -> Result<Vec<u8>, Stop> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let base = crate::native::absolute("XDG_RUNTIME_DIR").unwrap_or_else(std::env::temp_dir);
    let folder = base.join(format!(
        "filewiz-look-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .map_err(|_| Stop::Failed)?;
    let picture: PathBuf = folder.join("frame.png");
    let mut command = Command::new("totem-video-thumbnailer");
    command.args(["-s", SIDE, "--"]).arg(path).arg(&picture);
    let result = run(command, MAX_OUTPUT, TIME, cancelled).and_then(|_| {
        let mut bytes = Vec::new();
        fs::File::open(&picture)
            .and_then(|file| file.take(MAX_OUTPUT + 1).read_to_end(&mut bytes))
            .map_err(|_| Stop::Failed)?;
        (bytes.len() as u64 <= MAX_OUTPUT)
            .then_some(bytes)
            .ok_or(Stop::Failed)
    });
    let _ = fs::remove_dir_all(&folder);
    result
}

/// Runs a program and takes what it writes, within the limits.
fn run(
    mut command: Command,
    most: u64,
    time: Duration,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>, Stop> {
    if cancelled() {
        return Err(Stop::Cancelled);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // A group of its own, so that what it starts is stopped with it.
        .process_group(0)
        .spawn()
        .map_err(|error| start_failure(&error))?;
    let Some(output) = child.stdout.take() else {
        stop(&mut child);
        return Err(Stop::Failed);
    };
    let (send, received) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = output.take(most + 1).read_to_end(&mut bytes);
        let _ = send.send(read.map(|_| bytes));
    });
    let deadline = Instant::now() + time;
    let mut bytes = None;
    loop {
        if bytes.is_none() {
            bytes = received.try_recv().ok();
        }
        if bytes
            .as_ref()
            .is_some_and(|read| read.as_ref().map_or(true, |read| read.len() as u64 > most))
        {
            stop(&mut child);
            return Err(Stop::Failed);
        }
        if let (Some(_), Ok(Some(status))) = (&bytes, child.try_wait()) {
            return match bytes {
                Some(Ok(bytes)) if status.success() => Ok(bytes),
                _ => Err(Stop::Failed),
            };
        }
        let why = if cancelled() {
            Some(Stop::Cancelled)
        } else {
            (Instant::now() >= deadline).then_some(Stop::TooSlow)
        };
        if let Some(why) = why {
            stop(&mut child);
            return Err(why);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn start_failure(error: &io::Error) -> Stop {
    if crate::native::not_installed(error) {
        Stop::Missing
    } else {
        Stop::Failed
    }
}

fn stop(child: &mut Child) {
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // Not yet waited for, so the number still belongs to this child.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn the_number_of_pages_is_read_from_the_facts() {
        assert_eq!(pages(b"Title: Pages: 9\nPages:          12\n"), Some(12));
        assert_eq!(pages(b"Pages: none\n"), None);
        assert_eq!(pages(b"Pages: 0\n"), None);
    }

    #[test]
    fn output_time_and_cancelling_all_have_a_limit() {
        let going = || false;
        let time = Duration::from_secs(5);
        assert_eq!(run(sh("printf ab"), 8, time, &going), Ok(b"ab".to_vec()));
        assert_eq!(run(sh("exit 1"), 8, time, &going), Err(Stop::Failed));
        assert_eq!(run(sh("yes"), 1024, time, &going), Err(Stop::Failed));
        let started = Instant::now();
        let short = Duration::from_millis(100);
        assert_eq!(run(sh("sleep 30"), 8, short, &going), Err(Stop::TooSlow));
        let seen = std::cell::Cell::new(0);
        let later = || {
            seen.set(seen.get() + 1);
            seen.get() > 3
        };
        assert_eq!(run(sh("sleep 30"), 8, time, &later), Err(Stop::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));
        let missing = Command::new("filewiz-no-such-program");
        assert_eq!(run(missing, 8, time, &going), Err(Stop::Missing));
    }
}
