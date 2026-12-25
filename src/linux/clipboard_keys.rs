//! File clipboard keys on Linux.
//!
//! egui turns Ctrl+C and Ctrl+X into events. Ctrl+V only becomes one when the
//! clipboard holds text: with only files on it the key press is swallowed and
//! just the release of V arrives. That lone release is a paste.
use std::cell::Cell;
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Key};

use super::Action;

#[derive(Clone, Copy, Default)]
struct State {
    /// The press of V was delivered, or already became a paste.
    pressed: bool,
    ctrl: Option<Instant>,
}

thread_local! {
    static STATE: Cell<State> = const { Cell::new(State { pressed: false, ctrl: None }) };
}

pub(super) fn attach(_owner: isize) {}

pub(super) fn take(ctx: &egui::Context) -> Option<Action> {
    ctx.input(|input| {
        let mut state = STATE.get();
        if input.modifiers.ctrl {
            state.ctrl = Some(Instant::now());
        }
        let action = read(&input.events, &mut state);
        STATE.set(state);
        action
    })
}

fn read(events: &[Event], state: &mut State) -> Option<Action> {
    let mut action = None;
    for event in events {
        let found = match event {
            Event::Copy => Some(Action::Copy),
            Event::Cut => Some(Action::Cut),
            Event::Paste(_) => {
                state.pressed = true;
                Some(Action::Paste)
            }
            Event::WindowFocused(false) => {
                *state = State::default();
                None
            }
            Event::Key {
                key: Key::V,
                pressed: true,
                ..
            } => {
                state.pressed = true;
                None
            }
            Event::Key {
                key: Key::V,
                pressed: false,
                modifiers,
                ..
            } => {
                let ctrl = modifiers.ctrl
                    || state
                        .ctrl
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(2));
                (!std::mem::take(&mut state.pressed) && ctrl).then_some(Action::Paste)
            }
            Event::Key {
                key: Key::Insert,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.ctrl != modifiers.shift => Some(if modifiers.ctrl {
                Action::Copy
            } else {
                Action::Paste
            }),
            _ => None,
        };
        action = action.or(found);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    fn v(pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key: Key::V,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn a_release_without_a_press_is_a_paste_and_typing_v_is_not() {
        let mut state = State::default();
        let paste = |events: &[Event], state: &mut State| {
            matches!(read(events, state), Some(Action::Paste))
        };
        assert!(paste(&[v(false, Modifiers::CTRL)], &mut state));
        assert!(!paste(&[v(true, Modifiers::NONE)], &mut state));
        assert!(!paste(&[v(false, Modifiers::CTRL)], &mut state));
        assert!(!paste(&[v(false, Modifiers::NONE)], &mut state));
        // With text on the clipboard egui reports the paste itself, once.
        assert!(paste(&[Event::Paste("x".into())], &mut state));
        assert!(!paste(&[v(false, Modifiers::CTRL)], &mut state));
    }
}
