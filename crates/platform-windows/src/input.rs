//! Mouse buttons and keys assigned to actions, heard system wide.
//!
//! Nothing is hooked or injected in other programs:
//!
//! - Keys are hotkeys registered with Windows. They also work while a program
//!   run as administrator is in front (some games are), which then doesn't get them.
//! - Mouse buttons can't be hotkeys. They come from raw input with
//!   `RIDEV_INPUTSINK`, a copy Windows sends this process. It sends none while a
//!   program with more privileges is in front.
//!
//! Only assigned inputs (or the next one while learning) leave this file.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, HOT_KEY_MODIFIERS, MAPVK_VK_TO_VSC_EX, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MapVirtualKeyW, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIM_TYPEKEYBOARD,
    RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, MSG,
    PostThreadMessageW, RegisterClassW, SetWindowLongPtrW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_HOTKEY,
    WM_INPUT, WM_QUIT, WNDCLASSW,
};
use windows::core::w;

/// First button that can be assigned (the wheel). The earlier ones are the primary buttons.
pub const FIRST_EXTRA_BUTTON: i64 = 2;
/// Keys share the numbering of the buttons from here on: `KEYS | modifiers << 8 | virtual key`.
pub const KEYS: i64 = 1 << 16;

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SHIFT: u8 = 4;

const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;

const RI_KEY_BREAK: u16 = 1;

/// Tells the listening thread to register the hotkeys again.
const REGISTER: u32 = WM_APP + 1;

#[derive(Default)]
struct Shared {
    wanted: Mutex<HashSet<i64>>,
    /// Keys Windows refused: another program has them.
    taken: Mutex<HashSet<i64>>,
    learning: AtomicBool,
    thread: AtomicU32,
}

impl Shared {
    fn wanted(&self) -> MutexGuard<'_, HashSet<i64>> {
        self.wanted.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn learning(&self) -> bool {
        self.learning.load(Ordering::Relaxed)
    }

    /// Is `input`, heard through raw input, to be reported? Assigned keys
    /// already come as hotkeys.
    fn takes(&self, input: i64) -> bool {
        if self.learning() { assignable(input) } else { input < KEYS && self.wanted().contains(&input) }
    }
}

/// The extra mouse buttons and keys. It stops listening when dropped.
pub struct MouseButtonHook {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    registered: Receiver<()>,
}

struct Listener {
    shared: Arc<Shared>,
    on_press: Box<dyn Fn(i64)>,
    /// Keys held down: Windows repeats them.
    held: HashSet<u16>,
    /// Hotkeys registered now; the id of each is its position plus one.
    hotkeys: Vec<i64>,
    registered: Sender<()>,
}

impl MouseButtonHook {
    pub fn start(on_press: impl Fn(i64) + Send + 'static) -> Self {
        let shared = Arc::<Shared>::default();
        let inner = shared.clone();
        let (registered_tx, registered) = channel();
        let thread = std::thread::Builder::new()
            .name("midulive-input".into())
            .spawn(move || {
                // SAFETY: plain call.
                inner.thread.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
                let listener = Listener {
                    shared: inner,
                    on_press: Box::new(on_press),
                    held: HashSet::new(),
                    hotkeys: Vec::new(),
                    registered: registered_tx,
                };
                if let Err(e) = listen(listener) {
                    log::warn!("Assigned buttons and keys are not available: {e}");
                }
            })
            .ok();
        // Once the window exists the thread has a message queue, so `drop` can stop it.
        let _ = registered.recv();
        Self { shared, thread, registered }
    }

    pub fn set_buttons(&self, buttons: impl IntoIterator<Item = i64>) {
        *self.shared.wanted() = buttons.into_iter().filter(|b| *b >= FIRST_EXTRA_BUTTON).collect();
        self.register();
    }

    pub fn set_learning(&self, on: bool) {
        self.shared.learning.store(on, Ordering::Relaxed);
        self.register();
    }

    /// Does another program own this key? Then Windows won't share it.
    pub fn is_taken(&self, input: i64) -> bool {
        self.shared.taken.lock().unwrap_or_else(|e| e.into_inner()).contains(&input)
    }

    /// Hotkeys belong to the thread that registers them.
    fn register(&self) {
        // SAFETY: plain call; if the thread is gone, the channel is closed too.
        unsafe {
            let _ = PostThreadMessageW(self.shared.thread.load(Ordering::Acquire), REGISTER, WPARAM(0), LPARAM(0));
        }
        let _ = self.registered.recv_timeout(Duration::from_millis(500));
    }
}

impl Drop for MouseButtonHook {
    fn drop(&mut self) {
        let id = self.shared.thread.load(Ordering::Acquire);
        // SAFETY: plain call; a thread that already ended makes it fail.
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(mut listener: Listener) -> windows::core::Result<()> {
    static CLASS: OnceLock<u16> = OnceLock::new();
    let class = w!("NexaraInputSink");
    // SAFETY: the window, its class and `listener` outlive the message loop, and
    // all of them are used from this thread only.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            })
        });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0), class, w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance.into()), None,
        )?;
        let _ = listener.registered.send(());
        SetWindowLongPtrW(window, GWLP_USERDATA, (&raw mut listener) as isize);
        // Usage page 1 (generic desktop): 2 is the mouse and 6 the keyboard.
        let device = |usage| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_INPUTSINK, hwndTarget: window };
        RegisterRawInputDevices(&[device(2), device(6)], size_of::<RAWINPUTDEVICE>() as u32)?;
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            // Both are posted to the thread, not to the window.
            match message.message {
                REGISTER => listener.register(),
                WM_HOTKEY => listener.hotkey(message.wParam.0),
                _ => drop(DispatchMessageW(&message)),
            }
        }
        listener.unregister();
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(window);
    }
    Ok(())
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer is the `listener` of `listen`, alive while it dispatches.
    unsafe {
        if message == WM_INPUT
            && let Some(listener) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Listener).as_mut()
        {
            let mut input = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            let read = GetRawInputData(
                HRAWINPUT(lparam.0 as *mut c_void),
                RID_INPUT,
                Some((&raw mut input).cast()),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if read != u32::MAX && read > 0 {
                listener.input(&input);
            }
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

impl Listener {
    fn unregister(&mut self) {
        for id in 1..=self.hotkeys.len() as i32 {
            // SAFETY: plain call; the ids are this thread's.
            let _ = unsafe { UnregisterHotKey(None, id) };
        }
        self.hotkeys.clear();
    }

    /// Registers the assigned keys. None while learning: a registered key
    /// would not be heard.
    fn register(&mut self) {
        self.unregister();
        let mut taken = HashSet::new();
        if !self.shared.learning() {
            self.hotkeys = self.shared.wanted().iter().copied().filter(|i| *i >= KEYS).collect();
            for (id, input) in (1..).zip(&self.hotkeys) {
                let modifiers = hotkey_modifiers((input >> 8) as u8);
                // SAFETY: plain call; without a window, the hotkey is posted to this thread.
                if let Err(e) = unsafe { RegisterHotKey(None, id, modifiers, u32::from(*input as u8)) } {
                    log::warn!("{} is not available: {e}", key_name(*input).unwrap_or_default());
                    taken.insert(*input);
                }
            }
        }
        *self.shared.taken.lock().unwrap_or_else(|e| e.into_inner()) = taken;
        let _ = self.registered.send(());
    }

    fn hotkey(&self, id: usize) {
        if let Some(input) = id.checked_sub(1).and_then(|i| self.hotkeys.get(i)) {
            (self.on_press)(*input);
        }
    }

    fn input(&mut self, input: &RAWINPUT) {
        // SAFETY: the header says which field of the union is valid.
        let pressed = unsafe {
            if input.header.dwType == RIM_TYPEMOUSE.0 {
                mouse_button(input.data.mouse.Anonymous.Anonymous.usButtonFlags)
            } else if input.header.dwType == RIM_TYPEKEYBOARD.0 {
                let key = input.data.keyboard;
                self.key(key.VKey, key.Flags & RI_KEY_BREAK == 0, modifiers)
            } else {
                None
            }
        };
        if let Some(pressed) = pressed.filter(|p| self.shared.takes(*p)) {
            (self.on_press)(pressed);
        }
    }

    /// The input of a key that has just gone down.
    fn key(&mut self, key: u16, down: bool, modifiers: impl Fn() -> u8) -> Option<i64> {
        if !down {
            self.held.remove(&key);
            return None;
        }
        // 0xFF is a filler Windows adds to some sequences.
        if key == 0 || key >= 0xFF || !self.held.insert(key) || is_modifier(key) {
            return None;
        }
        Some(KEYS | i64::from(modifiers()) << 8 | i64::from(key))
    }
}

/// Numbered as on macOS: the wheel is 2, the side buttons 3 and 4.
fn mouse_button(flags: u16) -> Option<i64> {
    [(0x10, 2), (0x40, 3), (0x100, 4)].into_iter().find(|(flag, _)| flags & flag != 0).map(|(_, button)| button)
}

fn is_modifier(key: u16) -> bool {
    matches!(key, VK_SHIFT | VK_CONTROL | VK_MENU | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn modifiers() -> u8 {
    // SAFETY: plain calls.
    let down = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
    [(VK_CONTROL, CTRL), (VK_MENU, ALT), (VK_SHIFT, SHIFT)].into_iter().filter(|(key, _)| down(*key)).fold(0, |m, (_, bit)| m | bit)
}

fn hotkey_modifiers(modifiers: u8) -> HOT_KEY_MODIFIERS {
    [(CTRL, MOD_CONTROL), (ALT, MOD_ALT), (SHIFT, MOD_SHIFT)]
        .into_iter()
        .filter(|(bit, _)| modifiers & bit != 0)
        .fold(MOD_NOREPEAT, |all, (_, modifier)| all | modifier)
}

/// Can it be assigned? What is used to write or to move around only with Ctrl
/// or Alt: otherwise chatting would switch scenes.
fn assignable(input: i64) -> bool {
    if input < KEYS {
        return input >= FIRST_EXTRA_BUTTON;
    }
    let (key, modifiers) = (input as u8, (input >> 8) as u8);
    let free = matches!(key, 0x13 | 0x21..=0x24 | 0x2D | 0x60..=0x87 | 0x90 | 0x91 | 0xA6..=0xB7);
    key != 0x1B && (free || modifiers & (CTRL | ALT) != 0)
}

/// Name of an assigned key ("Ctrl + F8"), in the language of the keyboard.
pub fn key_name(input: i64) -> Option<String> {
    if input < KEYS {
        return None;
    }
    let (key, modifiers) = (u32::from(input as u8), (input >> 8) as u8);
    // SAFETY: plain calls; the buffer length comes from the slice.
    let name = unsafe {
        let scan = MapVirtualKeyW(key, MAPVK_VK_TO_VSC_EX);
        // Navigation keys share the scan code of the numeric keypad: the extended bit tells them apart.
        let extended = scan & 0xE000 != 0 || matches!(key, 0x21..=0x28 | 0x2D | 0x2E | 0x6F | 0x90);
        let mut buffer = [0u16; 64];
        let len = GetKeyNameTextW(((scan & 0xFF) << 16 | u32::from(extended) << 24) as i32, &mut buffer);
        String::from_utf16_lossy(&buffer[..len.max(0) as usize])
    };
    let name = if name.is_empty() { format!("0x{key:02X}") } else { name };
    let prefix: String =
        [(CTRL, "Ctrl + "), (ALT, "Alt + "), (SHIFT, "Shift + ")].iter().filter(|(bit, _)| modifiers & bit != 0).map(|(_, n)| *n).collect();
    Some(prefix + &name)
}

/// Windows needs no permission to listen to assigned inputs.
pub fn has_permission() -> bool {
    true
}

/// Settings page shown next to the permission notice. The notice never shows on
/// Windows because `has_permission` is always true.
pub const PERMISSION_SETTINGS_URL: &str = "ms-settings:mousetouchpad";

/// Nothing to request.
pub fn request_permission() {}

#[cfg(test)]
mod tests {
    use super::*;

    const F8: u16 = 0x77;

    fn listener() -> Listener {
        Listener {
            shared: Arc::default(),
            on_press: Box::new(|_| {}),
            held: HashSet::new(),
            hotkeys: Vec::new(),
            registered: channel().0,
        }
    }

    #[test]
    fn a_held_key_is_pressed_once() {
        let mut l = listener();
        let f8 = KEYS | i64::from(F8);
        assert_eq!(l.key(F8, true, || 0), Some(f8));
        assert_eq!(l.key(F8, true, || 0), None, "autorepeat");
        assert_eq!(l.key(F8, false, || 0), None);
        assert_eq!(l.key(F8, true, || CTRL), Some(f8 | 1 << 8), "another combination");
        assert_eq!(l.key(VK_CONTROL, true, || CTRL), None, "a modifier alone is nothing");
    }

    #[test]
    fn only_assigned_inputs_are_reported() {
        let shared = Shared::default();
        let f8 = KEYS | i64::from(F8);
        assert!(!shared.takes(f8) && !shared.takes(3));
        shared.wanted().extend([f8, 3]);
        assert!(shared.takes(3));
        assert!(!shared.takes(f8), "it comes as a hotkey");
        assert!(!shared.takes(KEYS | 0x41), "a letter typed elsewhere");
        shared.learning.store(true, Ordering::Relaxed);
        assert!(shared.takes(f8) && shared.takes(4) && !shared.takes(KEYS | 0x41));
    }

    #[test]
    fn writing_keys_need_ctrl_or_alt() {
        assert!(assignable(KEYS | i64::from(F8)) && assignable(KEYS | 0x60) && assignable(4));
        assert!(!assignable(KEYS | 0x41) && !assignable(KEYS | i64::from(SHIFT) << 8 | 0x41));
        assert!(assignable(KEYS | i64::from(CTRL) << 8 | 0x41));
        assert!(!assignable(KEYS | 0x1B) && !assignable(1) && !assignable(0));
    }

    #[test]
    fn names_keys_with_their_modifiers() {
        assert_eq!(key_name(KEYS | i64::from(CTRL | SHIFT) << 8 | i64::from(F8)).unwrap(), "Ctrl + Shift + F8");
        assert_eq!(key_name(4), None);
    }

    #[test]
    fn starts_and_stops() {
        let hook = MouseButtonHook::start(|_| {});
        hook.set_buttons([4, KEYS | i64::from(F8)]);
        drop(hook);
        // F24 has no other owner: registered, refused to a second listener, and free again.
        let f24 = KEYS | 0x87;
        let first = MouseButtonHook::start(|_| {});
        first.set_buttons([f24]);
        assert!(!first.is_taken(f24));
        let second = MouseButtonHook::start(|_| {});
        second.set_buttons([f24]);
        assert!(second.is_taken(f24));
        drop(first);
        second.set_buttons([f24]);
        assert!(!second.is_taken(f24));
    }

    /// What Windows posts for a hotkey, without pressing anything.
    #[test]
    fn a_hotkey_message_reports_its_key() {
        let (tx, rx) = channel();
        let hook = MouseButtonHook::start(move |b| tx.send(b).unwrap());
        let f23 = KEYS | 0x86;
        hook.set_buttons([f23]);
        let post = |id| {
            // SAFETY: plain call; the thread lives as long as `hook`.
            unsafe { PostThreadMessageW(hook.shared.thread.load(Ordering::Acquire), WM_HOTKEY, WPARAM(id), LPARAM(0)) }.unwrap();
        };
        post(7);
        post(1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(f23));
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "an unknown id is ignored");
    }

    /// Presses F24 for real (no program uses it). Windows drops the press if a
    /// program run as administrator is in front: that says nothing about hotkeys.
    #[test]
    #[ignore = "sends a key to the system"]
    fn hears_a_key_in_the_background() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
        };
        let (tx, rx) = channel();
        let hook = MouseButtonHook::start(move |b| tx.send(b).unwrap());
        let f24 = KEYS | 0x87;
        let press = || {
            let event = |flags: KEYBD_EVENT_FLAGS| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0x87), dwFlags: flags, ..Default::default() } },
            };
            // SAFETY: plain call with valid events.
            unsafe { SendInput(&[event(KEYBD_EVENT_FLAGS(0)), event(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
        };
        let wait = Duration::from_millis(500);
        press();
        assert!(rx.recv_timeout(wait).is_err(), "not assigned");
        hook.set_buttons([f24]);
        press();
        assert_eq!(rx.recv_timeout(wait), Ok(f24));
        assert!(rx.recv_timeout(wait).is_err(), "once");
        hook.set_learning(true);
        press();
        assert_eq!(rx.recv_timeout(wait), Ok(f24), "learning");
    }
}
