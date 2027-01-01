//! Small Windows touches: one window at a time, and a title bar in the app's own colour.
use std::{hash::{DefaultHasher, Hash, Hasher}, ptr::null};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
    Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute},
    System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
};

/// Signalled when the app is opened again.
pub struct Single(HANDLE);

// SAFETY: a Windows event may be used from any thread.
unsafe impl Send for Single {}

/// None if the app is already open. That window is then asked to come forward.
pub fn claim() -> Option<Single> {
    // One window per data folder, so tests don't get in the way of the real app.
    let mut hash = DefaultHasher::new();
    cs2_accounts::store::path().unwrap_or_default().hash(&mut hash);
    let name: Vec<u16> = format!("cs2-accounts-{:x}\0", hash.finish()).encode_utf16().collect();
    // SAFETY: the name is null-terminated and outlives the call; the handle is closed or kept for good.
    unsafe {
        let event = CreateEventW(null(), 0, 0, name.as_ptr());
        if event.is_null() || GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(Single(event));
        }
        AllowSetForegroundWindow(ASFW_ANY);
        SetEvent(event);
        CloseHandle(event);
        None
    }
}

impl Single {
    /// Runs this each time someone opens the app again.
    pub fn on_reopen(self, show: impl Fn() + Send + 'static) {
        if self.0.is_null() {
            return;
        }
        std::thread::spawn(move || {
            let single = self;
            // SAFETY: the handle stays open as long as the app runs.
            while unsafe { WaitForSingleObject(single.0, INFINITE) } == WAIT_OBJECT_0 {
                show();
            }
        });
    }
}

/// Makes the title bar the same colour as the page (--bg and --dim in style.css). Windows 10 ignores this.
pub fn color_title_bar(window: &tauri::WebviewWindow) {
    let Ok(hwnd) = window.hwnd() else { return };
    // Colours are written as blue, green, red.
    for (what, color) in [(DWMWA_CAPTION_COLOR, 0x001c_1815u32), (DWMWA_TEXT_COLOR, 0x00ae_a59b)] {
        // SAFETY: the window exists and the value is a u32, as both attributes expect.
        unsafe { DwmSetWindowAttribute(hwnd.0 as _, what as u32, (&raw const color).cast(), 4) };
    }
}
