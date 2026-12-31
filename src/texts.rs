//! Everything the program says outside the settings window and the tray menu. All texts are English here and inside `tr`,
//! which finds the translation in `lang/`.

use std::fmt::Display;
use std::io::ErrorKind;

use crate::asr::LoadError;
use crate::download;
use crate::language::tr;
use crate::microphone::MicError;
use crate::settings;
use crate::target::Obstacle;
use crate::update::Failure;

/// The same in every language.
pub const APP_NAME: &str = "Capscribe";

/// Puts the value into the place marked with `{}`.
fn with(text: &str, value: impl Display) -> String {
    text.replacen("{}", &value.to_string(), 1)
}

macro_rules! texts {
    ($($(#[$doc:meta])* $name:ident = $text:expr;)*) => {
        $($(#[$doc])* pub fn $name() -> &'static str {
            $text
        })*
    };
}

texts! {
    already_running = tr("Capscribe is already running. Its icon is in the system tray.");
    old_version_running =
        tr("The original program “Диктатор” is running. Both programs use Caps Lock. Quit “Диктатор” from its system tray menu first.");
    with_enter = tr("+ Enter");
    no_input = tr("No typing");
    checking_site = tr("Identifying site");
    cancelled = tr("Canceled");
    recognizing = tr("Recognizing…");
    still_recognizing = tr("Wait for speech recognition to finish");
    nothing_recognized = tr("No speech recognized");
    window_changed = tr("Window changed");
    /// In the list of microphones, when Windows does not tell which one it is.
    unknown_microphone = tr("Default");
    nothing_to_copy = tr("No text yet");
    copied = tr("Copied");
    /// Another program was using the file until now.
    settings_read =
        tr("Capscribe can now read the settings file. Your last change was not applied. Please make that change again.");
}

/// For the overlay: the news and an explanation.
fn explained(news: &str, more: &str) -> String {
    format!("{news}\n{more}")
}

/// `language`: the name of the language of the dictation.
pub fn ready(language: &str) -> String {
    explained(tr("Capscribe is ready"), &with(tr("{} · hold Caps Lock and speak"), language))
}

fn can_be_copied(news: &str) -> String {
    explained(news, tr("You can copy the text from Capscribe’s system tray menu"))
}

pub fn not_inserted() -> String {
    can_be_copied(tr("The text was not typed"))
}

pub fn kept() -> String {
    can_be_copied(tr("Typing is off"))
}

pub fn site_unknown() -> String {
    can_be_copied(tr("Could not identify the site"))
}

pub fn maybe_inserted() -> String {
    explained(tr("The program is not responding"), tr("Check whether the text has appeared"))
}

pub fn clipboard_busy() -> String {
    explained(tr("The clipboard is busy"), tr("Try again"))
}

pub fn start_error(e: &std::io::Error) -> String {
    with(tr("Could not set up Caps Lock for dictation: {}"), e)
}

pub fn settings_error(e: &settings::LoadError) -> String {
    match e {
        settings::LoadError::Read(e) => {
            with(tr("Capscribe could not read your settings and is using the defaults. Error: {}"), e)
        }
        settings::LoadError::Damaged(kept) => with(
            tr("The settings file is damaged. Capscribe is using the default settings. The original file was saved here: {}"),
            kept.display(),
        ),
    }
}

pub fn unread_error(e: &std::io::Error) -> String {
    with(tr("Capscribe cannot read the settings file. Changes will last only until you quit the program. Error: {}"), e)
}

pub fn save_error(e: &std::io::Error) -> String {
    with(tr("Capscribe could not save your settings. They will stay in effect until you quit the program. Error: {}"), e)
}

/// In the list of microphones.
pub fn default_microphone(name: &str) -> String {
    with(tr("Default: {}"), name)
}

pub fn not_connected(name: &str) -> String {
    with(tr("{} (not connected)"), name)
}

/// What has to happen before the text can be typed.
pub(crate) fn obstacle(obstacle: Obstacle) -> &'static str {
    match obstacle {
        Obstacle::Shift => tr("Release Shift to type the text"),
        Obstacle::Alt => tr("Release Alt to type the text"),
        Obstacle::Ctrl => tr("Release Ctrl to type the text"),
        Obstacle::Win => tr("Release Win to type the text"),
        Obstacle::Menu => tr("Close the menu to type the text"),
        Obstacle::Focus => tr("No active text field"),
    }
}

pub fn load_error(e: &LoadError) -> String {
    match e {
        LoadError::Read(e) if e.kind() == ErrorKind::NotFound => {
            explained(tr("There is no speech model"), tr("Download it in the settings"))
        }
        LoadError::Read(e) => explained(tr("Could not read the speech model"), &e.to_string()),
        LoadError::Format(_) => explained(tr("The speech model is damaged"), tr("Download it again in the settings")),
        LoadError::Outdated => {
            explained(tr("Downloading a new speech model"), tr("You can dictate again when the download finishes"))
        }
        LoadError::Language(lang) => with(tr("The speech model does not support the language “{}”"), lang),
    }
}

/// Nobody has to be told that the user has cancelled it.
pub fn download_error(e: &download::Error) -> String {
    match e {
        download::Error::Network(e) => {
            let code = e.raw_os_error().unwrap_or_default();
            with(tr("Could not communicate with the server. Check your internet connection. Error code: {}"), code)
        }
        download::Error::Status(code) => with(tr("The server did not return the file. HTTP status code: {}"), code),
        download::Error::Damaged => tr("The downloaded file is damaged. Try again").to_owned(),
        download::Error::Save(e) => with(tr("Could not save the file: {}"), e),
        download::Error::Cancelled => String::new(),
    }
}

/// Of the search for a newer version.
pub fn check_error(e: &download::Error) -> String {
    match e {
        download::Error::Network(_) => download_error(e),
        download::Error::Status(code) => with(tr("Could not check for updates. HTTP status code: {}"), code),
        _ => tr("Could not check for updates").to_owned(),
    }
}

pub fn replace_error(e: &std::io::Error) -> String {
    with(tr("Could not install the update. Download the new version from the project page. Error: {}"), e)
}

pub fn update_failed(failure: &Failure) -> String {
    match failure {
        Failure::TakenBack(e) => {
            with(tr("The new version failed to start correctly. The previous version has been restored. Error: {}"), e)
        }
        Failure::NotReplaced(e) | Failure::Lost(e) => replace_error(e),
    }
}

pub fn delete_error(e: &std::io::Error) -> String {
    with(tr("Could not delete the file: {}"), e)
}

pub fn mic_error(e: MicError) -> String {
    match e {
        MicError::Missing => tr("No microphone found").to_owned(),
        MicError::Failed(code) => explained(tr("The microphone is not available"), &with(tr("WinMM code {}"), code)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::language::LANGUAGES;

    /// What stands in quotes after each `tr(`.
    fn originals(code: &'static str) -> impl Iterator<Item = &'static str> {
        code.split("tr(").skip(1).filter_map(|rest| rest.trim_start().strip_prefix('"')?.split('"').next())
    }

    /// Without a translation the English text is shown, and nobody would notice.
    #[test]
    fn everything_is_translated() {
        let code = include_str!("texts.rs").split("#[cfg(test)]").next().unwrap();
        let used: BTreeSet<_> = originals(code).chain(originals(include_str!("../ui/app.slint"))).collect();
        assert!(LANGUAGES.len() > 1);
        for language in &LANGUAGES[1..] {
            let translated: BTreeSet<_> = language.texts.iter().map(|(original, _)| *original).collect();
            let missing: Vec<_> = used.difference(&translated).collect();
            let unused: Vec<_> = translated.difference(&used).collect();
            assert!(missing.is_empty() && unused.is_empty(), "{}: missing {missing:#?}, unused {unused:#?}", language.code);
            for (original, translation) in language.texts {
                assert_eq!(original.matches("{}").count(), translation.matches("{}").count(), "{translation}");
            }
        }
    }
}
