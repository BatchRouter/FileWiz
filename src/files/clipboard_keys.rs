use std::cell::Cell;

use eframe::egui;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_C, VK_CONTROL, VK_DELETE, VK_INSERT, VK_SHIFT, VK_V, VK_X,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_NCDESTROY};

use super::Action;

thread_local! {
    static PENDING: Cell<Option<Action>> = const { Cell::new(None) };
}

pub(super) fn attach(owner: isize) {
    if owner != 0 {
        // winit consumes the paste key even when the clipboard contains only CF_HDROP.
        // Observe the key on this window and forward messages for ordinary text editing.
        unsafe { SetWindowSubclass(owner as HWND, Some(subclass), 1, 0) };
    }
}

pub(super) fn take(ctx: &egui::Context) -> Option<Action> {
    PENDING.with(Cell::take).or_else(|| {
        ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Copy => Some(Action::Copy),
                egui::Event::Cut if input.modifiers.shift && !input.modifiers.ctrl => {
                    Some(Action::Recycle)
                }
                egui::Event::Cut => Some(Action::Cut),
                egui::Event::Paste(_) => Some(Action::Paste),
                _ => None,
            })
        })
    })
}

unsafe extern "system" fn subclass(
    window: HWND,
    message: u32,
    key: WPARAM,
    param: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_KEYDOWN && param & (1 << 30) == 0 {
        let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL)) < 0 };
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) < 0 };
        let action = match key as u16 {
            VK_C | VK_INSERT if ctrl && !shift => Some(Action::Copy),
            VK_X if ctrl && !shift => Some(Action::Cut),
            VK_V if ctrl && !shift => Some(Action::Paste),
            VK_INSERT if shift && !ctrl => Some(Action::Paste),
            VK_DELETE if shift && !ctrl => Some(Action::Recycle),
            _ => None,
        };
        if action.is_some() {
            let _ = PENDING.try_with(|pending| pending.set(action));
        }
    } else if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(window, Some(subclass), id) };
    }
    unsafe { DefSubclassProc(window, message, key, param) }
}
