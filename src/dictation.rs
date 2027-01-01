//! Hold Caps Lock, speak, release: the text appears where the cursor is.
//!
//! One thread has the keyboard hook and the overlay. Windows delays every key press in the system until the hook
//! returns, so the hook only updates [`Keys`] and posts messages; the microphone and the model are on the worker thread.

use std::cell::{Cell, RefCell};
use std::io;
use std::ptr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CAPITAL, VK_CONTROL,
    VK_ESCAPE, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
    VK_SHIFT, VK_XBUTTON1, VK_XBUTTON2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_DESKTOPSWITCH, GetMessageW,
    GetWindowThreadProcessId, HC_ACTION,
    KBDLLHOOKSTRUCT, KillTimer, LLKHF_INJECTED, LLKHF_UP, MSG, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassW,
    RegisterWindowMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_DESTROY, WM_QUIT, WM_TIMER, WINEVENT_OUTOFCONTEXT, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_sys::core::w;

use crate::asr::LoadError;
use crate::caps::Caps;
use crate::clipboard;
use crate::microphone::MicError;
use crate::models::{self, Speech};
use crate::overlay::{BARS, Outcome, Overlay, Source, Tone, View};
use crate::priority::Raised;
use crate::replacements;
use crate::settings::{Settings, site_profile};
use crate::site::{self, Finder, Place};
use crate::target::{Inserted, Obstacle, State, Target};
use crate::texts;
use crate::worker::{self, Command, Event};

/// The microphone starts before the press counts as a hold, to lose less of the first word.
/// Ordinary taps are shorter, so they do not touch it.
const MIC_AFTER: Duration = Duration::from_millis(100);
pub const MAX_RECORDING: Duration = Duration::from_secs(60);
/// How long to wait for the user to release Shift, Ctrl, Alt and Win or to close a menu before typing.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// How long to wait for the browser. Longer than it may search for, in case it hangs.
const PLACE_WAIT: Duration = site::TIME_LIMIT.saturating_add(Duration::from_millis(200));
/// The focus comes back at once or not at all.
const FOCUS_WAIT: Duration = Duration::from_secs(1);
/// How long something may be in the way before the overlay asks the user to remove it. Usually the keys are released
/// together with Caps Lock.
const ASK_AFTER: Duration = Duration::from_millis(300);
/// A released Alt opens the menu bar of many programs, but not at once.
const SETTLE: Duration = Duration::from_millis(60);
const TICK_MS: u32 = 15;
/// How often the overlay moves during the recognition. During the recording it moves with the bars.
const FRAME: Duration = Duration::from_millis(30);
/// How long the program may take to quit when another one has asked it to.
const QUIT_WAIT: Duration = Duration::from_secs(3);
/// A code that no key has. Windows hides Caps Lock from programs here, so releasing Alt or Win would look like a press
/// of that key alone and open a menu or Start. Any other key in between prevents that.
const NO_KEY: u16 = 0xE8;
/// A held key repeats sooner than this. A key-down after a longer pause is a new press, and the release was missed:
/// Windows hides the keyboard from the hook while a window of a program run as administrator is active.
const RELEASE_MISSED: Duration = Duration::from_millis(2500);

const WM_KEY: u32 = WM_APP;
const WM_WORKER: u32 = WM_APP + 1;
const WM_COPY_LAST: u32 = WM_APP + 2;
const WM_PLACE: u32 = WM_APP + 3;
const WM_TASKBAR: u32 = WM_APP + 4;
const WM_SETTINGS: u32 = WM_APP + 5;
/// Windows gives this message its number.
// SAFETY: the name is null-terminated.
static TASKBAR_CREATED: LazyLock<u32> = LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

/// Sent by the hook as the `wparam` of `WM_KEY`.
const KEY_PRESSED: usize = 0;
/// The press was a tap, or a tap with another key: nothing to dictate.
const KEY_TAPPED: usize = 1;
const KEY_RELEASED: usize = 2;
const KEY_CANCELLED: usize = 3;
/// Nobody knows when the key was released.
const KEY_LOST: usize = 4;
/// The same, but it is only noticed by the next press.
const KEY_MISSED: usize = 5;

/// What the hook knows. Separate from [`App`], because the hook can be called while `App` is busy drawing.
struct Keys {
    window: Cell<HWND>,
    caps: Cell<Caps>,
    pressed_at: Cell<Option<Instant>>,
    /// The last key-down of Caps Lock, repeated ones included.
    last_down: Cell<Option<Instant>>,
    /// Shift and Ctrl held together with Caps Lock, see [`Settings::presses_enter`].
    shift: Cell<bool>,
    ctrl: Cell<bool>,
    /// Another key was pressed since the dictation began.
    other_key: Cell<bool>,
    /// Esc belongs to the dictation, not to the active window.
    takes_esc: Cell<bool>,
    /// Esc is down and was taken: its repeats and release are not for the active window either.
    esc_taken: Cell<bool>,
}

thread_local! {
    static KEYS: Keys = const {
        Keys {
            window: Cell::new(ptr::null_mut()),
            caps: Cell::new(Caps::Up),
            pressed_at: Cell::new(None),
            last_down: Cell::new(None),
            shift: Cell::new(false),
            ctrl: Cell::new(false),
            other_key: Cell::new(false),
            takes_esc: Cell::new(false),
            esc_taken: Cell::new(false),
        }
    };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

impl Keys {
    fn held(&self) -> Duration {
        self.pressed_at.get().map(|t| t.elapsed()).unwrap_or_default()
    }

    /// Changes the Caps Lock state through one of its methods.
    fn update<R>(&self, change: impl FnOnce(&mut Caps, Duration) -> R) -> R {
        let mut caps = self.caps.get();
        let result = change(&mut caps, self.held());
        self.caps.set(caps);
        result
    }

    fn post(&self, what: usize) {
        // SAFETY: posting to a window that is already gone fails harmlessly.
        unsafe { PostMessageW(self.window.get(), WM_KEY, what, 0) };
    }

    /// Keys may have been released unseen. `what` is posted if Caps Lock was down.
    fn forget(&self, what: usize) {
        self.esc_taken.set(false);
        if self.caps.replace(Caps::Up).is_down() {
            self.post(what);
        }
    }

    /// True if no other program may see the key.
    fn on_key(&self, key: u16, up: bool, now: Instant) -> bool {
        match key {
            VK_CAPITAL if up => {
                if !self.caps.get().is_down() {
                    return false; // the key-down was not ours
                }
                if self.update(Caps::release) {
                    tap_caps_lock();
                    self.post(KEY_TAPPED);
                } else {
                    self.post(KEY_RELEASED);
                }
                true
            }
            VK_CAPITAL => {
                let previous = self.last_down.replace(Some(now));
                if previous.is_some_and(|t| now.duration_since(t) > RELEASE_MISSED) {
                    self.forget(KEY_MISSED);
                }
                if !self.caps.get().is_down() {
                    self.pressed_at.set(Some(now));
                    self.shift.set(is_down(VK_SHIFT));
                    // AltGr looks like Ctrl with the right Alt.
                    self.ctrl.set(is_down(VK_CONTROL) && !is_down(VK_RMENU));
                    self.update(|caps, _| caps.press());
                    self.post(KEY_PRESSED);
                }
                true
            }
            VK_ESCAPE if up => self.esc_taken.replace(false),
            VK_ESCAPE if self.esc_taken.get() => true,
            VK_ESCAPE if self.caps.get() == Caps::Pressed || self.takes_esc.get() => {
                self.esc_taken.set(true);
                self.update(|caps, _| caps.cancel());
                self.post(KEY_CANCELLED);
                true
            }
            VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL => {
                // Pressed a moment after Caps Lock, they still belong to it.
                if !up && self.caps.get() == Caps::Pressed {
                    if matches!(key, VK_LSHIFT | VK_RSHIFT) { &self.shift } else { &self.ctrl }.set(true);
                }
                false
            }
            _ => {
                // Alt and Win do nothing until they are released, and repeat while they are held.
                if !up && !matches!(key, VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN) {
                    self.other_key.set(true);
                }
                if !up && self.update(Caps::chord) {
                    tap_caps_lock();
                    self.post(KEY_TAPPED);
                }
                false
            }
        }
    }
}

fn is_down(key: u16) -> bool {
    // SAFETY: a plain call.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// The user has pressed a key or a mouse button and may be in another place now.
fn is_disturbed() -> bool {
    // The last two are "back" and "forward".
    let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];
    buttons.into_iter().any(is_down) || KEYS.with(|keys| keys.other_key.get())
}

/// Switches the case, as Caps Lock normally does.
fn tap_caps_lock() {
    // The position too: Remote Desktop and the like pass it on instead of the code.
    press_key(VK_CAPITAL, 0x3A);
}

fn press_key(code: u16, scan: u16) {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: code, wScan: scan, dwFlags: flags, ..Default::default() } },
    };
    let keys = [key(0), key(KEYEVENTF_KEYUP)];
    // SAFETY: the pointer comes with its length.
    unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) };
}

unsafe extern "system" fn keyboard_hook(code: i32, message: WPARAM, info: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows passes this structure with HC_ACTION.
        let event = unsafe { &*(info as *const KBDLLHOOKSTRUCT) };
        // Skips simulated keys, including our own from `tap_caps_lock`.
        if event.flags & LLKHF_INJECTED == 0
            && KEYS.with(|keys| keys.on_key(event.vkCode as u16, event.flags & LLKHF_UP != 0, Instant::now()))
        {
            return 1;
        }
    }
    // SAFETY: passes the arguments on unchanged.
    unsafe { CallNextHookEx(ptr::null_mut(), code, message, info) }
}

/// The screen was locked or a UAC prompt has appeared. The hook sees no keys there.
unsafe extern "system" fn desktop_switched(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    KEYS.with(|keys| keys.forget(KEY_LOST));
}

/// Whether the program may quit for an update, for the other threads: nothing is going on, or something is, or it is about
/// to quit and there must be no new dictation.
const FREE: u8 = 0;
const BUSY: u8 = 1;
const CLOSED: u8 = 2;

fn change(state: &AtomicU8, from: u8, to: u8) -> bool {
    state.compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    /// The microphone is on, but the press can still turn out to be a tap.
    Armed,
    Recording,
    Recognizing {
        cancelled: bool,
    },
    /// The text is ready, but the browser has not told the site yet.
    Locating,
    /// The text is ready but cannot be typed yet.
    Inserting(Wait),
}

/// Where in the browser the dictation started.
enum Page {
    /// Not a browser, or the sites have no profiles of their own.
    Unneeded,
    /// Since when the browser has been asked.
    Asked(Instant),
    Known(Place),
    /// The browser does not tell. Typing may be off for this site, so the text is only kept.
    Unknown,
}

/// The second look into the browser, right before typing: the user may be on another page or in another field by now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Needed,
    Asked(Instant),
    Same,
    Left,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Wait {
    since: Instant,
    /// The last time something was in the way.
    busy_at: Option<Instant>,
    /// What it was, and when it began.
    obstacle: Option<(Obstacle, Instant)>,
    /// The overlay asks the user to remove it.
    asked: bool,
    /// Only matters if the page is known.
    check: Check,
}

struct App {
    window: HWND,
    overlay: Overlay,
    worker: Sender<Command>,
    events: Receiver<Event>,
    settings: Arc<Mutex<Settings>>,
    phase: Phase,
    /// See [`FREE`].
    state: Arc<AtomicU8>,
    /// Number of the current recording.
    id: u32,
    /// When it began.
    began: Instant,
    bars: [f32; BARS],
    /// Sound is coming in: the user may speak.
    mic_on: bool,
    /// The last [`Notice::Recording`].
    recording: bool,
    /// Why the microphone did not start. Not shown while the press can still turn out to be a tap.
    mic_error: Option<MicError>,
    /// Where to type. `None` once the user has left that field, even if they come back.
    target: Option<Target>,
    /// The program where the dictation started, see [`Target::app`].
    app: String,
    /// The name of the language of this dictation.
    language: &'static str,
    page: Page,
    /// Started when it is needed for the first time.
    finder: Option<Finder>,
    places: (Sender<(u32, Option<Place>)>, Receiver<(u32, Option<Place>)>),
    /// Number of the last request to `finder`.
    request: u32,
    /// Name of the settings for `app` or for the site. Empty if they are unknown.
    profile: String,
    on_notice: Box<dyn Fn(Notice)>,
    /// Shift and Ctrl of this dictation. The ones in [`Keys`] may already belong to the next press.
    shift: bool,
    ctrl: bool,
    /// The user has pressed a key or a mouse button since the dictation began. They may be in another chat of the same
    /// window by now, which `target` does not notice, and Enter would send the text there.
    disturbed: bool,
    /// The user has not ended the phrase, so it may not be complete and must not be sent.
    is_cut: bool,
    /// Whether typing is on for `profile`. Decided together with `enter`.
    types: bool,
    /// Press Enter after the text. Decided when the recording starts or as soon as the site is known, so that it is
    /// what the overlay shows.
    enter: bool,
    /// The last recognized phrase.
    last: Arc<Mutex<String>>,
    hide_at: Option<Instant>,
    /// When to draw the next frame. `None` if the overlay does not show the recognition.
    next_frame: Option<Instant>,
}

impl App {
    fn on_key(&mut self, what: usize) {
        match (what, self.phase) {
            // SAFETY: the window is ours.
            (KEY_PRESSED, _) => unsafe {
                SetTimer(self.window, 1, TICK_MS, None);
            },
            (KEY_RELEASED, Phase::Recording) => self.finish(),
            (KEY_TAPPED | KEY_RELEASED | KEY_LOST | KEY_MISSED, Phase::Armed) => self.discard(),
            (KEY_LOST, Phase::Recording) => self.finish_early(),
            // The new dictation is more important, and recognizing the old one would keep it waiting.
            (KEY_MISSED, Phase::Recording) => {
                self.discard();
                self.hide();
            }
            (KEY_CANCELLED, phase) => {
                match phase {
                    Phase::Armed | Phase::Recording => self.discard(),
                    Phase::Locating | Phase::Inserting(_) => self.set_phase(Phase::Idle),
                    Phase::Recognizing { .. } => self.set_phase(Phase::Recognizing { cancelled: true }),
                    Phase::Idle => {}
                }
                self.message(Tone::Neutral, texts::cancelled(), 900);
            }
            _ => {}
        }
    }

    fn on_tick(&mut self) {
        if self.hide_at.is_some_and(|t| Instant::now() >= t) {
            if matches!(self.phase, Phase::Recognizing { cancelled: false } | Phase::Locating | Phase::Inserting(_)) {
                self.show_recognizing();
            } else {
                self.hide();
            }
        }
        let (caps, held) = KEYS.with(|keys| (keys.caps.get(), keys.held()));
        if caps == Caps::Pressed && held >= MIC_AFTER && self.phase == Phase::Idle
            && (change(&self.state, FREE, BUSY) || self.state.load(Ordering::Acquire) == BUSY)
        {
            self.id = self.id.wrapping_add(1);
            self.began = Instant::now();
            self.bars = [0.0; BARS];
            self.mic_on = false;
            self.mic_error = None;
            self.target = Target::current();
            self.app = self.target.as_ref().map(|target| target.app().to_owned()).unwrap_or_default();
            self.language = models::name(Speech::chosen(&self.settings()).language).unwrap_or_default();
            KEYS.with(|keys| keys.other_key.set(false));
            self.disturbed = false;
            self.is_cut = false;
            self.types = false;
            self.enter = false;
            let microphone = self.settings().microphone.clone();
            self.send(Command::Start(self.id, microphone));
            self.find_page();
            self.set_phase(Phase::Armed);
        }
        if self.phase != Phase::Idle && self.target.as_ref().is_some_and(|target| target.state() == State::Left) {
            self.target = None;
            if matches!(self.page, Page::Asked(_)) {
                self.on_page(None); // the answer would be about another window
            } else if self.phase == Phase::Recording {
                self.show_recording();
            }
        }
        if matches!(self.page, Page::Asked(since) if since.elapsed() >= PLACE_WAIT) {
            self.on_page(None);
        }
        if KEYS.with(|keys| keys.update(Caps::hold)) {
            if matches!(self.phase, Phase::Inserting(wait) if wait.asked && wait.check == Check::Needed) {
                // The overlay already says what to do.
            } else if self.phase != Phase::Armed {
                self.message(Tone::Neutral, texts::still_recognizing(), 1400);
            } else if let Some(e) = self.mic_error.take() {
                self.discard();
                self.message(Tone::Bad, &texts::mic_error(e), 3500);
            } else {
                (self.shift, self.ctrl) = KEYS.with(|keys| (keys.shift.get(), keys.ctrl.get()));
                self.decide();
                self.set_phase(Phase::Recording);
                self.show_recording();
            }
        }
        if self.phase != Phase::Idle && self.notice_disturbance() && self.phase == Phase::Recording {
            self.show_recording();
        }
        if self.phase == Phase::Recording && held >= MAX_RECORDING {
            self.finish();
        }
        if let Phase::Inserting(wait) = self.phase {
            self.insert(wait);
        }
        if self.next_frame.is_some_and(|t| Instant::now() >= t) {
            self.show_recognizing();
        }
        let waiting = KEYS.with(|keys| keys.caps.get()) == Caps::Pressed || self.phase != Phase::Idle;
        if !waiting && self.hide_at.is_none() {
            // SAFETY: the window is ours.
            unsafe { KillTimer(self.window, 1) };
        }
    }

    fn on_worker(&mut self) {
        let mut has_new_bars = false;
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Loaded(result) => {
                    if matches!(&result, Err(e) if e.needs_download()) {
                        (self.on_notice)(Notice::NoModel);
                    }
                    match result {
                        _ if self.phase != Phase::Idle => {}
                        Ok(language) => {
                            let language = models::name(language).unwrap_or(language);
                            self.message(Tone::Good, &texts::ready(language), 2700);
                        }
                        Err(e) => self.message(Tone::Bad, &texts::load_error(&e), 10_000),
                    }
                }
                Event::Level(id, level) if id == self.id => {
                    self.bars.rotate_left(1);
                    self.bars[BARS - 1] = level;
                    self.mic_on = true;
                    has_new_bars = true;
                }
                Event::MicFailed(id, e) if id == self.id => match self.phase {
                    Phase::Armed => self.mic_error = Some(e),
                    Phase::Recording if self.mic_on => {
                        self.mic_error = Some(e);
                        self.finish_early();
                    }
                    Phase::Recognizing { cancelled: false } if self.mic_on => {
                        self.mic_error = Some(e);
                        self.cut();
                    }
                    Phase::Recording => {
                        self.discard();
                        self.message(Tone::Bad, &texts::mic_error(e), 3500);
                    }
                    Phase::Recognizing { cancelled: false } => {
                        // There is nothing to recognize, so the coming answer is of no interest.
                        self.set_phase(Phase::Recognizing { cancelled: true });
                        self.message(Tone::Bad, &texts::mic_error(e), 3500);
                    }
                    _ => {}
                },
                Event::Recognized(id, result) if id == self.id => {
                    let cancelled = self.phase == Phase::Recognizing { cancelled: true };
                    self.set_phase(Phase::Idle);
                    match result {
                        _ if cancelled => {}
                        Ok(text) => {
                            let text = replacements::write(&text, &self.settings().replacements);
                            if text.is_empty() {
                                if !self.show_mic_error() {
                                    self.message(Tone::Neutral, texts::nothing_recognized(), 1600);
                                }
                                continue;
                            }
                            *self.last.lock().unwrap() = text;
                            self.notice_disturbance();
                            // From now on it is about the wait alone.
                            KEYS.with(|keys| keys.other_key.set(false));
                            if matches!(self.page, Page::Asked(_)) {
                                self.set_phase(Phase::Locating);
                            } else {
                                self.deliver();
                            }
                        }
                        Err(e) => {
                            if matches!(e, LoadError::Outdated) {
                                (self.on_notice)(Notice::NoModel); // its download may have failed
                            }
                            self.message(Tone::Bad, &texts::load_error(&e), 10_000);
                        }
                    }
                }
                _ => {}
            }
        }
        if has_new_bars && self.phase == Phase::Recording {
            self.show_recording();
        }
    }

    /// From now on Enter is out of the question. True if it is news.
    fn notice_disturbance(&mut self) -> bool {
        let news = !self.disturbed && is_disturbed();
        if news {
            self.disturbed = true;
            self.enter = false;
        }
        news
    }

    /// Asks the browser which site is open, if sites have their own settings.
    fn find_page(&mut self) {
        self.page = Page::Unneeded;
        self.profile = self.app.clone();
        if self.target.is_some() && site::is_browser(&self.app) && self.settings().sites {
            self.profile.clear();
            self.page = if self.look() { Page::Asked(Instant::now()) } else { Page::Unknown };
        }
    }

    /// The answer comes to `on_place`. False if nobody can be asked.
    fn look(&mut self) -> bool {
        if self.finder.is_none() {
            let (sender, window) = (self.places.0.clone(), self.window as usize);
            let finder = Finder::new(move |request, place| {
                if sender.send((request, place)).is_ok() {
                    // SAFETY: if the window is already gone, this fails harmlessly.
                    unsafe { PostMessageW(window as HWND, WM_PLACE, 0, 0) };
                }
            });
            self.finder = finder.ok();
        }
        let (Some(finder), Some(target)) = (&self.finder, &self.target) else { return false };
        self.request = self.request.wrapping_add(1);
        finder.find(self.request, target.process());
        true
    }

    fn on_place(&mut self) {
        while let Ok((request, place)) = self.places.1.try_recv() {
            if request != self.request {
                continue;
            }
            self.notice_disturbance();
            if matches!(self.page, Page::Asked(_)) {
                let stayed = self.target.as_ref().is_some_and(|target| target.state() != State::Left);
                // Otherwise it may be another page than the one where the dictation started.
                self.on_page(place.filter(|_| stayed && !self.disturbed));
            } else if let (Phase::Inserting(mut wait), Page::Known(start)) = (self.phase, &self.page)
                && matches!(wait.check, Check::Asked(_))
            {
                let same = place.is_some_and(|now| !start.is_left_for(&now, self.disturbed));
                wait.check = if same { Check::Same } else { Check::Left };
                self.insert(wait);
            }
        }
    }

    fn on_page(&mut self, place: Option<Place>) {
        self.profile = match &place {
            Some(Place { site: Some(domain), .. }) => site_profile(&self.app, domain),
            Some(_) => self.app.clone(),
            None => String::new(),
        };
        self.page = place.map_or(Page::Unknown, Page::Known);
        match self.phase {
            Phase::Armed | Phase::Idle => {} // decided when the recording starts, if it does
            Phase::Locating => {
                self.decide();
                self.deliver();
            }
            _ => {
                self.decide();
                if self.phase == Phase::Recording {
                    self.show_recording();
                }
            }
        }
    }

    /// Whether to type and to press Enter. Neither while the site is unknown.
    fn decide(&mut self) {
        let settings = self.settings();
        self.types = matches!(self.page, Page::Unneeded | Page::Known(_)) && settings.types_into(&self.profile);
        self.enter =
            self.types && !self.disturbed && !self.is_cut && settings.presses_enter(&self.profile, self.shift, self.ctrl);
    }

    /// The text is ready, and it is known whether to type it.
    fn deliver(&mut self) {
        self.set_phase(Phase::Idle);
        if !self.profile.is_empty() && self.settings().app(&self.profile).is_none() {
            (self.on_notice)(Notice::NewApp(&self.profile));
        }
        if matches!(self.page, Page::Unknown) {
            // After the user has left the window, nobody can tell what was open there.
            let text = if self.target.is_some() { texts::site_unknown() } else { texts::not_inserted() };
            self.message(Tone::Warning, &text, 3500);
        } else if !self.types {
            self.message(Tone::Neutral, &texts::kept(), 3500);
        } else {
            let since = Instant::now();
            self.insert(Wait { since, busy_at: None, obstacle: None, asked: false, check: Check::Needed });
        }
    }

    fn finish(&mut self) {
        self.send(Command::Finish(self.id));
        self.set_phase(Phase::Recognizing { cancelled: false });
        self.show_recognizing();
    }

    /// Not because the user has released the key.
    fn finish_early(&mut self) {
        self.cut();
        self.finish();
    }

    fn cut(&mut self) {
        self.is_cut = true;
        self.enter = false;
    }

    /// Why the phrase is not complete, if the microphone has failed after a part of it.
    fn show_mic_error(&mut self) -> bool {
        let error = self.mic_error.take();
        if let Some(e) = error {
            self.message(Tone::Bad, &texts::mic_error(e), 3500);
        }
        error.is_some()
    }

    /// Types the text, or leaves it for the next tick.
    fn insert(&mut self, mut wait: Wait) {
        let state = self.target.as_ref().map_or(State::Left, Target::state);
        let mut give_up = state == State::Left || wait.since.elapsed() >= BUSY_WAIT;
        if let State::Busy(obstacle) = state {
            wait.check = Check::Needed;
            let now = Instant::now();
            wait.busy_at = Some(now);
            let seen = match wait.obstacle {
                Some((known, seen)) if known == obstacle => seen,
                _ => {
                    wait.obstacle = Some((obstacle, now));
                    wait.asked = false;
                    if matches!(obstacle, Obstacle::Alt | Obstacle::Win) {
                        press_key(NO_KEY, 0);
                    }
                    now
                }
            };
            give_up |= match obstacle {
                Obstacle::Focus => seen.elapsed() >= FOCUS_WAIT,
                // The user is busy with the keys of the menu, or clicks outside to close it.
                Obstacle::Menu => false,
                // The user is selecting text or running a shortcut, not just slow to release the key.
                Obstacle::Shift | Obstacle::Alt | Obstacle::Ctrl | Obstacle::Win => is_disturbed(),
            };
            if !give_up && !wait.asked && seen.elapsed() >= ASK_AFTER {
                wait.asked = true;
                self.show(&View::Message(Tone::Warning, texts::obstacle(obstacle)));
            }
        }
        let settled = wait.busy_at.is_none_or(|t| t.elapsed() >= SETTLE);
        let mut ready = state == State::Ready && settled;
        if ready && matches!(self.page, Page::Known(_)) {
            if wait.check == Check::Needed && self.look() {
                wait.check = Check::Asked(Instant::now());
            }
            ready = wait.check == Check::Same;
            give_up = !ready && !matches!(wait.check, Check::Asked(since) if since.elapsed() < PLACE_WAIT);
        }
        if !ready && !give_up {
            self.set_phase(Phase::Inserting(wait));
            return;
        }
        self.set_phase(Phase::Idle);
        let inserted = match self.target.take() {
            Some(target) if ready => {
                // The space before the next phrase is not needed before Enter.
                let last = self.last.lock().unwrap().clone();
                let text = if self.enter { last.trim_end_matches(' ') } else { &last };
                target.insert(text, self.enter)
            }
            _ => Inserted::No,
        };
        match inserted {
            Inserted::Yes if self.show_mic_error() => {}
            Inserted::Yes => self.hide(),
            Inserted::No => self.message(Tone::Warning, &texts::not_inserted(), 3500),
            Inserted::Unknown => self.message(Tone::Warning, &texts::maybe_inserted(), 5000),
        }
    }

    fn copy_last(&mut self) {
        if self.phase != Phase::Idle {
            return;
        }
        let last = self.last.lock().unwrap().clone();
        if last.is_empty() {
            self.message(Tone::Neutral, texts::nothing_to_copy(), 1400);
        } else if clipboard::copy(self.window, last.trim_end_matches(' ')) {
            self.message(Tone::Good, texts::copied(), 1400);
        } else {
            self.message(Tone::Warning, &texts::clipboard_busy(), 1400);
        }
    }

    fn discard(&mut self) {
        self.send(Command::Discard);
        self.set_phase(Phase::Idle);
    }

    /// Called after every message, so nobody sees what is in between.
    fn tell_state(&mut self) {
        let recording = self.phase == Phase::Recording && self.mic_on;
        if recording != self.recording {
            self.recording = recording;
            (self.on_notice)(Notice::Recording(recording));
        }
        let pressed = KEYS.with(|keys| keys.caps.get()) == Caps::Pressed;
        // A message is not to disappear before the user has read it.
        if pressed || self.phase != Phase::Idle || self.hide_at.is_some() {
            change(&self.state, FREE, BUSY);
        } else {
            change(&self.state, BUSY, FREE);
        }
    }

    fn set_phase(&mut self, phase: Phase) {
        self.phase = phase;
        let takes_esc = match phase {
            Phase::Recording | Phase::Recognizing { cancelled: false } | Phase::Locating => true,
            // Esc closes the menu.
            Phase::Inserting(wait) => !matches!(wait.obstacle, Some((Obstacle::Menu, _))),
            _ => false,
        };
        KEYS.with(|keys| keys.takes_esc.set(takes_esc));
    }

    /// Stays until something else is shown.
    fn show(&mut self, view: &View) {
        self.hide_at = None;
        self.next_frame = None;
        self.overlay.show(view);
    }

    /// The program or the site of this dictation.
    fn place(&self) -> String {
        match &self.page {
            Page::Known(Place { site: Some(domain), .. }) => domain.clone(),
            _ => self.app.clone(),
        }
    }

    fn show_recognizing(&mut self) {
        let next = Instant::now() + FRAME;
        let (app, language, bars, time) = (self.place(), self.language, self.bars, self.began.elapsed());
        self.show(&View::Recognizing(Source { app: &app, language, bars: &bars, time }));
        self.next_frame = Some(next);
    }

    fn show_recording(&mut self) {
        if self.mic_on {
            let (app, language, bars, time) = (self.place(), self.language, self.bars, self.began.elapsed());
            let outcome = match self.target {
                _ if matches!(self.page, Page::Asked(_)) => Outcome::Checking,
                None if matches!(self.page, Page::Unknown) => Outcome::WindowChanged,
                _ if !self.types => Outcome::Keep,
                None => Outcome::WindowChanged,
                Some(_) if self.enter => Outcome::TypeAndEnter,
                Some(_) => Outcome::Type,
            };
            self.show(&View::Recording(Source { app: &app, language, bars: &bars, time }, outcome));
        }
    }

    fn hide(&mut self) {
        self.hide_at = None;
        self.next_frame = None;
        self.overlay.hide();
    }

    fn message(&mut self, tone: Tone, text: &str, ms: u64) {
        self.show(&View::Message(tone, text));
        self.hide_at = Some(Instant::now() + Duration::from_millis(ms));
        // SAFETY: the window is ours.
        unsafe { SetTimer(self.window, 1, TICK_MS, None) };
    }

    /// The current settings; the user can change them at any moment.
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    fn follow_settings(&mut self) {
        let settings = self.settings();
        self.send(Command::Use(Speech::chosen(&settings)));
        self.send(Command::Words(settings.entries()));
    }

    fn send(&self, command: Command) {
        // The worker only ends when this sender is dropped.
        let _ = self.worker.send(command);
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let with_app = |act: &dyn Fn(&mut App)| {
        APP.with_borrow_mut(|app| {
            app.iter_mut().for_each(|app| {
                act(app);
                app.tell_state();
            });
        });
        0
    };
    match message {
        WM_KEY => with_app(&|app| app.on_key(wparam)),
        WM_TIMER => with_app(&App::on_tick),
        WM_WORKER => with_app(&App::on_worker),
        WM_COPY_LAST => with_app(&App::copy_last),
        WM_PLACE => with_app(&App::on_place),
        WM_SETTINGS => with_app(&App::follow_settings),
        WM_TASKBAR => with_app(&|app| (app.on_notice)(Notice::TaskbarCreated)),
        WM_DESTROY => {
            // SAFETY: a plain call.
            unsafe { PostQuitMessage(0) };
            0
        }
        // It is sent, not posted, so it may come in the middle of another call, while the app is in use.
        // SAFETY: a plain call on our own window.
        _ if message == *TASKBAR_CREATED => unsafe { PostMessageW(window, WM_TASKBAR, 0, 0) as LRESULT },
        // SAFETY: passes the arguments on unchanged. Also destroys the window on WM_CLOSE, which only comes from other
        // programs.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// What the rest of the program has to know.
pub enum Notice<'a> {
    /// A dictation is over in a program or on a site that has no profile.
    NewApp(&'a str),
    /// The speech model for the chosen language has to be downloaded.
    NoModel,
    /// The user is being recorded and may speak, or not any more.
    Recording(bool),
    /// The taskbar is new, or the scale of the primary monitor has changed.
    TaskbarCreated,
    /// Another program has closed the windows of this one, so it has to quit. The dictation has already ended.
    Closed,
}

/// Dictation works until this is dropped.
pub struct Dictation {
    /// A window handle; an address, because raw pointers cannot move between threads.
    window: usize,
    state: Arc<AtomicU8>,
    last: Arc<Mutex<String>>,
    /// Dropped to tell the thread that its end is intended.
    alive: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Dictation {
    /// `settings` may be changed later; the next dictation follows them. `on_notice` is called on the thread of the keyboard hook, so it must return at once.
    /// `last` is the phrase that can be copied until there is another one.
    pub fn start(
        settings: Arc<Mutex<Settings>>,
        last: String,
        on_notice: impl Fn(Notice) + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, started) = sync_channel(1);
        let (state, last) = (Arc::new(AtomicU8::new(FREE)), Arc::new(Mutex::new(last)));
        let shared = (state.clone(), last.clone());
        let (alive, is_alive) = channel();
        let thread = std::thread::Builder::new().name("dictation".to_owned()).spawn(move || {
            let _raised = Raised::new();
            let window = match create_window() {
                Ok(window) => window,
                Err(e) => return drop(sender.send(Err(e))),
            };
            let result = run(window, settings, shared, Box::new(on_notice), || drop(sender.send(Ok(window as usize))));
            // SAFETY: the window is ours; if it is already gone, this fails harmlessly.
            unsafe { DestroyWindow(window) };
            let on_notice = APP.take().map(|app| app.on_notice);
            if let Err(e) = result {
                let _ = sender.send(Err(e));
            } else if let (Some(on_notice), Err(TryRecvError::Empty)) = (on_notice, is_alive.try_recv()) {
                on_notice(Notice::Closed);
                // The windows of the event loop may have been closed too, and then it does not hear anything.
                if is_alive.recv_timeout(QUIT_WAIT) == Err(RecvTimeoutError::Timeout) {
                    std::process::exit(0);
                }
            }
        })?;
        let window = started.recv().map_err(io::Error::other)??;
        Ok(Self { window, state, last, alive: Some(alive), thread: Some(thread) })
    }

    /// From now on there is no new dictation. Does nothing and returns false in the middle of one, or while a message is
    /// shown.
    pub fn close(&self) -> bool {
        change(&self.state, FREE, CLOSED)
    }

    /// The program does not quit after all.
    pub fn reopen(&self) {
        change(&self.state, CLOSED, FREE);
    }

    /// The last recognized phrase.
    pub fn last(&self) -> String {
        self.last.lock().unwrap().clone()
    }

    /// The language of the dictation in the settings, its model or the user's words may be other ones now.
    pub fn follow_settings(&self) {
        // SAFETY: if the window is already gone, this fails harmlessly.
        unsafe { PostMessageW(self.window as HWND, WM_SETTINGS, 0, 0) };
    }

    /// Puts the last phrase on the clipboard and says so on the overlay.
    pub fn copy_last(&self) {
        // SAFETY: if the window is already gone, this fails harmlessly.
        unsafe { PostMessageW(self.window as HWND, WM_COPY_LAST, 0, 0) };
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.alive = None;
        // Not a message to the window: other programs could send the same one by chance.
        // SAFETY: if the window is already gone, there is no such thread, and this fails harmlessly.
        unsafe {
            let thread = GetWindowThreadProcessId(self.window as HWND, ptr::null_mut());
            PostThreadMessageW(thread, WM_QUIT, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn create_window() -> io::Result<HWND> {
    // SAFETY: the class name and the procedure are static.
    let window = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(ptr::null());
        let name = w!("KxsoftCapscribeOverlay");
        let class =
            WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: name, ..Default::default() };
        RegisterClassW(&class);
        let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let none = ptr::null_mut();
        CreateWindowExW(style, name, ptr::null(), WS_POPUP, 0, 0, 0, 0, none, none, instance, ptr::null())
    };
    if window.is_null() { Err(io::Error::last_os_error()) } else { Ok(window) }
}

/// Handles the hook and the overlay until the window is closed.
fn run(
    window: HWND,
    settings: Arc<Mutex<Settings>>,
    (state, last): (Arc<AtomicU8>, Arc<Mutex<String>>),
    on_notice: Box<dyn Fn(Notice)>,
    on_start: impl FnOnce(),
) -> io::Result<()> {
    let (sender, events) = channel();
    let address = window as usize;
    let (speech, words) = {
        let settings = settings.lock().unwrap();
        (Speech::chosen(&settings), settings.entries())
    };
    let worker = worker::spawn(speech, move |event| {
        if sender.send(event).is_ok() {
            // SAFETY: if the window is already gone, this fails harmlessly.
            unsafe { PostMessageW(address as HWND, WM_WORKER, 0, 0) };
        }
    })?;
    let _ = worker.send(Command::Words(words));
    APP.set(Some(App {
        window,
        overlay: Overlay::new(window),
        worker,
        events,
        settings,
        phase: Phase::Idle,
        state,
        id: 0,
        began: Instant::now(),
        bars: [0.0; BARS],
        mic_on: false,
        recording: false,
        mic_error: None,
        target: None,
        app: String::new(),
        language: "",
        page: Page::Unneeded,
        finder: None,
        places: channel(),
        request: 0,
        profile: String::new(),
        on_notice,
        shift: false,
        ctrl: false,
        disturbed: false,
        is_cut: false,
        types: false,
        enter: false,
        last,
        hide_at: None,
        next_frame: None,
    }));
    KEYS.with(|keys| keys.window.set(window));
    // SAFETY: the hooks live as long as this message loop, which they need.
    unsafe {
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), GetModuleHandleW(ptr::null()), 0);
        if hook.is_null() {
            return Err(io::Error::last_os_error());
        }
        let (event, none) = (EVENT_SYSTEM_DESKTOPSWITCH, ptr::null_mut());
        let desktop = SetWinEventHook(event, event, none, Some(desktop_switched), 0, 0, WINEVENT_OUTOFCONTEXT);
        on_start();
        let mut message = MSG::default();
        while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
        UnhookWinEvent(desktop);
        UnhookWindowsHookEx(hook);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};

    use super::*;

    const LETTER: u16 = b'A' as u16;

    /// What the hook has posted. Without a window the messages go to the queue of the test thread.
    fn posted() -> Vec<usize> {
        let mut message = MSG::default();
        let mut found = Vec::new();
        // SAFETY: the pointer is valid for the call.
        while unsafe { PeekMessageW(&mut message, ptr::null_mut(), WM_KEY, WM_KEY, PM_REMOVE) } != 0 {
            found.push(message.wParam);
        }
        found
    }

    fn after(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn a_release_without_a_press_is_left_to_windows() {
        KEYS.with(|keys| {
            assert!(!keys.on_key(VK_CAPITAL, true, Instant::now()));
            assert!(!keys.on_key(VK_ESCAPE, false, Instant::now()));
            assert!(!keys.on_key(LETTER, false, Instant::now()));
            assert!(posted().is_empty());
        });
    }

    #[test]
    fn a_whole_esc_press_is_taken_and_cancels_once() {
        KEYS.with(|keys| {
            let now = Instant::now();
            keys.takes_esc.set(true);
            assert!(keys.on_key(VK_ESCAPE, false, now));
            keys.takes_esc.set(false); // cancelled
            assert!(keys.on_key(VK_ESCAPE, false, now));
            assert!(keys.on_key(VK_ESCAPE, true, now));
            assert_eq!(posted(), [KEY_CANCELLED]);
            assert!(!keys.on_key(VK_ESCAPE, false, now));
        });
    }

    #[test]
    fn a_missed_release_is_noticed_at_the_next_press() {
        KEYS.with(|keys| {
            let start = Instant::now();
            assert!(keys.on_key(VK_CAPITAL, false, start));
            assert!(keys.on_key(VK_CAPITAL, false, after(start, 1000)));
            assert!(keys.on_key(VK_CAPITAL, false, after(start, 1030)));
            assert_eq!(posted(), [KEY_PRESSED]);
            assert!(keys.on_key(VK_CAPITAL, false, after(start, 9000)));
            assert_eq!(posted(), [KEY_MISSED, KEY_PRESSED]);
        });
    }

    #[test]
    fn shift_and_ctrl_belong_to_the_press_until_it_is_a_hold() {
        KEYS.with(|keys| {
            let now = Instant::now();
            keys.shift.set(true); // left over from the previous press
            keys.on_key(VK_CAPITAL, false, now);
            assert!(!keys.shift.get() && !keys.ctrl.get());
            assert!(!keys.on_key(VK_LCONTROL, false, now));
            assert!(!keys.on_key(VK_LCONTROL, true, now));
            assert!(!keys.shift.get() && keys.ctrl.get());
            assert_eq!(posted(), [KEY_PRESSED]); // not a chord
            keys.caps.set(Caps::Used);
            keys.on_key(VK_RSHIFT, false, now);
            assert!(!keys.shift.get());
        });
    }

    #[test]
    fn notices_other_keys_but_not_those_of_the_dictation() {
        KEYS.with(|keys| {
            let now = Instant::now();
            keys.other_key.set(false);
            keys.on_key(VK_CAPITAL, false, now);
            keys.caps.set(Caps::Used); // or it would be a tap, which switches the real Caps Lock
            for key in [VK_LSHIFT, VK_RCONTROL, VK_LMENU, VK_RWIN, VK_CAPITAL] {
                keys.on_key(key, false, now);
                keys.on_key(key, true, now);
            }
            keys.on_key(LETTER, true, now);
            assert!(!keys.other_key.get());
            keys.on_key(LETTER, false, now);
            assert!(keys.other_key.get());
        });
    }

    #[test]
    fn a_locked_screen_ends_the_press() {
        KEYS.with(|keys| {
            keys.on_key(VK_CAPITAL, false, Instant::now());
            keys.forget(KEY_LOST);
            keys.forget(KEY_LOST);
            assert_eq!(posted(), [KEY_PRESSED, KEY_LOST]);
            assert!(!keys.on_key(VK_CAPITAL, true, Instant::now()));
        });
    }
}
