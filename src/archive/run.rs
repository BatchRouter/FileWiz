//! Finds `zwz` and runs it, never through a shell. A password goes to its
//! standard input, where other programs cannot read it.
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const MAX_SAID: u64 = 8 * 1024;
/// How long it gets to remove what it left half done.
const PATIENCE: Duration = Duration::from_secs(3);

fn program() -> Option<&'static PathBuf> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let name = if cfg!(windows) { "zwz.exe" } else { "zwz" };
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path)
                .chain(native::own_folders())
                .filter(|folder| folder.is_absolute())
                .map(|folder| folder.join(name))
                .find(|program| program.is_file())
        })
        .as_ref()
}

pub(crate) fn installed() -> bool {
    program().is_some()
}

#[derive(Debug)]
pub(super) enum Stop {
    Cancelled,
    TooSlow,
    TooMuch,
    /// What it wrote about why.
    Failed(String),
}

pub(super) struct Call<'a> {
    pub command: Command,
    pub password: Option<&'a str>,
    /// The most it may write.
    pub most: u64,
    pub time: Option<Duration>,
}

/// A command for `zwz`, ready for its arguments.
pub(super) fn command() -> Result<Command, Stop> {
    program()
        .map(Command::new)
        .ok_or_else(|| Stop::Failed(String::new()))
}

/// Runs it to its end. `tick` is asked now and then whether to go on.
pub(super) fn run(call: Call<'_>, tick: &mut dyn FnMut() -> bool) -> Result<Vec<u8>, Stop> {
    let Call {
        mut command,
        password,
        most,
        time,
    } = call;
    let input = if password.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    native::prepare(&mut command);
    let mut child = command.spawn().map_err(|_| Stop::Failed(String::new()))?;
    if let (Some(mut input), Some(password)) = (child.stdin.take(), password) {
        // Closing it afterwards ends the line that is read.
        let _ = writeln!(input, "{password}");
    }
    let output = collect(child.stdout.take(), most);
    let said = collect(child.stderr.take(), MAX_SAID);
    let deadline = time.map(|time| Instant::now() + time);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                end(&mut child);
                return Err(Stop::Failed(String::new()));
            }
        }
        let why = if output.full.load(Ordering::Acquire) {
            Some(Stop::TooMuch)
        } else if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            Some(Stop::TooSlow)
        } else {
            (!tick()).then_some(Stop::Cancelled)
        };
        if let Some(why) = why {
            end(&mut child);
            return Err(why);
        }
        thread::sleep(Duration::from_millis(20));
    };
    let bytes = output.reader.join().unwrap_or_default();
    let said = said.reader.join().unwrap_or_default();
    if output.full.load(Ordering::Acquire) {
        Err(Stop::TooMuch)
    } else if status.success() {
        Ok(bytes)
    } else {
        Err(Stop::Failed(String::from_utf8_lossy(&said).into_owned()))
    }
}

struct Collected {
    reader: thread::JoinHandle<Vec<u8>>,
    full: std::sync::Arc<AtomicBool>,
}

fn collect(from: Option<impl Read + Send + 'static>, most: u64) -> Collected {
    let full = std::sync::Arc::new(AtomicBool::new(false));
    let seen = full.clone();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut from) = from {
            let _ = (&mut from).take(most + 1).read_to_end(&mut bytes);
            if bytes.len() as u64 > most {
                seen.store(true, Ordering::Release);
                let _ = std::io::copy(&mut from, &mut std::io::sink());
            }
        }
        bytes
    });
    Collected { reader, full }
}

/// Asks it to stop, so that it removes what it left, and then makes it.
fn end(child: &mut Child) {
    if native::interrupt(child) {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(target_os = "linux")]
mod native {
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command};

    pub(super) fn own_folders() -> Vec<PathBuf> {
        Vec::new()
    }

    pub(super) fn prepare(command: &mut Command) {
        command.process_group(0);
    }

    pub(super) fn interrupt(child: &Child) -> bool {
        // Not yet waited for, so the number still belongs to this child.
        libc::pid_t::try_from(child.id())
            .is_ok_and(|group| unsafe { libc::kill(-group, libc::SIGINT) == 0 })
    }
}

#[cfg(windows)]
mod native {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Where its setup puts it for one account.
    pub(super) fn own_folders() -> Vec<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .map(|local| PathBuf::from(local).join("Programs").join("ZipWiz"))
            .into_iter()
            .collect()
    }

    pub(super) fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// A program without a window cannot be asked, only ended.
    pub(super) fn interrupt(_child: &Child) -> bool {
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn sh(
        script: &str,
        password: Option<&str>,
        tick: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<u8>, Stop> {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        let time = Some(Duration::from_secs(5));
        let call = Call {
            command,
            password,
            most: 64,
            time,
        };
        run(call, tick)
    }

    #[test]
    fn the_password_goes_in_and_every_limit_holds() {
        let go = &mut || true;
        assert_eq!(sh("cat", Some("se cret"), go).unwrap(), b"se cret\n");
        assert_eq!(sh("cat", None, go).unwrap(), b"");
        assert!(
            matches!(sh("echo why >&2; exit 1", None, go), Err(Stop::Failed(said)) if said == "why\n")
        );
        assert!(matches!(sh("yes", None, go), Err(Stop::TooMuch)));
        let started = Instant::now();
        assert!(matches!(
            sh("sleep 30", None, &mut || false),
            Err(Stop::Cancelled)
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
