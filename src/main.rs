#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use capscribe::devices::{Device, Devices};
use capscribe::dictation::{Dictation, Notice};
use capscribe::dictionary::{self, MAX_WORDS};
use capscribe::instance::{self, Instance, Running};
use capscribe::language::{self, LANGUAGES};
use capscribe::microphone::MicError;
use capscribe::models::{self, Speech};
use capscribe::replacements::Replacement;
use capscribe::settings::{self, AppProfile, EnterMode, LoadError, Settings};
use capscribe::update::{self, Failure, Release, Started};
use capscribe::{autostart, icon, licenses, texts};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::fontique_012::fontique::Script;
use slint::fontique_012::shared_collection;
use slint::winit_030::winit::window::Theme;
use slint::{
    BackendSelector, CloseRequestResponse, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer,
    VecModel, Weak,
};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GUI_INMENUMODE, GUITHREADINFO, GetGUIThreadInfo, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, MB_ICONWARNING, MB_OK, MessageBoxW, SM_CXICON, SM_CXSMICON, SW_RESTORE, SendMessageW,
    SetForegroundWindow, ShowWindow, WM_SETICON,
};

slint::include_modules!();

/// In the order of the list in the settings window.
const ENTER_MODES: [EnterMode; 3] = [EnterMode::Never, EnterMode::Always, EnterMode::PerApp];

/// The section of the settings window with the language of the dictation.
const RECOGNITION: i32 = 2;
/// The one with the version.
const ABOUT: i32 = 5;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn main() -> Result<(), slint::PlatformError> {
    let started = run()?;
    // This program has no windows and no icon any more, and the new one has the keyboard.
    match started.map(Started::watch) {
        Some(Ok(())) => update::succeeded(),
        Some(Err(failure)) => warn(&texts::update_failed(&failure)),
        None => {}
    }
    Ok(())
}

/// Until the user quits the program or it is updated: then it returns the new one.
fn run() -> Result<Option<Started>, slint::PlatformError> {
    speak(Settings::language_in(&settings::path()).as_deref());
    let is_updated = std::env::args().any(|arg| arg == update::UPDATED);
    let last = if is_updated { update::last_phrase() } else { String::new() };
    let _instance = match claim(is_updated) {
        Ok(instance) => instance,
        Err(running) => {
            warn(match running {
                Running::This => texts::already_running(),
                Running::Original => texts::old_version_running(),
            });
            return Ok(None);
        }
    };
    let store = Rc::new(Store::default());
    let loaded = store.load();
    if let Err(e) = &loaded {
        warn(&texts::settings_error(e));
    }
    // Without the settings it is not known whether the user wants that.
    let mut is_put_off = false;
    if loaded.is_ok() && store.updates_itself() {
        match update::replace_at_start(update_arguments(shows_settings()), &last) {
            Some(Ok(started)) => return Ok(Some(started)),
            Some(Err(Failure::NotReplaced(_))) => is_put_off = true,
            None => {}
            Some(Err(failure)) => warn(&texts::update_failed(&failure)),
        }
    }
    // The settings window is always light, so its title bar and scroll bar must not follow the theme of Windows.
    BackendSelector::new().with_winit_window_attributes_hook(|window| window.with_theme(Some(Theme::Light))).select()?;
    let window = SettingsWindow::new()?;
    stop_raw_input();
    use_chinese_font();
    // Slint has chosen a language by itself.
    speak(store.current.lock().unwrap().language.as_deref());
    let names: VecModel<_> = LANGUAGES.iter().map(|language| language.name.into()).collect();
    window.set_languages(ModelRc::new(names));
    let names: VecModel<_> = models::LANGUAGES.iter().map(|&(_, name)| name.into()).collect();
    window.set_speech_languages(ModelRc::new(names));
    window.set_models(store.models.clone().into());
    window.set_words(store.words.clone().into());
    window.set_max_words(MAX_WORDS as i32);
    window.set_version(env!("CARGO_PKG_VERSION").into());
    window.set_page(env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://").into());
    let weak = window.as_weak();
    window.on_open_licenses(move || {
        if let Some(window) = weak.upgrade() {
            let error = licenses::open().err();
            window.set_licenses_error(error.map(|e| e.to_string()).unwrap_or_default().into());
        }
    });
    window.set_apps(store.rows.clone().into());
    let (weak, used) = (window.as_weak(), store.clone());
    window.on_app_used(move |name| {
        // The selection stays on the same row, not on the same number.
        if let (Some(added), Some(window)) = (used.remember(&name), weak.upgrade())
            && window.get_selected_app() >= added as i32
        {
            window.set_selected_app(window.get_selected_app() + 1);
        }
    });
    let weak = window.as_weak();
    window.window().on_close_requested(move || {
        if let Some(window) = weak.upgrade() {
            window.invoke_close_lists();
        }
        CloseRequestResponse::HideWindow
    });
    let shown = store.rows.clone();
    window.on_forget(move |row| {
        let row = row as usize;
        if row < shown.row_count() {
            shown.remove(row);
        }
    });

    let weak = window.as_weak();
    let on_notice = move |notice: Notice| {
        // Fails only when the program is closing.
        let _ = match notice {
            Notice::NewApp(name) => {
                let name = name.into();
                weak.upgrade_in_event_loop(move |window| window.invoke_app_used(name))
            }
            Notice::NoModel => weak.upgrade_in_event_loop(|window| window.invoke_model_needed()),
            Notice::Recording(on) => weak.upgrade_in_event_loop(move |window| window.invoke_recording_changed(on)),
            Notice::TaskbarCreated => weak.upgrade_in_event_loop(|window| window.invoke_taskbar_created()),
            Notice::Closed => slint::quit_event_loop(),
        };
    };
    let dictation = match Dictation::start(store.current.clone(), last, on_notice) {
        Ok(dictation) => Rc::new(dictation),
        Err(e) => {
            warn(&texts::start_error(&e));
            // Not a success: after an update the old program must come back.
            return Err(slint::PlatformError::Other(e.to_string()));
        }
    };

    let tray = Tray::new()?;
    tray.set_picture(tray_picture(false));
    let recording = Rc::new(Cell::new(false));
    let (weak, now) = (tray.as_weak(), recording.clone());
    window.on_taskbar_created(move || {
        if let Some(tray) = weak.upgrade() {
            tray.set_picture(tray_picture(now.get()));
        }
    });
    let weak = tray.as_weak();
    window.on_recording_changed(move |on| {
        recording.set(on);
        if let Some(tray) = weak.upgrade() {
            tray.set_picture(tray_picture(on));
        }
    });
    let (weak, scaled) = (window.as_weak(), store.clone());
    window.on_scale_changed(move || {
        if let Some(window) = weak.upgrade() {
            set_icons(&window, &scaled.icons);
        }
    });

    let (weak, opened, follower) = (window.as_weak(), store.clone(), dictation.clone());
    tray.on_open_settings(move || {
        if let Some(window) = weak.upgrade() {
            let _ = open(&window, &opened);
            follower.follow_settings(); // the settings may have been read only now
        }
    });
    let (weak, opened, follower) = (window.as_weak(), store.clone(), dictation.clone());
    window.on_model_needed(move || {
        if let Some(window) = weak.upgrade() {
            let speech = Speech::chosen(&opened.current.lock().unwrap());
            let works = speech.file().is_some(); // another model knows the language too
            if works || speech.model.is_outdated() {
                if works {
                    follower.follow_settings();
                } else {
                    opened.model_needed.set(Some(speech.model));
                }
                show_models(&window, &opened);
                return update_models(&window, &opened);
            }
            let _ = open(&window, &opened);
            follower.follow_settings();
            show_speech(&window, &opened);
            window.set_tab(RECOGNITION);
        }
    });
    tray.set_speech_languages(store.speech_languages.clone().into());
    show_speech_languages(&store);
    let (weak, used) = (window.as_weak(), store.clone());
    tray.on_speech_picked(move |code| {
        // Later, because this changes the menu that is calling now.
        let (weak, used) = (weak.clone(), used.clone());
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(window) = weak.upgrade() {
                use_speech(&window, &used, code);
            }
        });
    });
    let copier = dictation.clone();
    tray.on_copy_last(move || copier.copy_last());
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });

    let (weak, changed, follower) = (window.as_weak(), store.clone(), dictation.clone());
    window.on_settings_changed(move || {
        if let Some(window) = weak.upgrade() {
            let language = language::current();
            window.set_error(change(&window, &changed).into());
            if language::current() != language {
                show_microphones(&window, &changed);
                // Written in the previous language.
                window.set_download_error("".into());
                window.set_update_error("".into());
            }
            follower.follow_settings();
        }
    });
    let (weak, shown) = (window.as_weak(), store.clone());
    window.on_microphones_needed(move || {
        if let Some(window) = weak.upgrade() {
            show_microphones(&window, &shown);
        }
    });
    connect_speech(&window, &store);
    connect_model_updates(&window, &store, &dictation);
    connect_dictionary(&window, &store);
    let updates = connect_updates(&window, &tray, &store, &dictation);
    let weak = window.as_weak();
    window.on_autostart_changed(move || {
        if let Some(window) = weak.upgrade() {
            let on = window.get_autostart();
            let error = autostart::set(on).err();
            if error.is_some() {
                window.set_autostart(autostart::is_on().unwrap_or(!on));
            }
            window.set_autostart_error(error.map(|e| e.to_string()).unwrap_or_default().into());
        }
    });

    tray.show()?;
    // Only now: a program that fails to start must not do it again and again with Windows.
    if settings::is_first_start() {
        let _ = autostart::set_up();
    }
    // If this fails, the user can still switch it off and on in the window.
    let _ = autostart::take_over();
    update::clean_up(is_put_off);
    if shows_settings() {
        // Only once the event loop runs: before that there is no window to give the icon and the focus to.
        let _ = tray.as_weak().upgrade_in_event_loop(|tray| tray.invoke_open_settings());
        if is_updated {
            // Where the user has pressed the button.
            let _ = window.as_weak().upgrade_in_event_loop(|window| window.set_tab(ABOUT));
        }
    }
    slint::run_event_loop_until_quit()?;
    // Without the event loop a window on the screen would stay there until the end of the process.
    window.hide()?;
    Ok(updates.started.take())
}

const SETTINGS: &str = "--settings";

/// Whether to open the settings window at once.
fn shows_settings() -> bool {
    std::env::args().any(|arg| arg == SETTINGS)
}

/// For the new version of the program.
fn update_arguments(shows_settings: bool) -> Vec<&'static str> {
    let mut arguments = vec![update::UPDATED];
    if shows_settings {
        arguments.push(SETTINGS);
    }
    arguments
}

/// After an update the old program may still be closing.
fn claim(is_updated: bool) -> Result<Instance, Running> {
    let since = Instant::now();
    loop {
        let result = instance::claim();
        if result.is_ok() || !is_updated || since.elapsed() >= Duration::from_secs(30) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Default)]
struct Updates {
    /// The one that is offered. Only changes in the event loop.
    found: Arc<Mutex<Option<Release>>>,
    /// The new program, once it is downloaded.
    program: Arc<Mutex<Vec<u8>>>,
    /// The user wants it now, not at the next start.
    is_wanted: Cell<bool>,
    /// The user has asked for the download or for the check before it, and waits for the result.
    is_asked: Cell<bool>,
    /// When the server has answered.
    checked: Cell<Option<Instant>>,
    /// Set to stop the last download.
    cancelled: RefCell<Arc<AtomicBool>>,
    /// The new program in the place of this one.
    started: RefCell<Option<Started>>,
}

impl Updates {
    /// What the window says about the version that was found.
    fn offered(&self) -> UpdateState {
        match &*self.found.lock().unwrap() {
            Some(release) if release.is_stored() && !release.has_failed() => UpdateState::Ready,
            Some(_) => UpdateState::Available,
            None => UpdateState::Idle,
        }
    }
}

/// The version of the program and its updates: in the window and in the menu of the tray icon.
fn connect_updates(window: &SettingsWindow, tray: &Tray, store: &Rc<Store>, follower: &Rc<Dictation>) -> Rc<Updates> {
    let updates = Rc::new(Updates::default());
    let (weak, found) = (window.as_weak(), updates.found.clone());
    window.on_check_now(move || {
        let Some(window) = weak.upgrade() else { return };
        window.set_update_state(UpdateState::Checking);
        window.set_update_error("".into());
        find_update(weak.clone(), found.clone());
    });
    let (weak, menu, checked, settings) = (window.as_weak(), tray.as_weak(), updates.clone(), store.clone());
    window.on_update_checked(move |error| {
        let Some(window) = weak.upgrade() else { return };
        if error.is_empty() {
            checked.checked.set(Some(Instant::now()));
        }
        let state = window.get_update_state();
        if state == UpdateState::Downloading {
            return;
        }
        if error.is_empty() {
            let release = checked.found.lock().unwrap().clone();
            let version = release.as_ref().map(|release| release.version.as_str()).unwrap_or_default();
            // Why the same version could not be installed is still true.
            let was_offered = matches!(state, UpdateState::Available | UpdateState::Ready);
            if !was_offered || window.get_new_version() != version {
                window.set_update_error("".into());
            }
            window.set_new_version(version.into());
            offer_update(menu.clone(), weak.clone());
            if let Some(release) = release {
                window.set_update_state(checked.offered());
                let is_wanted = settings.updates_itself() && !release.has_failed();
                if is_wanted && window.get_update_state() == UpdateState::Available && update::check_folder().is_ok() {
                    checked.is_wanted.set(false);
                    checked.is_asked.set(state == UpdateState::Checking);
                    download_update(&window, &checked, release);
                }
            } else {
                update::discard(); // it may have been withdrawn
                let is_asked = matches!(state, UpdateState::Checking | UpdateState::Latest);
                window.set_update_state(if is_asked { UpdateState::Latest } else { UpdateState::Idle });
            }
        } else if state == UpdateState::Checking {
            window.set_update_state(UpdateState::Idle);
            window.set_update_error(error);
        } // otherwise the program has looked by itself, and nobody has to know
    });
    let (weak, started, dictation) = (window.as_weak(), updates.clone(), follower.clone());
    window.on_update(move || {
        let Some(window) = weak.upgrade() else { return };
        let Some(release) = started.found.lock().unwrap().clone() else { return };
        started.is_wanted.set(true);
        started.is_asked.set(true);
        if window.get_update_state() == UpdateState::Downloading {
            return;
        }
        window.set_update_error("".into());
        if release.is_stored() {
            window.set_update_state(UpdateState::Downloading);
            window.set_update_percent(100);
            let cancelled = Arc::new(AtomicBool::new(false));
            started.cancelled.replace(cancelled.clone());
            return finish_update(weak.clone(), dictation.clone(), started.clone(), cancelled);
        }
        if let Err(e) = update::check_folder() {
            return window.set_update_error(texts::replace_error(&e).into());
        }
        download_update(&window, &started, release);
    });
    let (weak, over, dictation) = (window.as_weak(), updates.clone(), follower.clone());
    window.on_update_over(move |error| {
        let Some(window) = weak.upgrade() else { return };
        let Some(release) = over.found.lock().unwrap().clone() else { return };
        let stored = || update::store(&release, &std::mem::take(&mut *over.program.lock().unwrap()));
        let result = if error.is_empty() { stored().map_err(|e| texts::replace_error(&e).into()) } else { Err(error) };
        if result.is_ok() && over.is_wanted.get() {
            let cancelled = over.cancelled.borrow().clone();
            return finish_update(weak.clone(), dictation.clone(), over.clone(), cancelled);
        }
        window.set_update_state(over.offered());
        match result {
            Ok(()) => window.set_update_error("".into()),
            Err(error) if over.is_asked.get() => {
                over.checked.set(None); // the release may be another one by now
                window.set_update_error(error);
            }
            Err(_) => {} // the program tries it again the next day, and nobody has to know
        }
    });
    let (weak, stopped) = (window.as_weak(), updates.clone());
    window.on_cancel_update(move || {
        let Some(window) = weak.upgrade() else { return };
        stopped.cancelled.borrow().store(true, Ordering::Relaxed);
        window.set_update_state(stopped.offered());
    });
    let (weak, opened, follower) = (window.as_weak(), store.clone(), follower.clone());
    tray.on_update(move || {
        if let Some(window) = weak.upgrade() {
            let _ = open(&window, &opened);
            follower.follow_settings();
            window.set_tab(ABOUT);
            window.invoke_update();
        }
    });
    // Not at once: Windows may still be starting, without the internet.
    check_later(Duration::from_secs(60), window.as_weak(), store.clone(), updates.clone());
    updates
}

/// The answer comes to `update_over`.
fn download_update(window: &SettingsWindow, updates: &Updates, release: Release) {
    window.set_update_state(UpdateState::Downloading);
    window.set_update_percent(0);
    let cancelled = Arc::new(AtomicBool::new(false));
    updates.cancelled.replace(cancelled.clone());
    let (weak, program) = (window.as_weak(), updates.program.clone());
    std::thread::spawn(move || {
        let mut shown = 0;
        let result = release.download(|percent| {
            if percent != shown {
                shown = percent;
                let cancelled = cancelled.clone();
                let _ = weak.upgrade_in_event_loop(move |window| {
                    if !cancelled.load(Ordering::Relaxed) {
                        window.set_update_percent(percent as i32);
                    }
                });
            }
            !cancelled.load(Ordering::Relaxed)
        });
        let _ = weak.upgrade_in_event_loop(move |window| {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let error = match result {
                Ok(new) => {
                    *program.lock().unwrap() = new;
                    String::new()
                }
                Err(e) => texts::download_error(&e),
            };
            window.invoke_update_over(error.into());
        });
    });
}

/// The answer comes to `update_checked`.
fn find_update(window: Weak<SettingsWindow>, found: Arc<Mutex<Option<Release>>>) {
    std::thread::spawn(move || {
        let result = update::find();
        let _ = window.upgrade_in_event_loop(move |window| {
            let error = result.as_ref().err().map(texts::check_error).unwrap_or_default();
            // What is being downloaded stays the one that is offered.
            if let (Ok(release), true) = (result, window.get_update_state() != UpdateState::Downloading) {
                *found.lock().unwrap() = release;
            }
            window.invoke_update_checked(error.into());
        });
    });
}

/// Looks for an update once a day, or every hour until the server answers.
fn check_later(wait: Duration, window: Weak<SettingsWindow>, store: Rc<Store>, updates: Rc<Updates>) {
    Timer::single_shot(wait, move || {
        let is_time = updates.checked.get().is_none_or(|checked| checked.elapsed() >= DAY);
        if is_time && store.updates_itself() {
            find_update(window.clone(), updates.found.clone());
        }
        check_later(Duration::from_secs(60 * 60), window, store, updates);
    });
}

/// Adds the item to the menu of the tray icon or removes it.
fn offer_update(tray: Weak<Tray>, window: Weak<SettingsWindow>) {
    // An open menu answers with the number of the item, which would then belong to another one.
    if is_menu_open() {
        return Timer::single_shot(Duration::from_millis(100), move || offer_update(tray, window));
    }
    if let (Some(tray), Some(window)) = (tray.upgrade(), window.upgrade()) {
        tray.set_new_version(window.get_new_version());
    }
}

/// Starts the new program instead of this one as soon as that does not interrupt anything.
fn finish_update(
    window: Weak<SettingsWindow>,
    dictation: Rc<Dictation>,
    updates: Rc<Updates>,
    cancelled: Arc<AtomicBool>,
) {
    let Some(shown) = window.upgrade() else { return };
    if cancelled.load(Ordering::Relaxed) {
        return;
    }
    // The program cannot quit while its menu is open.
    if shown.get_downloading() || is_menu_open() || !dictation.close() {
        let again = move || finish_update(window, dictation, updates, cancelled);
        return Timer::single_shot(Duration::from_millis(100), again);
    }
    match update::replace(update_arguments(shown.window().is_visible()), dictation.last()) {
        Ok(started) => {
            updates.started.replace(Some(started));
            let _ = slint::quit_event_loop();
        }
        Err(e) => {
            dictation.reopen();
            shown.set_update_state(updates.offered());
            shown.set_update_error(texts::update_failed(&e).into());
        }
    }
}

/// From now on the dictation is in the language that the list shows.
fn use_picked(window: &SettingsWindow, store: &Store) {
    window.set_speech_code(picked(window).into());
    window.invoke_settings_changed();
    show_speech(window, store);
}

/// The section with the language of the dictation.
fn connect_speech(window: &SettingsWindow, store: &Rc<Store>) {
    let (weak, shown) = (window.as_weak(), store.clone());
    window.on_speech_picked(move || {
        let Some(window) = weak.upgrade() else { return };
        window.set_download_error("".into());
        show_models(&window, &shown);
        if !window.get_model_missing() {
            use_picked(&window, &shown);
        }
    });
    let (weak, started) = (window.as_weak(), store.clone());
    window.on_download(move || {
        let Some(window) = weak.upgrade() else { return };
        let Some(model) = models::model_for(picked(&window)) else { return };
        started.picked_meanwhile.set(false);
        window.set_downloading(true);
        window.set_download_percent(0);
        window.set_download_error("".into());
        let cancelled = Arc::new(AtomicBool::new(false));
        started.cancelled.replace(cancelled.clone());
        let weak = weak.clone();
        std::thread::spawn(move || {
            // Whether it was cancelled is only certain in the event loop, where the user does it.
            let stopped = cancelled.clone();
            let mut shown = 0;
            let result = model.download(|percent| {
                if percent != shown {
                    shown = percent;
                    let cancelled = cancelled.clone();
                    let _ = weak.upgrade_in_event_loop(move |window| {
                        if !cancelled.load(Ordering::Relaxed) {
                            window.set_download_percent(percent as i32);
                        }
                    });
                }
                !cancelled.load(Ordering::Relaxed)
            });
            let done = result.is_ok();
            let error = result.err().map(|e| texts::download_error(&e)).unwrap_or_default();
            let _ = weak.upgrade_in_event_loop(move |window| {
                if !stopped.load(Ordering::Relaxed) {
                    window.invoke_download_over(error.into());
                } else if done {
                    window.invoke_speech_picked(); // it was too late to cancel
                }
            });
        });
    });
    let (weak, shown) = (window.as_weak(), store.clone());
    window.on_download_over(move |error| {
        let Some(window) = weak.upgrade() else { return };
        window.set_downloading(false);
        if error.is_empty() && shown.picked_meanwhile.get() {
            show_speech(&window, &shown);
        } else if error.is_empty() {
            use_picked(&window, &shown);
        } else {
            window.set_download_error(error);
            show_models(&window, &shown);
        }
    });
    let (weak, stopped) = (window.as_weak(), store.clone());
    window.on_cancel_download(move || {
        let Some(window) = weak.upgrade() else { return };
        stopped.cancelled.borrow().store(true, Ordering::Relaxed);
        window.set_downloading(false);
        if stopped.picked_meanwhile.get() {
            show_speech(&window, &stopped);
        } else {
            window.invoke_speech_picked(); // the list stays on this language
        }
    });
    let (weak, shown) = (window.as_weak(), store.clone());
    window.on_delete_model(move |row| {
        let Some(window) = weak.upgrade() else { return };
        let Some(&model) = shown.installed.borrow().get(row as usize) else { return };
        let error = model.delete().err();
        window.set_error(error.as_ref().map(texts::delete_error).unwrap_or_default().into());
        if let (None, Some(mut entry)) = (error, shown.models.row_data(row as usize)) {
            entry.r#use = ModelUse::Deleted;
            shown.models.set_row_data(row as usize, entry);
            show_missing(&window, &shown);
            show_speech_languages(&shown);
        }
    });
}

/// Models of another version of the program are replaced without asking the user.
fn connect_model_updates(window: &SettingsWindow, store: &Rc<Store>, follower: &Rc<Dictation>) {
    let (weak, updated, follower) = (window.as_weak(), store.clone(), follower.clone());
    window.on_model_updated(move |error| {
        let Some(window) = weak.upgrade() else { return };
        let Some(model) = updated.updating.take() else { return };
        let is_needed = updated.model_needed.get() == Some(model);
        if is_needed {
            updated.model_needed.set(None);
        }
        let speech = Speech::chosen(&updated.current.lock().unwrap());
        show_models(&window, &updated);
        if error.is_empty() {
            clean_models(&updated);
            // The user may have chosen another language of this model, which had to wait for it.
            let language = picked(&window);
            let is_waiting = language != speech.language && models::model_for(language) == Some(model);
            if is_waiting && window.window().is_visible() && !window.get_downloading() {
                use_picked(&window, &updated);
            } else {
                follower.follow_settings(); // loads the new one
            }
        } else if is_needed && speech.file().is_none() {
            let _ = open(&window, &updated);
            follower.follow_settings(); // the settings may have been read only now
            show_speech(&window, &updated);
            window.set_tab(RECOGNITION);
            if window.get_model_missing() && !window.get_downloading() {
                window.set_download_error(error);
            }
        } // otherwise the old one still works
        // Without a connection the others would fail too, so they are for later, except the one that is needed.
        let is_next = |needed: &models::Model| needed == speech.model && needed.is_outdated();
        if !model.is_outdated() || updated.model_needed.get().is_some_and(is_next) {
            update_models(&window, &updated);
        }
    });
    // By then Windows has the internet, and the old version of the program does not come back any more.
    update_models_later(Duration::from_secs(60), window.as_weak(), store.clone());
}

/// Replaces outdated models after `wait`, and then looks for them again every hour.
fn update_models_later(wait: Duration, window: Weak<SettingsWindow>, store: Rc<Store>) {
    Timer::single_shot(wait, move || {
        let Some(shown) = window.upgrade() else { return };
        store.is_settled.set(true);
        clean_models(&store);
        update_models(&shown, &store);
        update_models_later(Duration::from_secs(60 * 60), window, store);
    });
}

fn clean_models(store: &Store) {
    if store.is_settled.get() {
        models::delete_replaced();
    }
}

/// Starts to download the next model that has to be replaced, if any. The answer comes to `model_updated`.
fn update_models(window: &SettingsWindow, store: &Store) {
    if store.updating.get().is_some() {
        return;
    }
    let speech = Speech::chosen(&store.current.lock().unwrap());
    let Some(model) = models::outdated(speech.model) else { return };
    if window.get_downloading() && models::model_for(picked(window)) == Some(model) {
        return; // the user was faster
    }
    store.updating.set(Some(model));
    window.set_model_update_percent(0);
    show_models(window, store);
    let weak = window.as_weak();
    std::thread::spawn(move || {
        let mut shown = 0;
        let result = model.update(|percent| {
            if percent != shown {
                shown = percent;
                let _ = weak.upgrade_in_event_loop(move |window| window.set_model_update_percent(percent as i32));
            }
        });
        let error = result.err().map(|e| texts::download_error(&e)).unwrap_or_default();
        let _ = weak.upgrade_in_event_loop(move |window| window.invoke_model_updated(error.into()));
    });
}

/// Takes the place of a line break in the window.
const LINE_BREAK: &str = "¶";

/// What is written instead of a word, in one line. The spaces around it have a meaning, but not alone.
fn shown(written: &str) -> String {
    let blank = [' ', '\t', '\r'];
    if written.trim_matches(blank).is_empty() {
        return String::new();
    }
    written.trim_matches(&blank[1..]).replace("\r\n", LINE_BREAK).replace('\n', LINE_BREAK)
}

/// The same for the list, where nobody would see the spaces around it.
fn listed(written: &str) -> String {
    let (left, right) = (written.trim_start_matches(' ').len(), written.trim_end_matches(' ').len());
    let dots = |count| "·".repeat(count);
    dots(written.len() - left) + written.trim_matches(' ') + &dots(written.len() - right)
}

/// Then "\n" is not a line break: C:\notes, \\server\new.
fn is_path(text: &str) -> bool {
    let mut letters = text.chars();
    text.starts_with("\\\\") || letters.next().is_some_and(|c| c.is_ascii_alphabetic()) && letters.as_str().starts_with(":\\")
}

/// The section with the user's own words.
fn connect_dictionary(window: &SettingsWindow, store: &Rc<Store>) {
    let (weak, words) = (window.as_weak(), store.words.clone());
    window.on_one_line(|text| dictionary::split(&text).join(", ").into());
    window.on_written_in_one_line(|text| shown(&text).into());
    window.on_written_in_list(|text| listed(&text).into());
    window.on_add_words(move |said, written| {
        let Some(window) = weak.upgrade() else { return said };
        let written = if is_path(&written) { written.to_string() } else { written.replace("\\n", "\n") };
        let written: SharedString = shown(&written).into();
        let mut typed = dictionary::split(&said);
        if !written.is_empty() {
            typed = Vec::from_iter([typed.join(" ")].into_iter().filter(|said| !said.is_empty()));
        }
        if typed.is_empty() {
            return said; // the other field keeps its text too
        }
        // Replacements do not depend on the case, so a new one takes the place of the old one.
        let same = |row: &WordRow, said: &String| {
            row.said == said || !written.is_empty() && !row.written.is_empty() && sort_key(&row.said) == sort_key(said)
        };
        let place = |said: &String| words.iter().position(|row| same(&row, said));
        for said in &typed {
            let row = WordRow { said: said.into(), written: written.clone() };
            if let Some(place) = place(said) {
                if !written.is_empty() {
                    words.set_row_data(place, row);
                }
            } else if words.row_count() < MAX_WORDS && !dictionary::is_too_long(said) {
                let before = words.iter().take_while(|other| sort_key(&other.said) <= sort_key(said)).count();
                words.insert(before, row);
            }
        }
        window.invoke_settings_changed();
        // The settings may have been read only now, and then the list is that of the file.
        if let Some(row) = typed.iter().rev().find_map(place) {
            window.invoke_show_word(row as i32);
        }
        let is_there = |said: &String| {
            place(said).and_then(|row| words.row_data(row)).is_some_and(|row| written.is_empty() || row.written == written)
        };
        typed.retain(|said| !is_there(said));
        typed.join(", ").into()
    });
    let (weak, words) = (window.as_weak(), store.words.clone());
    window.on_delete_word(move |row| {
        if let (true, Some(window)) = ((row as usize) < words.row_count(), weak.upgrade()) {
            words.remove(row as usize);
            window.invoke_settings_changed();
        }
    });
}

/// The code of the language in the list, which need not be in use.
fn picked(window: &SettingsWindow) -> &'static str {
    models::LANGUAGES[window.get_speech_language() as usize].0
}

/// Shows the language in use and what is on the disk. During a download the list stays on the language of the download.
fn show_speech(window: &SettingsWindow, store: &Store) {
    if !window.get_downloading() {
        let speech = Speech::chosen(&store.current.lock().unwrap());
        window.set_speech_language(models::number(speech.language).unwrap_or(0) as i32);
        window.set_download_error("".into());
    }
    show_models(window, store);
}

/// The user has chosen a language in the menu of the tray icon.
fn use_speech(window: &SettingsWindow, store: &Store, code: SharedString) {
    store.picked_meanwhile.set(true);
    // The changed settings are those of the window, so it needs the others too.
    let mut damaged = SharedString::new();
    if !window.window().is_visible() {
        let unread = store.unread.get();
        refresh(window, store);
        if unread && !store.unread.get() {
            damaged = window.get_error(); // the change does not know about it
        }
    }
    window.set_speech_code(code);
    window.invoke_settings_changed();
    if window.get_error().is_empty() {
        window.set_error(damaged);
    }
    show_speech(window, store);
    if !window.get_error().is_empty() {
        let _ = present(window, store);
    }
}

/// The languages in the menu of the tray icon.
fn show_speech_languages(store: &Store) {
    fill_menu(store.current.clone(), store.speech_languages.clone());
}

fn fill_menu(current: Arc<Mutex<Settings>>, languages: Rc<VecModel<TrayLanguage>>) {
    // An open menu answers with the number of the item, which would then belong to another one.
    if is_menu_open() {
        return Timer::single_shot(Duration::from_millis(100), move || fill_menu(current, languages));
    }
    let speech = Speech::chosen(&current.lock().unwrap());
    let rows = models::installed_languages().map(|(code, name)| TrayLanguage {
        code: code.into(),
        name: name.into(),
        used: code == speech.language,
    });
    // All of them are new: a click has taken the mark from its item for good.
    languages.set_vec(rows.collect::<Vec<_>>());
}

fn is_menu_open() -> bool {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: the pointer is valid for the call.
    unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info) != 0 && info.flags & GUI_INMENUMODE != 0 }
}

fn show_models(window: &SettingsWindow, store: &Store) {
    show_missing(window, store);
    show_speech_languages(store);
    let speech = Speech::chosen(&store.current.lock().unwrap());
    let installed = models::installed();
    let rows = installed.iter().map(|&model| {
        let names: Vec<_> = model.languages.iter().filter_map(|code| models::name(code)).collect();
        let now = models::name(speech.language).filter(|_| model == speech.model);
        let (before, after) = match names.iter().position(|&name| Some(name) == now) {
            Some(place) => (&names[..place], &names[place + 1..]),
            None => (&names[..], &[][..]),
        };
        ModelRow {
            name: names.join(", ").into(),
            before: format!("{}{}", before.join(", "), if now.is_some() && !before.is_empty() { ", " } else { "" }).into(),
            now: now.unwrap_or_default().into(),
            after: after.iter().map(|name| format!(", {name}")).collect::<String>().into(),
            megabytes: model.megabytes() as i32,
            r#use: if store.updating.get() == Some(model) {
                ModelUse::Updating
            } else if model == speech.model {
                ModelUse::InUse
            } else {
                ModelUse::Idle
            },
        }
    });
    store.models.set_vec(rows.collect::<Vec<_>>());
    store.installed.replace(installed);
}

/// Whether the language in the list has to be downloaded.
fn show_missing(window: &SettingsWindow, store: &Store) {
    let Some(model) = models::model_for(picked(window)) else { return };
    let is_missing = model.file(picked(window)).is_none();
    window.set_model_missing(is_missing);
    window.set_missing_updating(is_missing && store.updating.get() == Some(model));
    window.set_model_megabytes(model.megabytes() as i32);
    let speech = Speech::chosen(&store.current.lock().unwrap());
    let works = speech.file().is_some() && speech.language != picked(window);
    let now = models::name(speech.language).filter(|_| works);
    window.set_speech_now(now.unwrap_or_default().into());
}

/// The list of microphones, with the chosen one even if it is not connected.
fn show_microphones(window: &SettingsWindow, store: &Store) {
    let devices = Devices::now();
    let chosen = store.current.lock().unwrap().microphone.clone();
    let default = match &devices {
        Some(Devices { default: Some(device), .. }) => texts::default_microphone(&device.name),
        Some(_) => texts::mic_error(MicError::Missing),
        None => texts::unknown_microphone().to_owned(),
    };
    let is_known = devices.is_some();
    let place = devices.as_ref().zip(chosen.as_ref()).and_then(|(devices, chosen)| devices.find(chosen));
    let all = devices.map(|devices| devices.all).unwrap_or_default();
    let mut names = vec![default];
    names.extend(all.iter().map(|device| device.name.clone()));
    let mut rows: Vec<_> = [None].into_iter().chain(all.into_iter().map(Some)).collect();
    let row = match (chosen, place) {
        (None, _) => 0,
        (Some(chosen), Some(place)) => {
            // It may be another device with the same name, which the user has not chosen.
            rows[place + 1] = Some(chosen);
            place + 1
        }
        (Some(chosen), None) => {
            names.push(if is_known { texts::not_connected(&chosen.name) } else { chosen.name.clone() });
            rows.push(Some(chosen));
            rows.len() - 1
        }
    };
    store.microphones.replace(rows);
    window.set_microphones(ModelRc::new(names.into_iter().map(SharedString::from).collect::<VecModel<_>>()));
    window.set_microphone(row as i32);
}

/// For Chinese characters in the settings window: in the texts, in the list of languages and in the names of programs.
fn use_chinese_font() {
    let mut fonts = shared_collection();
    if let Some(font) = fonts.family_id(language::CHINESE_FONT) {
        fonts.set_fallbacks(Script::from_bytes(*b"Hani"), [font].into_iter());
    }
}

/// Switches everything to this language, also in a window that is open.
fn speak(chosen: Option<&str>) {
    let language = language::find(chosen);
    language::select(language);
    // Fails only before the first window is created.
    let _ = slint::select_bundled_translation(LANGUAGES[language].code);
}

#[derive(Default)]
struct Store {
    /// Shared with the dictation, whose thread has the keyboard hook: lock it only for a moment.
    current: Arc<Mutex<Settings>>,
    /// There is a file, but it could not be read. `current` is not what the user has chosen.
    unread: Cell<bool>,
    /// The user has changed something, and it could not be written to the file.
    unsaved: Cell<bool>,
    /// The programs and sites in the settings window.
    rows: Rc<VecModel<AppRow>>,
    /// The user's own words in the settings window.
    words: Rc<VecModel<WordRow>>,
    /// The downloaded speech models: in the settings window, and themselves.
    models: Rc<VecModel<ModelRow>>,
    installed: RefCell<Vec<&'static models::Model>>,
    /// In the order of the list in the settings window.
    microphones: RefCell<Vec<Option<Device>>>,
    /// The languages of these models in the menu of the tray icon.
    speech_languages: Rc<VecModel<TrayLanguage>>,
    /// The user has chosen a language in the menu of the tray icon since the last download began.
    picked_meanwhile: Cell<bool>,
    /// Set to stop the last download.
    cancelled: RefCell<Arc<AtomicBool>>,
    /// The model of another version of the program that is being replaced.
    updating: Cell<Option<&'static models::Model>>,
    /// The one without which nothing can be dictated.
    model_needed: Cell<Option<&'static models::Model>>,
    /// The program has run long enough: the version before it does not come back any more.
    is_settled: Cell<bool>,
    /// The icons of the settings window, small and big.
    icons: Cell<[HICON; 2]>,
}

impl Store {
    fn load(&self) -> Result<(), LoadError> {
        let loaded = Settings::load(&settings::path());
        self.unread.set(matches!(loaded, Err(LoadError::Read(_))));
        *self.current.lock().unwrap() = loaded?;
        Ok(())
    }

    /// As the user wants it. Not while the settings could not be read.
    fn updates_itself(&self) -> bool {
        !self.unread.get() && self.current.lock().unwrap().auto_update
    }

    /// The new settings work from now on, even if they cannot be saved: the window must not show anything else.
    fn change(&self, new: Settings) -> std::io::Result<()> {
        {
            let mut current = self.current.lock().unwrap();
            if *current == new && !self.unsaved.get() {
                return Ok(()); // the same item of the list was chosen again
            }
            *current = new;
        }
        self.unsaved.set(true);
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        let settings = self.current.lock().unwrap().clone();
        settings.save(&settings::path())?;
        self.unsaved.set(false);
        Ok(())
    }

    /// Adds a program or a site to the settings and to the window, which may be open. Returns the number of the new row.
    fn remember(&self, name: &str) -> Option<usize> {
        let app = {
            let mut current = self.current.lock().unwrap();
            if current.app(name).is_some() {
                return None; // two dictations in a row
            }
            let app = current.new_profile(name);
            current.apps.push(app.clone());
            app
        };
        let place = self.rows.iter().take_while(|row| sort_key(&row.name) <= sort_key(name)).count();
        self.rows.insert(place, row(&app));
        // If this fails, the program stays in the list until the exit, and the next dictation adds it again.
        let _ = Settings::add_app(&settings::path(), &app);
        Some(place)
    }
}

/// The rows are in alphabetical order.
fn sort_key(name: &str) -> String {
    name.to_lowercase()
}

fn row(app: &AppProfile) -> AppRow {
    AppRow { name: (&app.name).into(), site: app.browser().is_some(), input: app.input, enter: app.enter }
}

/// The library that makes the windows asks Windows for raw input, although nothing here needs it. While a window of such a
/// program is active, Windows does not call its keyboard hook, so nobody could dictate into the settings window.
fn stop_raw_input() {
    const GENERIC: u16 = 1; // the usage page
    let device = |usage| RAWINPUTDEVICE {
        usUsagePage: GENERIC,
        usUsage: usage,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: ptr::null_mut(),
    };
    let (mouse, keyboard) = (2, 6);
    let devices = [device(mouse), device(keyboard)];
    // SAFETY: the pointer comes with its length.
    unsafe { RegisterRawInputDevices(devices.as_ptr(), devices.len() as u32, size_of::<RAWINPUTDEVICE>() as u32) };
}

/// Shows the settings as they are now, or brings the window to the front if it is already open.
fn open(window: &SettingsWindow, store: &Store) -> Result<(), slint::PlatformError> {
    if !window.window().is_visible() {
        refresh(window, store);
    }
    present(window, store)
}

/// The same without reading the settings again.
fn present(window: &SettingsWindow, store: &Store) -> Result<(), slint::PlatformError> {
    if window.window().is_visible() {
        raise(window);
        return Ok(());
    }
    window.set_tab(0);
    let autostart = autostart::is_on();
    window.set_autostart_available(autostart.is_ok());
    window.set_autostart(autostart.unwrap_or(false));
    window.set_autostart_error("".into());
    window.set_licenses_error("".into());
    if matches!(window.get_update_state(), UpdateState::Idle | UpdateState::Latest) {
        window.set_update_state(UpdateState::Idle); // it was long ago
        window.set_update_error("".into());
    }
    window.show()?;
    set_icons(window, &store.icons);
    // It may have been minimized when it was closed.
    raise(window);
    Ok(())
}

/// Fills the window that is not open with the settings as they are now.
fn refresh(window: &SettingsWindow, store: &Store) {
    // Another program may have been using the file the last time.
    let error = if store.unsaved.get() {
        store.save().err().map(|e| texts::save_error(&e))
    } else if store.unread.get() {
        store.load().err().map(|e| texts::settings_error(&e))
    } else {
        None
    };
    window.set_error(error.unwrap_or_default().into());
    show(window, store);
}

fn show(window: &SettingsWindow, store: &Store) {
    let settings = store.current.lock().unwrap().clone();
    speak(settings.language.as_deref());
    window.set_language(language::current() as i32);
    window.set_speech_code(settings.speech_language.unwrap_or_default().into());
    show_speech(window, store);
    show_microphones(window, store);
    window.set_enter_mode(ENTER_MODES.iter().position(|&mode| mode == settings.enter).unwrap_or(0) as i32);
    window.set_sites(settings.sites);
    window.set_auto_update(settings.auto_update);
    let words = settings.words.iter().map(|word| WordRow { said: word.into(), written: "".into() });
    let replaced = settings
        .replacements
        .iter()
        .map(|replacement| WordRow { said: (&replacement.said).into(), written: shown(&replacement.written).into() });
    let mut words: Vec<_> = words.chain(replaced).collect();
    words.sort_by_key(|word| sort_key(&word.said));
    store.words.set_vec(words);
    let mut apps: Vec<_> = settings.apps.iter().map(row).collect();
    apps.sort_by_key(|app| sort_key(&app.name));
    store.rows.set_vec(apps);
    window.set_selected_app(-1);
}

/// The user has changed something in the window. Returns what to tell the user, if anything.
fn change(window: &SettingsWindow, store: &Store) -> String {
    let new = chosen(window, store);
    speak(new.language.as_deref());
    let mut message = String::new();
    // Until the file is read, the window shows the defaults, which must not replace the real settings.
    if store.unread.get() {
        match store.load() {
            Ok(()) => {
                show(window, store);
                return texts::settings_read().to_owned();
            }
            Err(LoadError::Read(e)) => {
                *store.current.lock().unwrap() = new;
                return texts::unread_error(&e);
            }
            Err(e) => message = texts::settings_error(&e), // it was set aside, nothing to lose any more
        }
    }
    store.change(new).map_or_else(|e| texts::save_error(&e), |()| message)
}

/// The settings as the window shows them.
fn chosen(window: &SettingsWindow, store: &Store) -> Settings {
    let language = window.get_language() as usize;
    let microphone = store.microphones.borrow().get(window.get_microphone() as usize).cloned();
    Settings {
        microphone: microphone.unwrap_or_else(|| store.current.lock().unwrap().microphone.clone()),
        // As long as the user leaves the language of Windows, it stays that way, whatever Windows changes to.
        language: if language == language::current() {
            store.current.lock().unwrap().language.clone()
        } else {
            LANGUAGES.get(language).map(|language| language.code.to_owned())
        },
        words: store.words.iter().filter(|row| row.written.is_empty()).map(|row| row.said.into()).collect(),
        replacements: store
            .words
            .iter()
            .filter(|row| !row.written.is_empty())
            .map(|row| Replacement { said: row.said.into(), written: row.written.replace(LINE_BREAK, "\n") })
            .collect(),
        speech_language: Some(window.get_speech_code().into()).filter(|code: &String| !code.is_empty()),
        enter: ENTER_MODES.get(window.get_enter_mode() as usize).copied().unwrap_or_default(),
        sites: window.get_sites(),
        auto_update: window.get_auto_update(),
        apps: store
            .rows
            .iter()
            .map(|row| AppProfile { name: row.name.into(), input: row.input, enter: row.enter })
            .collect(),
    }
}

/// In the size for the scale of the primary monitor, where the tray is. With red bars while the user is recorded.
fn tray_picture(recording: bool) -> Image {
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: the pointers are valid for the call.
    let size = unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y); // GetDpiForSystem does not follow changes
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    };
    let (side, pixels) = icon::picture(size as u32, recording);
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&pixels, side, side))
}

fn handle(window: &SettingsWindow) -> Option<HWND> {
    match window.window().window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

/// Slint would give the window one picture for both sizes, and Windows shrinks it without smoothing.
fn set_icons(window: &SettingsWindow, icons: &Cell<[HICON; 2]>) {
    let Some(window) = handle(window) else { return };
    // SAFETY: plain calls on our own window. The old icons are destroyed when no window has them any more.
    unsafe {
        let dpi = GetDpiForWindow(window);
        let new = [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)].map(|(kind, size)| {
            let side = GetSystemMetricsForDpi(size, dpi);
            // `build.rs` puts the icon into the program under the number 1.
            let icon = LoadImageW(GetModuleHandleW(ptr::null()), 1 as _, IMAGE_ICON, side, side, LR_DEFAULTCOLOR);
            SendMessageW(window, WM_SETICON, kind as usize, icon as isize);
            icon
        });
        for old in icons.replace(new) {
            DestroyIcon(old); // does nothing the first time
        }
    }
}

fn raise(window: &SettingsWindow) {
    if let Some(window) = handle(window) {
        // SAFETY: plain calls on our own window.
        unsafe {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
    }
}

fn warn(text: &str) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (text, title) = (wide(text), wide(texts::APP_NAME));
    // SAFETY: both strings are null-terminated.
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING) };
}
