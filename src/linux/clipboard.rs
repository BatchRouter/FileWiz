//! The file clipboard Nemo, Nautilus, Thunar and Dolphin use, as an X11
//! selection. A native Wayland window keeps a clipboard of its own.
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt, CreateWindowAux, EventMask, PropMode, Property,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const REPLY_WAIT: Duration = Duration::from_secs(3);
/// For everything together, however often the other app answers.
const READ_WAIT: Duration = Duration::from_secs(15);
const MAX_BYTES: usize = 32 * 1024 * 1024;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
        UTF8_STRING,
        FILEWIZ_CLIPBOARD,
        TEXT_PLAIN: b"text/plain",
        TEXT_UTF8: b"text/plain;charset=utf-8",
        URI_LIST: b"text/uri-list",
        GNOME_FILES: b"x-special/gnome-copied-files",
        KDE_CUT: b"application/x-kde-cutselection",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Files {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// Used on native Wayland, where only FileWiz itself sees it.
static IN_APP: Mutex<Option<Files>> = Mutex::new(None);

const NO_FILES: &str = "The clipboard does not contain files or folders.";
const TOO_LARGE: &str = "The clipboard data is too large.";

/// `x11` is false for a Wayland window.
pub(super) fn write(x11: bool, files: Files) -> Result<(), String> {
    if !x11 {
        *IN_APP.lock().map_err(|_| "The clipboard is unavailable.")? = Some(files);
        return Ok(());
    }
    offer(files).map_err(|error| format!("Couldn’t use the clipboard. {error}"))
}

pub(super) fn read(x11: bool) -> Result<Files, String> {
    if !x11 {
        return IN_APP
            .lock()
            .ok()
            .and_then(|files| files.clone())
            .ok_or_else(|| NO_FILES.to_owned());
    }
    fetch()
}

/// After a cut was pasted, empty the clipboard if it still holds those files.
pub(super) fn clear(x11: bool, consumed: &Files) {
    if read(x11).ok().as_ref() != Some(consumed) {
        return;
    }
    if !x11 {
        if let Ok(mut files) = IN_APP.lock() {
            *files = None;
        }
    } else if let Ok((connection, _)) = x11rb::connect(None)
        && let Ok(atoms) = Atoms::new(&connection)
        && let Ok(atoms) = atoms.reply()
    {
        let _ = connection.set_selection_owner(x11rb::NONE, atoms.CLIPBOARD, x11rb::CURRENT_TIME);
        let _ = connection.sync();
    }
}

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn session() -> Result<(RustConnection, Window, Atoms), Failure> {
    let (connection, screen) = x11rb::connect(None)?;
    let atoms = Atoms::new(&connection)?.reply()?;
    let window = connection.generate_id()?;
    connection.create_window(
        0,
        window,
        connection.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?;
    Ok((connection, window, atoms))
}

/// Owns the selection on a thread of its own until another app takes it.
fn offer(files: Files) -> Result<(), Failure> {
    let (connection, window, atoms) = session()?;
    let largest = gnome_list(&files)
        .len()
        .max(uri_list(&files.paths).len())
        .max(text_list(&files.paths).len());
    if largest + 64 > connection.maximum_request_bytes() {
        return Err("Select fewer items.".into());
    }
    connection.set_selection_owner(window, atoms.CLIPBOARD, x11rb::CURRENT_TIME)?;
    if connection
        .get_selection_owner(atoms.CLIPBOARD)?
        .reply()?
        .owner
        != window
    {
        return Err("Another app kept the clipboard.".into());
    }
    thread::Builder::new()
        .name("filewiz-clipboard".into())
        .spawn(move || {
            while let Ok(event) = connection.wait_for_event() {
                match event {
                    Event::SelectionClear(_) => break,
                    Event::SelectionRequest(request)
                        if answer(&connection, &atoms, &files, &request).is_err() =>
                    {
                        break;
                    }
                    _ => {}
                }
            }
        })?;
    Ok(())
}

fn answer(
    connection: &RustConnection,
    atoms: &Atoms,
    files: &Files,
    request: &SelectionRequestEvent,
) -> Result<(), Failure> {
    let property = if request.property == x11rb::NONE {
        request.target
    } else {
        request.property
    };
    let target = request.target;
    let data = if target == atoms.GNOME_FILES {
        Some(gnome_list(files))
    } else if target == atoms.URI_LIST {
        Some(uri_list(&files.paths))
    } else if [atoms.UTF8_STRING, atoms.TEXT_UTF8, atoms.TEXT_PLAIN].contains(&target) {
        Some(text_list(&files.paths))
    } else if target == atoms.KDE_CUT {
        Some(vec![if files.cut { b'1' } else { b'0' }])
    } else {
        None
    };
    let accepted = if target == atoms.TARGETS {
        connection.change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            AtomEnum::ATOM,
            &[
                atoms.TARGETS,
                atoms.GNOME_FILES,
                atoms.URI_LIST,
                atoms.KDE_CUT,
                atoms.UTF8_STRING,
                atoms.TEXT_UTF8,
                atoms.TEXT_PLAIN,
            ],
        )?;
        true
    } else if let Some(data) = data {
        connection.change_property8(
            PropMode::REPLACE,
            request.requestor,
            property,
            target,
            &data,
        )?;
        true
    } else {
        false
    };
    let notify = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: request.time,
        requestor: request.requestor,
        selection: request.selection,
        target,
        property: if accepted { property } else { x11rb::NONE },
    };
    connection.send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
    connection.flush()?;
    Ok(())
}

fn fetch() -> Result<Files, String> {
    let error = |error: Failure| format!("Couldn’t read the clipboard. {error}");
    let (connection, window, atoms) = session().map_err(error)?;
    let end = Instant::now() + READ_WAIT;
    let get = |target| convert(&connection, window, &atoms, target, end).map_err(error);
    if let Some(data) = get(atoms.GNOME_FILES)? {
        return parse_gnome(&data);
    }
    let Some(data) = get(atoms.URI_LIST)? else {
        return Err(NO_FILES.into());
    };
    let cut = get(atoms.KDE_CUT)?.is_some_and(|flag| flag.first() == Some(&b'1'));
    Ok(Files {
        paths: parse_uris(&data)?,
        cut,
    })
}

fn next_event(connection: &RustConnection, deadline: Instant) -> Result<Event, Failure> {
    loop {
        if Instant::now() >= deadline {
            return Err("The app holding the clipboard did not answer.".into());
        }
        if let Some(event) = connection.poll_for_event()? {
            return Ok(event);
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn convert(
    connection: &RustConnection,
    window: Window,
    atoms: &Atoms,
    target: Atom,
    end: Instant,
) -> Result<Option<Vec<u8>>, Failure> {
    let property = atoms.FILEWIZ_CLIPBOARD;
    connection.delete_property(window, property)?;
    connection.convert_selection(
        window,
        atoms.CLIPBOARD,
        target,
        property,
        x11rb::CURRENT_TIME,
    )?;
    connection.flush()?;
    let deadline = end.min(Instant::now() + REPLY_WAIT);
    loop {
        if let Event::SelectionNotify(notify) = next_event(connection, deadline)?
            && notify.target == target
        {
            if notify.property == x11rb::NONE {
                return Ok(None);
            }
            break;
        }
    }
    let take = || -> Result<_, Failure> {
        // The length counts units of four bytes.
        let most = MAX_BYTES as u32 / 4;
        let reply = connection
            .get_property(true, window, property, AtomEnum::ANY, 0, most)?
            .reply()?;
        if reply.bytes_after > 0 {
            return Err(TOO_LARGE.into());
        }
        Ok(reply)
    };
    let first = take()?;
    if first.type_ != atoms.INCR {
        return Ok(Some(first.value));
    }
    // A large list arrives in pieces, ended by an empty one.
    let mut data = Vec::new();
    loop {
        let deadline = end.min(Instant::now() + REPLY_WAIT);
        loop {
            if let Event::PropertyNotify(notify) = next_event(connection, deadline)?
                && notify.atom == property
                && notify.state == Property::NEW_VALUE
            {
                break;
            }
        }
        let piece = take()?;
        if piece.type_ == x11rb::NONE {
            continue;
        }
        if piece.value.is_empty() {
            return Ok(Some(data));
        }
        data.extend(piece.value);
        if data.len() > MAX_BYTES {
            return Err(TOO_LARGE.into());
        }
    }
}

pub(crate) fn file_uri(path: &Path) -> String {
    format!("file://{}", encode_path(path))
}

/// Percent-encodes every byte that is not plainly safe, so any name survives.
pub(super) fn encode_path(path: &Path) -> String {
    let mut text = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

fn gnome_list(files: &Files) -> Vec<u8> {
    let mut text = String::from(if files.cut { "cut" } else { "copy" });
    for path in &files.paths {
        text.push('\n');
        text.push_str(&file_uri(path));
    }
    text.into_bytes()
}

fn uri_list(paths: &[PathBuf]) -> Vec<u8> {
    paths
        .iter()
        .flat_map(|path| format!("{}\r\n", file_uri(path)).into_bytes())
        .collect()
}

fn text_list(paths: &[PathBuf]) -> Vec<u8> {
    let names: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    names.join("\n").into_bytes()
}

fn parse_gnome(data: &[u8]) -> Result<Files, String> {
    let split = data.iter().position(|&byte| byte == b'\n');
    let (verb, uris) = data.split_at(split.unwrap_or(data.len()));
    let cut = match verb.trim_ascii() {
        b"cut" => true,
        b"copy" => false,
        _ => return Err("The file clipboard data is invalid.".into()),
    };
    Ok(Files {
        paths: parse_uris(uris)?,
        cut,
    })
}

fn parse_uris(data: &[u8]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for line in data.split(|&byte| byte == b'\n' || byte == 0) {
        let line = line.trim_ascii();
        if line.is_empty() || line.starts_with(b"#") {
            continue;
        }
        paths.push(
            parse_uri(line).ok_or("The clipboard holds something that is not a local file.")?,
        );
    }
    if paths.is_empty() {
        return Err(NO_FILES.into());
    }
    Ok(paths)
}

pub(crate) fn parse_uri(uri: &[u8]) -> Option<PathBuf> {
    let rest = uri.strip_prefix(b"file://")?;
    let start = rest.iter().position(|&byte| byte == b'/')?;
    if !matches!(&rest[..start], b"" | b"localhost") {
        return None;
    }
    let mut bytes = Vec::new();
    let mut encoded = rest[start..].iter();
    while let Some(&byte) = encoded.next() {
        if byte == b'%' {
            let digits = [*encoded.next()?, *encoded.next()?];
            if !digits.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let digits = std::str::from_utf8(&digits).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    (!bytes.contains(&0)).then(|| PathBuf::from(OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip_any_name() {
        let path = PathBuf::from(OsString::from_vec(
            b"/tmp/a b#%?\xff\n\xc3\xa9.txt".to_vec(),
        ));
        let uri = file_uri(&path);
        assert_eq!(uri, "file:///tmp/a%20b%23%25%3F%FF%0A%C3%A9.txt");
        assert_eq!(parse_uri(uri.as_bytes()), Some(path));
        for invalid in [
            "http://example.com/x",
            "file://otherhost/x",
            "file:///x%",
            "file:///x%+1",
            "file:///x%00",
            "trash:///x",
        ] {
            assert_eq!(parse_uri(invalid.as_bytes()), None, "{invalid}");
        }
    }

    #[test]
    fn copy_and_cut_lists_match_what_file_managers_write() {
        let files = Files {
            paths: vec!["/a".into(), "/b c".into()],
            cut: true,
        };
        assert_eq!(gnome_list(&files), b"cut\nfile:///a\nfile:///b%20c");
        assert_eq!(uri_list(&files.paths), b"file:///a\r\nfile:///b%20c\r\n");
        assert_eq!(parse_gnome(&gnome_list(&files)).unwrap(), files);
        assert!(!parse_gnome(b"copy\nfile:///a\n\0").unwrap().cut);
        assert!(parse_gnome(b"move\nfile:///a").is_err());
        assert!(parse_gnome(b"copy").is_err());
    }

    /// Takes the clipboard and answers one request the way `reply` does.
    fn hold(
        reply: impl FnOnce(&RustConnection, &Atoms, &SelectionRequestEvent) -> Result<(), Failure>
        + Send
        + 'static,
    ) {
        let (connection, window, atoms) = session().unwrap();
        connection
            .set_selection_owner(window, atoms.CLIPBOARD, x11rb::CURRENT_TIME)
            .unwrap();
        connection.sync().unwrap();
        thread::spawn(move || {
            loop {
                if let Event::SelectionRequest(request) = connection.wait_for_event().unwrap() {
                    // Fails once the reader has given up.
                    let _ = reply(&connection, &atoms, &request);
                    break;
                }
            }
        });
    }

    fn notify(connection: &RustConnection, request: &SelectionRequestEvent) -> Result<(), Failure> {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: request.property,
        };
        connection.send_event(false, request.requestor, EventMask::NO_EVENT, event)?;
        Ok(connection.sync()?)
    }

    #[test]
    #[ignore = "takes over the clipboard: xvfb-run cargo test -- --ignored"]
    fn an_app_cannot_fill_the_memory_or_hold_a_paste_forever() {
        hold(|connection, _, request| {
            let block = vec![b'x'; 8 << 20];
            for _ in 0..40 {
                connection.change_property8(
                    PropMode::APPEND,
                    request.requestor,
                    request.property,
                    request.target,
                    &block,
                )?;
            }
            notify(connection, request)
        });
        assert!(read(true).unwrap_err().contains(TOO_LARGE));
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let peak = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
        let peak = peak.unwrap().trim().trim_end_matches(" kB");
        assert!(peak.parse::<u64>().unwrap() < 200 << 10, "{peak} kB");

        // Announces a long list and then sends a byte every second.
        hold(|connection, atoms, request| {
            let (window, property) = (request.requestor, request.property);
            let size = &[1000];
            connection.change_property32(PropMode::REPLACE, window, property, atoms.INCR, size)?;
            notify(connection, request)?;
            loop {
                thread::sleep(Duration::from_secs(1));
                connection.change_property8(
                    PropMode::REPLACE,
                    window,
                    property,
                    request.target,
                    b"x",
                )?;
                connection.sync()?;
            }
        });
        let begun = Instant::now();
        let (sender, result) = std::sync::mpsc::channel();
        thread::spawn(move || sender.send(read(true)));
        let result = result.recv_timeout(READ_WAIT * 2).unwrap();
        assert!(result.unwrap_err().contains("did not answer"));
        assert!(begun.elapsed() >= READ_WAIT);
    }
}
