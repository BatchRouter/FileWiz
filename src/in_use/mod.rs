//! Which programs have a file or a folder open, and asking one of them to close.
#[cfg_attr(target_os = "linux", path = "../linux/in_use.rs")]
#[cfg_attr(windows, path = "../windows/in_use.rs")]
mod os;

pub(crate) use os::{ask_to_close, find};

/// One program, however many processes of it have the item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Holder {
    pub name: String,
    /// Each process with the moment it started, so that a number that has been
    /// given to another one since is not mistaken for it.
    pub processes: Vec<(u32, u64)>,
    /// Parts of the system and FileWiz itself are never asked to close.
    pub closable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Users {
    pub holders: Vec<Holder>,
    /// Some programs could not be looked at.
    pub more: bool,
}

impl Users {
    /// Adds a process under the name of its program.
    pub fn add(&mut self, name: String, process: (u32, u64), closable: bool) {
        match self.holders.iter_mut().find(|holder| holder.name == name) {
            Some(holder) => {
                holder.processes.push(process);
                holder.closable &= closable;
            }
            None => self.holders.push(Holder {
                name,
                processes: vec![process],
                closable,
            }),
        }
    }

    /// What is said above the list.
    pub fn summary(&self, item: &str) -> String {
        match (self.holders.len(), self.more) {
            (0, false) => format!("No program has “{item}” open."),
            (0, true) => {
                format!("No program of yours has “{item}” open. Other programs may use it.")
            }
            (_, false) => format!("These programs have “{item}” open."),
            (_, true) => {
                format!("These programs have “{item}” open. Other programs may use it too.")
            }
        }
    }
}

/// Whether the system refused because something has the item open.
pub(crate) fn is_busy(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "os error 16)",
        "os error 26)",
        "device or resource busy",
        "text file busy",
        "used by another process",
        "being used",
        "is in use",
        "os error 32)",
        "0x80070020",
        "0x80070021",
        "0x80270024",
    ]
    .iter()
    // 32 means a broken pipe on Linux.
    .filter(|&&sign| cfg!(windows) || sign != "os error 32)")
    .any(|sign| message.contains(sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_program_is_listed_once() {
        let mut users = Users::default();
        users.add("Editor".into(), (5, 1), true);
        users.add("Editor".into(), (6, 2), true);
        users.add("Panel".into(), (7, 3), false);
        assert_eq!(users.holders.len(), 2);
        assert_eq!(users.holders[0].processes, [(5, 1), (6, 2)]);
        assert!(!users.holders[1].closable);
        assert_eq!(users.summary("a"), "These programs have “a” open.");
        users.more = true;
        assert!(users.summary("a").ends_with("may use it too."));
    }

    #[test]
    fn only_a_refusal_for_use_asks_who_has_it() {
        assert!(is_busy(
            "Couldn’t rename the item. Device or resource busy."
        ));
        assert!(is_busy("failed (os error 16)"));
        assert!(!is_busy("Permission denied (os error 13)"));
        assert_eq!(is_busy("x (os error 32)"), cfg!(windows));
    }
}
