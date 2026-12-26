//! The open and save window of other apps: what is asked, what is answered and
//! the rules in between. The window itself is in `files::choose`.
mod filter;
mod folder;
mod names;
mod request;

pub use filter::Kinds;
pub use folder::{Folder, look, remember, start};
pub use names::check_name;
pub use request::{Answer, Choice, Filter, Mode, Request, clean, label};
