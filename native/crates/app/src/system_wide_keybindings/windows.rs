//! Electron's globalShortcut on Windows: Chromium's GlobalAcceleratorListenerWin registers each accelerator with
//! RegisterHotKey on a hidden window of the main thread, which GPUI's message loop serves WM_HOTKEY to.

use std::collections::HashMap;
use std::sync::OnceLock;

use futures::channel::mpsc::UnboundedSender;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, HWND_MESSAGE, RegisterClassW, WM_HOTKEY, WNDCLASSW};
use windows_sys::w;

use super::{Candidate, ShortcutRegistry};
use crate::keybindings;

static PRESSES: OnceLock<UnboundedSender<u32>> = OnceLock::new();

/// The hot keys registered on a message-only window; a press sends its id to the receiver `HotKeys::new` was given.
pub struct HotKeys {
    window: HWND,
    hot_keys: HashMap<String, u32>,
    next_id: u32,
}

impl HotKeys {
    /// Makes the window on this thread, GPUI's main one; call it once, the window lives as long as the process.
    pub fn new(presses: UnboundedSender<u32>) -> HotKeys {
        PRESSES.set(presses).expect("HotKeys::new runs once");
        let class = w!("RSCodeGlobalShortcuts");
        // SAFETY: the class is registered once with a static window procedure; the window has no other state.
        let window = unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class, ..std::mem::zeroed() });
            CreateWindowExW(0, class, std::ptr::null(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), instance, std::ptr::null())
        };
        HotKeys { window, hot_keys: HashMap::new(), next_id: 1 }
    }

    pub fn accelerator(&self, id: u32) -> Option<&str> {
        self.hot_keys.iter().find(|(_, hot_key_id)| **hot_key_id == id).map(|(accelerator, _)| accelerator.as_str())
    }
}

impl ShortcutRegistry for HotKeys {
    fn register(&mut self, binding: &Candidate) -> bool {
        let chord = &binding.chord;
        let Some(virtual_key) = keybindings::windows_virtual_key(chord.key) else { return false };
        let modifiers = [(chord.ctrl, MOD_CONTROL), (chord.shift, MOD_SHIFT), (chord.alt, MOD_ALT), (chord.meta, MOD_WIN)];
        let modifiers = modifiers.iter().filter(|(pressed, _)| *pressed).fold(0, |all, (_, modifier)| all | modifier);
        let id = self.next_id;
        self.next_id += 1;
        // SAFETY: `window` is this thread's window made in `new`; the other arguments are values.
        if self.window.is_null() || unsafe { RegisterHotKey(self.window, id as i32, modifiers, u32::from(virtual_key)) } == 0 {
            return false;
        }
        self.hot_keys.insert(binding.accelerator.clone(), id);
        true
    }

    fn unregister(&mut self, accelerator: &str) {
        if let Some(id) = self.hot_keys.remove(accelerator) {
            // SAFETY: the id was registered on `window` and leaves the map here, so it is unregistered once.
            unsafe { UnregisterHotKey(self.window, id as i32) };
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_HOTKEY
        && let Some(presses) = PRESSES.get()
    {
        let _ = presses.unbounded_send(wparam as u32);
        return 0;
    }
    // SAFETY: the arguments Windows passed this window procedure.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
