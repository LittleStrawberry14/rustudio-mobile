//! Platform-neutral bridge to Android's Activity (soft keyboard IME, safe
//! area insets, Back button, clipboard, orientation lock, SAF picker, and
//! `onTrimMemory`). On desktop targets every call is a zero-cost no-op.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
pub enum ImeEvent {
    Text(String),
    Key(egui::Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HapticKind {
    /// Subtle tick for grid-snap detents, tab switches, and tap selection.
    Tick = 0,
    /// Crisp click for gizmo grabs, double-tap focus, and actions.
    Click = 1,
    /// Firm click for long-press menus, delete, and entering HUD editor.
    Heavy = 2,
    /// Double pulse for Play/Stop and successful layout import/export.
    Double = 3,
}

pub struct HostCallbacks {
    pub set_keyboard: fn(bool),
    pub set_orientation: fn(u8),
    pub clipboard_get: fn() -> Option<String>,
    pub clipboard_set: fn(&str),
    pub open_saf_picker: fn(),
    pub open_url: fn(&str),
    pub haptic: fn(u8),
    pub share_text: fn(&str, &str),
}

static CALLBACKS: OnceLock<HostCallbacks> = OnceLock::new();
static IME_QUEUE: Mutex<Vec<ImeEvent>> = Mutex::new(Vec::new());
static IME_HEIGHT_PX: AtomicI32 = AtomicI32::new(0);
static SAFE_INSETS_PX: Mutex<[i32; 4]> = Mutex::new([0, 0, 0, 0]);
static BACK_PRESSED: AtomicBool = AtomicBool::new(false);
static TRIM_MEMORY_LEVEL: AtomicI32 = AtomicI32::new(0);
static SAF_RESULT: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);
static KEYBOARD_SHOWN: AtomicBool = AtomicBool::new(false);
static HIDE_DEBOUNCE_FRAMES: AtomicU8 = AtomicU8::new(0);
static ORIENTATION_MODE: AtomicU8 = AtomicU8::new(0); // 0=Auto, 1=Landscape, 2=Portrait
static HAPTICS_ENABLED: AtomicBool = AtomicBool::new(true);
static APP_PAUSED: AtomicBool = AtomicBool::new(false);
static LAST_CLIPBOARD: Mutex<Option<String>> = Mutex::new(None);

pub fn register_host_callbacks(cb: HostCallbacks) {
    let _ = CALLBACKS.set(cb);
}

/// Applies any persisted orientation preference after `rustudio_settings::init`.
pub fn restore_saved_orientation() {
    let saved = rustudio_core::rustudio_settings::android_orientation();
    ORIENTATION_MODE.store(saved, Ordering::Relaxed);
    if saved != 0 {
        if let Some(c) = CALLBACKS.get() {
            (c.set_orientation)(saved);
        }
    }
}

pub fn push_ime_text(text: String) {
    if text.is_empty() {
        return;
    }
    let Ok(mut q) = IME_QUEUE.lock() else { return };
    // Android soft keyboards in multi-line mode commonly deliver Enter via
    // `InputConnection.commitText("\n", 1)` rather than `KEYCODE_ENTER`, while
    // egui's TextEdit (and our Luau auto-indent handler) ignore control chars
    // inside `Event::Text` and expect `Event::Key(Key::Enter)`. Split on line
    // breaks so Enter works identically across all Android IMEs.
    let mut seg = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if !seg.is_empty() {
                q.push(ImeEvent::Text(std::mem::take(&mut seg)));
            }
            q.push(ImeEvent::Key(egui::Key::Enter));
        } else if ch == '\t' {
            if !seg.is_empty() {
                q.push(ImeEvent::Text(std::mem::take(&mut seg)));
            }
            q.push(ImeEvent::Key(egui::Key::Tab));
        } else {
            seg.push(ch);
        }
    }
    if !seg.is_empty() {
        q.push(ImeEvent::Text(seg));
    }
}

pub fn push_ime_keycode(android_keycode: i32) {
    let key = match android_keycode {
        67 => egui::Key::Backspace,       // KEYCODE_DEL
        66 | 160 => egui::Key::Enter,     // KEYCODE_ENTER / NUMPAD_ENTER
        61 => egui::Key::Tab,             // KEYCODE_TAB
        111 => egui::Key::Escape,         // KEYCODE_ESCAPE
        21 => egui::Key::ArrowLeft,       // KEYCODE_DPAD_LEFT
        22 => egui::Key::ArrowRight,      // KEYCODE_DPAD_RIGHT
        19 => egui::Key::ArrowUp,         // KEYCODE_DPAD_UP
        20 => egui::Key::ArrowDown,       // KEYCODE_DPAD_DOWN
        _ => return,
    };
    if let Ok(mut q) = IME_QUEUE.lock() {
        q.push(ImeEvent::Key(key));
    }
}

/// Drains queued Android IME text/key events into egui's `RawInput`.
pub fn inject_ime_events(raw: &mut egui::RawInput) {
    // When our non-modal Android IME host Dialog is open on top of NativeActivity,
    // Android sends `LostFocus` to the underlying NativeActivity window even though
    // the user is actively typing into our app. Keep egui focused while the IME is
    // active so `TextEdit` does not blur or stop accepting injected IME events.
    if KEYBOARD_SHOWN.load(Ordering::Acquire) && !APP_PAUSED.load(Ordering::Acquire) {
        raw.focused = true;
        raw.events
            .retain(|e| !matches!(e, egui::Event::WindowFocused(false)));
    }
    let Ok(mut q) = IME_QUEUE.lock() else { return };
    if q.is_empty() {
        return;
    }
    for ev in q.drain(..) {
        match ev {
            ImeEvent::Text(t) => raw.events.push(egui::Event::Text(t)),
            ImeEvent::Key(key) => {
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                raw.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        }
    }
}

pub fn set_ime_height_px(px: i32) {
    IME_HEIGHT_PX.store(px.max(0), Ordering::Relaxed);
}

pub fn ime_height_dp(ppp: f32) -> f32 {
    (IME_HEIGHT_PX.load(Ordering::Relaxed) as f32) / ppp.max(0.5)
}

pub fn is_ime_visible() -> bool {
    IME_HEIGHT_PX.load(Ordering::Relaxed) > 40
}

pub fn set_safe_insets_px(left: i32, top: i32, right: i32, bottom: i32) {
    if let Ok(mut s) = SAFE_INSETS_PX.lock() {
        *s = [left.max(0), top.max(0), right.max(0), bottom.max(0)];
    }
}

/// Returns `[left, top, right, bottom]` safe-area insets in logical egui points.
pub fn safe_insets_dp(ppp: f32) -> [f32; 4] {
    let raw = SAFE_INSETS_PX.lock().map(|s| *s).unwrap_or([0; 4]);
    let p = ppp.max(0.5);
    [raw[0] as f32 / p, raw[1] as f32 / p, raw[2] as f32 / p, raw[3] as f32 / p]
}

pub fn notify_back_pressed() {
    BACK_PRESSED.store(true, Ordering::Release);
}

pub fn take_back_pressed() -> bool {
    BACK_PRESSED.swap(false, Ordering::AcqRel)
}

pub fn notify_trim_memory(level: i32) {
    TRIM_MEMORY_LEVEL.store(level, Ordering::Release);
}

pub fn take_trim_memory() -> Option<i32> {
    let v = TRIM_MEMORY_LEVEL.swap(0, Ordering::AcqRel);
    (v > 0).then_some(v)
}

pub fn notify_saf_result(path: Option<PathBuf>) {
    if let Ok(mut r) = SAF_RESULT.lock() {
        *r = Some(path);
    }
}

pub fn take_saf_result() -> Option<Option<PathBuf>> {
    SAF_RESULT.lock().ok()?.take()
}

pub fn open_saf_picker() -> bool {
    if let Some(cb) = CALLBACKS.get() {
        (cb.open_saf_picker)();
        true
    } else {
        false
    }
}

/// Frames of consecutive `wants_keyboard == false` required before hiding the
/// soft keyboard, so brief focus transitions (e.g. tapping a Script Editor
/// snippet or clipboard button) never dismiss Android's IME.
const KEYBOARD_HIDE_DEBOUNCE_FRAMES: u8 = 12;

/// Synchronizes the Android soft keyboard with `wants_keyboard`.
/// Returns `true` while a debounced hide is still counting down so the caller
/// can request another repaint even when the UI is otherwise idle.
pub fn sync_keyboard(wants_keyboard: bool) -> bool {
    if wants_keyboard {
        HIDE_DEBOUNCE_FRAMES.store(0, Ordering::Relaxed);
        let prev = KEYBOARD_SHOWN.swap(true, Ordering::AcqRel);
        if !prev {
            if let Some(cb) = CALLBACKS.get() {
                (cb.set_keyboard)(true);
            }
        }
        false
    } else if KEYBOARD_SHOWN.load(Ordering::Acquire) {
        let count = HIDE_DEBOUNCE_FRAMES.fetch_add(1, Ordering::AcqRel).saturating_add(1);
        if count >= KEYBOARD_HIDE_DEBOUNCE_FRAMES {
            HIDE_DEBOUNCE_FRAMES.store(0, Ordering::Relaxed);
            KEYBOARD_SHOWN.store(false, Ordering::Release);
            if let Some(cb) = CALLBACKS.get() {
                (cb.set_keyboard)(false);
            }
            false
        } else {
            true
        }
    } else {
        false
    }
}

/// Resets the keyboard-hide debounce counter so tapping a toolbar/snippet
/// button next to a text field never causes the soft keyboard to dismiss.
pub fn keep_keyboard_alive() {
    HIDE_DEBOUNCE_FRAMES.store(0, Ordering::Relaxed);
}

pub fn show_keyboard_now() {
    HIDE_DEBOUNCE_FRAMES.store(0, Ordering::Relaxed);
    KEYBOARD_SHOWN.store(true, Ordering::Release);
    if let Some(cb) = CALLBACKS.get() {
        (cb.set_keyboard)(true);
    }
}

pub fn hide_keyboard_now() {
    HIDE_DEBOUNCE_FRAMES.store(0, Ordering::Relaxed);
    KEYBOARD_SHOWN.store(false, Ordering::Release);
    if let Some(cb) = CALLBACKS.get() {
        (cb.set_keyboard)(false);
    }
}

pub fn set_orientation(mode: u8) {
    let mode = mode.min(2);
    ORIENTATION_MODE.store(mode, Ordering::Relaxed);
    rustudio_core::rustudio_settings::set_android_orientation(mode);
    if let Some(cb) = CALLBACKS.get() {
        (cb.set_orientation)(mode);
    }
}

pub fn orientation_mode() -> u8 {
    ORIENTATION_MODE.load(Ordering::Relaxed)
}

pub fn orientation_label(mode: u8) -> &'static str {
    match mode {
        1 => "Landscape",
        2 => "Portrait",
        _ => "Auto",
    }
}

/// iOS reaches the system clipboard directly (ios_clipboard.m,
/// compiled by build.rs); there is no host to register callbacks.
/// Without this, clipboard_get only ever saw what the app itself had
/// copied this session, so the editor's Paste button did nothing for
/// text copied anywhere else.
#[cfg(target_os = "ios")]
mod ios_clipboard {
    use std::ffi::{CStr, CString};

    extern "C" {
        fn rustudio_ios_clipboard_get() -> *const std::ffi::c_char;
        fn rustudio_ios_clipboard_set(text: *const std::ffi::c_char);
        fn rustudio_ios_clipboard_free(p: *const std::ffi::c_char);
    }

    pub fn get() -> Option<String> {
        unsafe {
            let p = rustudio_ios_clipboard_get();
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().into_owned();
            rustudio_ios_clipboard_free(p);
            Some(s)
        }
    }

    pub fn set(text: &str) {
        if let Ok(c) = CString::new(text) {
            unsafe { rustudio_ios_clipboard_set(c.as_ptr()) };
        }
    }
}

pub fn clipboard_get() -> Option<String> {
    let sys = CALLBACKS
        .get()
        .and_then(|cb| (cb.clipboard_get)())
        .filter(|s| !s.is_empty());
    if sys.is_some() {
        return sys;
    }
    #[cfg(target_os = "ios")]
    if let Some(s) = ios_clipboard::get().filter(|s| !s.is_empty()) {
        return Some(s);
    }
    LAST_CLIPBOARD.lock().ok().and_then(|g| g.clone())
}

pub fn clipboard_set(text: &str) {
    if !text.is_empty() {
        if let Ok(mut g) = LAST_CLIPBOARD.lock() {
            *g = Some(text.to_string());
        }
    }
    if let Some(cb) = CALLBACKS.get() {
        (cb.clipboard_set)(text);
    }
    #[cfg(target_os = "ios")]
    ios_clipboard::set(text);
}

pub fn open_url(url: &str) {
    if let Some(cb) = CALLBACKS.get() {
        (cb.open_url)(url);
    }
}

pub fn set_haptics_enabled(enabled: bool) {
    HAPTICS_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn haptics_enabled() -> bool {
    HAPTICS_ENABLED.load(Ordering::Relaxed)
}

pub fn haptic(kind: HapticKind) {
    if !HAPTICS_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    if let Some(cb) = CALLBACKS.get() {
        (cb.haptic)(kind as u8);
    }
}

pub fn share_text(title: &str, text: &str) -> bool {
    if let Some(cb) = CALLBACKS.get() {
        (cb.share_text)(title, text);
        true
    } else {
        false
    }
}

pub fn set_app_paused(paused: bool) {
    APP_PAUSED.store(paused, Ordering::Release);
}

pub fn is_app_paused() -> bool {
    APP_PAUSED.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_text_newlines_become_enter_key_events() {
        let mut drain = egui::RawInput::default();
        inject_ime_events(&mut drain);

        push_ime_text("\n".to_string());
        push_ime_text("if x then\r\nprint(1)".to_string());

        let mut raw = egui::RawInput::default();
        inject_ime_events(&mut raw);

        let pressed_keys: Vec<egui::Key> = raw
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key { key, pressed: true, .. } => Some(*key),
                _ => None,
            })
            .collect();
        let texts: Vec<&str> = raw
            .events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(pressed_keys, vec![egui::Key::Enter, egui::Key::Enter]);
        assert_eq!(texts, vec!["if x then", "print(1)"]);
    }

    #[test]
    fn keyboard_hide_is_debounced_across_brief_focus_drops() {
        hide_keyboard_now();
        sync_keyboard(true);
        assert!(KEYBOARD_SHOWN.load(Ordering::Acquire));

        // Brief focus drops (e.g. tapping a Script Editor snippet button) keep keyboard alive.
        for _ in 0..(KEYBOARD_HIDE_DEBOUNCE_FRAMES - 1) {
            sync_keyboard(false);
            assert!(KEYBOARD_SHOWN.load(Ordering::Acquire));
        }

        // Calling keep_keyboard_alive resets the debounce window.
        keep_keyboard_alive();
        sync_keyboard(false);
        assert!(KEYBOARD_SHOWN.load(Ordering::Acquire));

        // Sustained focus loss eventually hides.
        for _ in 0..KEYBOARD_HIDE_DEBOUNCE_FRAMES {
            sync_keyboard(false);
        }
        assert!(!KEYBOARD_SHOWN.load(Ordering::Acquire));
    }
}
