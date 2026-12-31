//! In which language the program talks to the user. Not the language of the dictation.
//!
//! The texts in the code are English. For another language copy a folder in `lang/`, name it with the code of the language
//! and translate the file in it, together with `Language` and `X-Language-Name` at its top. `build.rs` does the rest.

use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutList;

pub struct Language {
    /// Like `ru` or `pt-BR`: the name of its folder, also used in the settings file.
    pub code: &'static str,
    /// In the language itself.
    pub name: &'static str,
    /// The English texts with their translations, sorted.
    pub(crate) texts: &'static [(&'static str, &'static str)],
}

// `LANGUAGES`, English is the first.
include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// Its number in `LANGUAGES`. Both the settings window and the overlay, which has a thread of its own, need it.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The number of the language to use: the chosen one, or that of Windows, or English if there is no translation.
pub fn find(chosen: Option<&str>) -> usize {
    chosen.and_then(known).or_else(|| like(&of_windows())).unwrap_or(0)
}

fn known(code: &str) -> Option<usize> {
    LANGUAGES.iter().position(|language| language.code == code)
}

/// For Windows in the language of another country, like `ru-KZ`, the one without a country will do.
fn like(locale: &str) -> Option<usize> {
    known(locale).or_else(|| known(locale.split('-').next()?))
}

/// Like `ru-RU`.
pub(crate) fn of_windows() -> String {
    // SAFETY: a plain call.
    name(unsafe { GetUserDefaultUILanguage() })
}

/// The languages the user can type in, those of the keyboard layouts.
pub(crate) fn of_keyboard() -> Vec<String> {
    let mut layouts = [ptr::null_mut(); 32];
    // SAFETY: the buffer is as long as it says.
    let count = unsafe { GetKeyboardLayoutList(layouts.len() as i32, layouts.as_mut_ptr()) };
    // The lower half is the language, the upper half is the layout itself.
    layouts[..count as usize].iter().map(|&layout| name(layout as usize as u16)).collect()
}

fn name(language: u16) -> String {
    let mut name = [0; 85]; // LOCALE_NAME_MAX_LENGTH
    // SAFETY: the buffer is as long as it says.
    let length = unsafe { LCIDToLocaleName(language.into(), name.as_mut_ptr(), name.len() as i32, 0) };
    String::from_utf16_lossy(&name[..(length as usize).saturating_sub(1)]) // without the null
}

pub fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

/// Everything in [`crate::texts`] is in this language from now on.
pub fn select(number: usize) {
    CURRENT.store(number, Ordering::Relaxed);
}

/// Windows would take a Japanese font for the characters that Segoe UI does not have, and it lacks many Chinese ones.
pub const CHINESE_FONT: &str = "Microsoft YaHei UI";

/// The font for texts in the current language.
pub(crate) fn font() -> &'static str {
    if LANGUAGES[current()].code.starts_with("zh") { CHINESE_FONT } else { "Segoe UI" }
}

/// The text in the current language.
pub(crate) fn tr(english: &'static str) -> &'static str {
    let texts = LANGUAGES[current()].texts;
    texts.binary_search_by_key(&english, |(original, _)| *original).map_or(english, |found| texts[found].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_language() {
        let russian = known("ru").unwrap();
        assert_eq!(LANGUAGES[0].code, "en");
        assert_eq!(find(Some("ru")), russian);
        assert_eq!(find(Some("en")), 0);
        assert_eq!(like("ru-RU"), Some(russian));
        assert_eq!(like("en-GB"), Some(0));
        assert_eq!(like("xx-XX"), None);
        // One that only a newer version has.
        assert_eq!(find(Some("xx")), find(None));
        assert!(!of_windows().is_empty());
        assert!(!of_keyboard().is_empty() && of_keyboard().iter().all(|name| !name.is_empty()));
    }

    /// The search in them relies on it.
    #[test]
    fn texts_are_sorted() {
        assert!(LANGUAGES.iter().all(|language| language.texts.is_sorted()));
    }
}
