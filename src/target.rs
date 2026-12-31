//! The input field where the dictation started, and typing into it.

use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_TIMEOUT, GetLastError, HWND, SetLastError};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Controls::EM_REPLACESEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, IsWindowEnabled, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, ES_READONLY, FindWindowExW, GUI_INMENUMODE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowLongW, GetWindowThreadProcessId, IsWindowUnicode, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SendMessageTimeoutW,
};
use windows_sys::core::w;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Still the same field, as far as Windows can tell, but typing now would go wrong.
    Busy(Obstacle),
    /// The user is in another window or control.
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// These keys are down. Typing with one of them held would run shortcuts instead.
    Shift,
    Alt,
    Ctrl,
    Win,
    Menu,
    /// There is no active window or focus for a moment while they change.
    Focus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inserted {
    Yes,
    No,
    /// The program did not answer in time. It may still insert the text later.
    Unknown,
}

/// Browsers and many other programs draw all their fields in one control, so a move between those is not noticed.
/// For browsers see also [`crate::site`].
pub struct Target {
    window: HWND,
    process: u32,
    /// The control inside the window; null in some programs.
    focus: HWND,
    app: String,
}

impl Target {
    /// `None` if no window is active.
    pub fn current() -> Option<Self> {
        // SAFETY: a plain call.
        let window = unsafe { GetForegroundWindow() };
        (!window.is_null()).then(|| {
            let focus = input_state().map_or(ptr::null_mut(), |info| info.hwndFocus);
            Self { window, process: process_id(window), focus, app: app_name(window) }
        })
    }

    /// Name of the program file without the extension. Empty if Windows does not tell.
    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn process(&self) -> u32 {
        self.process
    }

    pub fn state(&self) -> State {
        // SAFETY: a plain call.
        let window = unsafe { GetForegroundWindow() };
        if window.is_null() {
            return State::Busy(Obstacle::Focus);
        }
        if window != self.window {
            return State::Left;
        }
        let Some(info) = input_state() else { return State::Busy(Obstacle::Focus) };
        if info.hwndFocus != self.focus {
            return if info.hwndFocus.is_null() { State::Busy(Obstacle::Focus) } else { State::Left };
        }
        let in_menu = info.flags & (GUI_INMENUMODE | GUI_SYSTEMMENUMODE | GUI_POPUPMENUMODE) != 0;
        let obstacle = held_modifier().or(in_menu.then_some(Obstacle::Menu));
        obstacle.map_or(State::Ready, State::Busy)
    }

    /// Types the text and then presses Enter, if asked to. Call only when the [`state`](Self::state) is `Ready`.
    pub fn insert(&self, text: &str, enter: bool) -> Inserted {
        // The window handle may already belong to another program.
        if process_id(self.window) != self.process {
            return Inserted::No;
        }
        // Notepad gets the whole text as one edit, which the user can undo in one step.
        if self.app.eq_ignore_ascii_case("notepad") && is_edit(self.focus) {
            let inserted = replace_selection(self.focus, text);
            // The user may have left while Notepad was busy. Enter must not go to another window.
            if enter && inserted == Inserted::Yes && self.state() == State::Ready {
                send(&enter_keys());
            }
            return inserted;
        }
        let mut keys = text_keys(text, new_line_keys(&self.app, &class_name(self.window)));
        if enter {
            keys.extend(enter_keys());
        }
        // All at once, so that nothing gets between the text and Enter.
        if send(&keys) { Inserted::Yes } else { Inserted::No }
    }
}

fn held_modifier() -> Option<Obstacle> {
    // Alt is before Ctrl because AltGr looks like both.
    let keys = [
        (VK_SHIFT, Obstacle::Shift),
        (VK_MENU, Obstacle::Alt),
        (VK_CONTROL, Obstacle::Ctrl),
        (VK_LWIN, Obstacle::Win),
        (VK_RWIN, Obstacle::Win),
    ];
    // SAFETY: plain calls.
    keys.into_iter().find(|&(key, _)| unsafe { GetAsyncKeyState(i32::from(key)) } < 0).map(|(_, obstacle)| obstacle)
}

fn input_state() -> Option<GUITHREADINFO> {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: the pointer is valid for the call. Zero means the active window's thread.
    (unsafe { GetGUIThreadInfo(0, &mut info) } != 0).then_some(info)
}

fn app_name(window: HWND) -> String {
    let name = process_name(window);
    // The frame around the programs from the Microsoft Store is common to all of them.
    if name.eq_ignore_ascii_case("ApplicationFrameHost") {
        // SAFETY: a plain call.
        let content = unsafe { FindWindowExW(window, ptr::null_mut(), w!("Windows.UI.Core.CoreWindow"), ptr::null()) };
        // The program has not drawn its window yet, so nobody knows whose frame it is.
        return if content.is_null() { String::new() } else { process_name(content) };
    }
    name
}

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: the pointer is valid for the call; for a wrong handle the number stays zero.
    unsafe { GetWindowThreadProcessId(window, &mut id) };
    id
}

fn process_name(window: HWND) -> String {
    let mut path = [0; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the buffer comes with its size, the process handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id(window));
        if process.is_null() {
            return String::new();
        }
        if QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len) == 0 {
            len = 0;
        }
        CloseHandle(process);
    }
    file_stem(&String::from_utf16_lossy(&path[..len as usize]))
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('\\').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => name,
    }
    .to_owned()
}

fn key(code: u16, scan: u16, flags: u32) -> INPUT {
    let ki = KEYBDINPUT { wVk: code, wScan: scan, dwFlags: flags, ..Default::default() };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

/// Simulated keys that carry the text itself. This works in nearly all programs.
fn text_keys(text: &str, new_line: NewLine) -> Vec<INPUT> {
    let mut keys = Vec::new();
    for unit in text.encode_utf16() {
        if unit == u16::from(b'\n') {
            match new_line {
                NewLine::With(modifier) => {
                    let [down, up] = enter_keys();
                    let scan = if modifier == VK_MENU { SCAN_ALT } else { SCAN_SHIFT };
                    keys.extend([key(modifier, scan, 0), down, up, key(modifier, scan, KEYEVENTF_KEYUP)]);
                }
                NewLine::Space => keys.extend(sign_keys(u16::from(b' '))),
            }
        } else {
            keys.extend(sign_keys(unit));
        }
    }
    keys
}

/// Some programs and web pages look at the position of the key on the keyboard, not only at its code.
/// Remote Desktop passes only the position on.
const SCAN_ENTER: u16 = 0x1C;
const SCAN_SHIFT: u16 = 0x2A;
const SCAN_ALT: u16 = 0x38;

fn enter_keys() -> [INPUT; 2] {
    [key(VK_RETURN, SCAN_ENTER, 0), key(VK_RETURN, SCAN_ENTER, KEYEVENTF_KEYUP)]
}

fn sign_keys(unit: u16) -> [INPUT; 2] {
    [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| key(0, unit, flags))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum NewLine {
    /// Enter together with Shift or Alt. Enter alone would send an unfinished message.
    With(u16),
    Space,
}

/// By the class of the window, where it says enough.
fn new_line_keys(app: &str, class: &str) -> NewLine {
    match class {
        // Terminals, where any Enter would run the command, even if the user has forbidden it.
        "ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty" | "PuTTY" => NewLine::Space,
        // ConEmu and WezTerm.
        "VirtualConsoleClass" | "org.wezfurlong.wezterm" => NewLine::Space,
        // The file may also be called "Alacritty-v0.15.0-portable".
        _ if app.to_lowercase().starts_with("alacritty") => NewLine::Space,
        // Excel, where Shift+Enter leaves the cell.
        "XLMAIN" => NewLine::With(VK_MENU),
        _ => NewLine::With(VK_SHIFT),
    }
}

fn send(keys: &[INPUT]) -> bool {
    // SAFETY: the pointer comes with its length.
    unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) == keys.len() as u32 }
}

fn class_name(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: the buffer comes with its size; a wrong handle fails harmlessly.
    let len = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..len as usize])
}

/// Whether it is a standard text field of Windows.
fn is_edit(control: HWND) -> bool {
    // SAFETY: a plain call.
    if unsafe { IsWindowUnicode(control) } == 0 {
        return false;
    }
    let name = class_name(control);
    ["Edit", "RichEditD2DPT", "RichEdit20W", "RICHEDIT50W"].iter().any(|known| known.eq_ignore_ascii_case(&name))
}

/// Inserts the whole text at once; the user can undo it in one step.
fn replace_selection(edit: HWND, text: &str) -> Inserted {
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    let flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
    // SAFETY: the text is null-terminated, and Windows copies it to the other process.
    unsafe {
        if IsWindowEnabled(edit) == 0 || GetWindowLongW(edit, GWL_STYLE) & (ES_PASSWORD | ES_READONLY) != 0 {
            return Inserted::No;
        }
        let can_undo = 1;
        SetLastError(0);
        if SendMessageTimeoutW(edit, EM_REPLACESEL, can_undo, wide.as_ptr() as isize, flags, 750, ptr::null_mut()) != 0
        {
            return Inserted::Yes;
        }
        // Windows does not always set the error for a timeout.
        if matches!(GetLastError(), 0 | ERROR_TIMEOUT) { Inserted::Unknown } else { Inserted::No }
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    use windows_sys::Win32::UI::Controls::{EM_SETREADONLY, EM_SETSEL};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ES_MULTILINE, GetWindowTextW, SendMessageW, WS_POPUP,
    };
    use windows_sys::core::PCWSTR;

    use super::*;

    const EM_UNDO: u32 = 0xC7;
    const PHRASE: &str = "Длинная фраза вставляется целиком, со всеми словами и пробелами 🙂.";

    fn text_of(window: HWND) -> String {
        let mut text = [0; 512];
        // SAFETY: the buffer comes with its size.
        let len = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
        String::from_utf16_lossy(&text[..len as usize])
    }

    fn check_field(class: PCWSTR) {
        let none = ptr::null_mut();
        let style = WS_POPUP | ES_MULTILINE as u32;
        // SAFETY: the window belongs to this thread and is destroyed below.
        unsafe {
            let edit =
                CreateWindowExW(0, class, w!("До / после"), style, 0, 0, 400, 200, none, none, none, ptr::null());
            assert!(is_edit(edit));
            SendMessageW(edit, EM_SETSEL, 3, 3);
            assert_eq!(replace_selection(edit, PHRASE), Inserted::Yes);
            assert_eq!(text_of(edit), format!("До {PHRASE}/ после"));
            SendMessageW(edit, EM_UNDO, 0, 0);
            assert_eq!(text_of(edit), "До / после");
            SendMessageW(edit, EM_SETSEL, 3, 4);
            assert_eq!(replace_selection(edit, PHRASE), Inserted::Yes);
            assert_eq!(text_of(edit), format!("До {PHRASE} после"));
            SendMessageW(edit, EM_SETREADONLY, 1, 0);
            assert_eq!(replace_selection(edit, PHRASE), Inserted::No);
            assert_eq!(text_of(edit), format!("До {PHRASE} после"));
            DestroyWindow(edit);
            assert_eq!(replace_selection(edit, PHRASE), Inserted::No);
        }
    }

    #[test]
    fn a_program_that_does_not_answer_may_still_insert_the_text() {
        let (sender, window) = std::sync::mpsc::channel();
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let owner = std::thread::spawn(move || {
            let none = ptr::null_mut();
            // SAFETY: the window belongs to this thread, which does not handle its messages for now.
            unsafe {
                let edit = CreateWindowExW(0, w!("Edit"), w!(""), WS_POPUP, 0, 0, 9, 9, none, none, none, ptr::null());
                sender.send(edit as usize).unwrap();
                let _ = wait.recv();
                DestroyWindow(edit);
            }
        });
        assert_eq!(replace_selection(window.recv().unwrap() as HWND, PHRASE), Inserted::Unknown);
        drop(done);
        owner.join().unwrap();
    }

    #[test]
    fn inserts_into_the_field_of_the_old_notepad() {
        check_field(w!("Edit"));
    }

    #[test]
    fn inserts_into_a_rich_field() {
        // SAFETY: a system library.
        unsafe { LoadLibraryW(w!("msftedit.dll")) };
        check_field(w!("RICHEDIT50W"));
    }

    #[test]
    fn names_the_program() {
        assert_eq!(file_stem(r"C:\Windows\System32\Notepad.exe"), "Notepad");
        assert_eq!(file_stem(r"D:\Мои программы\Чат 2.0.EXE"), "Чат 2.0");
        assert_eq!(file_stem(r"C:\tools\run.com"), "run.com");
        assert_eq!(file_stem(""), "");
    }

    #[test]
    fn a_new_line_never_runs_a_command() {
        assert_eq!(new_line_keys("cmd", "ConsoleWindowClass"), NewLine::Space);
        assert_eq!(new_line_keys("alacritty", "Window Class"), NewLine::Space);
        assert_eq!(new_line_keys("Alacritty-v0.15.0-portable", "Window Class"), NewLine::Space);
        assert_eq!(new_line_keys("chat", "Window Class"), NewLine::With(VK_SHIFT));
        let enter = |new_line| {
            // SAFETY: all of them are keys.
            text_keys("a\nb", new_line).iter().any(|input| unsafe { input.Anonymous.ki.wVk } == VK_RETURN)
        };
        assert!(enter(NewLine::With(VK_SHIFT)) && !enter(NewLine::Space));
    }
}
