//! Which names a file can be saved under.

/// `most` is how many bytes a name can have in the folder.
pub fn check_name(name: &[u8], most: usize) -> Result<(), &'static str> {
    match name {
        b"" => Err("Type a name."),
        b"." | b".." => Err("A file cannot be named like that."),
        _ if name.contains(&b'/') => Err("A name cannot contain a slash."),
        _ if name.contains(&0) => Err("A file cannot be named like that."),
        _ if name.len() > most => Err("This name is too long."),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_cannot_be_saved_are_refused() {
        for name in [&b""[..], b".", b"..", b"a/b", b"a\0", b"abcdef"] {
            assert!(check_name(name, 5).is_err(), "{name:?}");
        }
        assert!(check_name(b"a..b", 5).is_ok());
        assert!(check_name(b"\xff.txt", 5).is_ok());
    }
}
