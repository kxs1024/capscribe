//! What the user chose in the settings window, kept in a JSON file.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::devices::Device;
use crate::dictionary::Entries;
use crate::replacements::Replacement;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnterMode {
    Always,
    /// As [`AppProfile::enter`] says.
    PerApp,
    /// Also stands for the modes of newer versions, so that they do not make the whole file unreadable.
    #[default]
    #[serde(other)]
    Never,
}

/// What to do in one program or on one site. It gets a profile after the first dictation there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppProfile {
    /// Name of the program file without the extension. For a site see [`site_profile`].
    pub name: String,
    /// Whether to type the text. If not, it can only be copied from the tray menu.
    #[serde(default = "yes")]
    pub input: bool,
    /// Whether to press Enter after the text. Only matters in the mode [`EnterMode::PerApp`].
    #[serde(default)]
    pub enter: bool,
}

/// A file name cannot have a slash, so a site is never taken for a program.
const SITE_SEPARATOR: &str = " / ";

/// Name of the profile for a site.
pub fn site_profile(browser: &str, domain: &str) -> String {
    format!("{browser}{SITE_SEPARATOR}{domain}")
}

fn yes() -> bool {
    true
}

impl AppProfile {
    /// The text is typed, but Enter may only be pressed once the user allows it.
    pub fn new(name: &str) -> Self {
        Self { name: name.to_owned(), input: true, enter: false }
    }

    /// The browser, if this is the profile of a site.
    pub fn browser(&self) -> Option<&str> {
        self.name.split_once(SITE_SEPARATOR).map(|(browser, _)| browser)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The code of the language of the program. Until the user chooses one, it is that of Windows.
    pub language: Option<String>,
    /// The code of the language of the dictation. Without it see [`crate::models::Speech::chosen`].
    pub speech_language: Option<String>,
    /// Without it, or while it is not connected, the dictation uses the default one of Windows.
    pub microphone: Option<Device>,
    /// The user's own words, see [`crate::dictionary`].
    pub words: Vec<String>,
    /// What is written instead of the user's words, see [`crate::replacements`].
    pub replacements: Vec<Replacement>,
    /// Whether to press Enter after typing the text.
    pub enter: EnterMode,
    /// Whether each site in a browser has its own profile. Off by default: for this the browser has to describe its
    /// pages to other programs, which is extra work for it.
    pub sites: bool,
    /// Whether to look for a newer version once a day and to install it at the next start.
    pub auto_update: bool,
    pub apps: Vec<AppProfile>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            speech_language: None,
            microphone: None,
            words: Vec::new(),
            replacements: Vec::new(),
            enter: EnterMode::default(),
            sites: false,
            auto_update: true,
            apps: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    Read(io::Error),
    /// Not our JSON. The file was renamed to this, so that saving does not destroy it.
    Damaged(PathBuf),
}

impl Settings {
    /// Windows does not care about the case of file names.
    pub fn app(&self, name: &str) -> Option<&AppProfile> {
        let name = name.to_lowercase();
        self.apps.iter().find(|app| app.name.to_lowercase() == name)
    }

    pub fn entries(&self) -> Entries {
        let said = self.replacements.iter().map(|replacement| replacement.said.clone()).collect();
        Entries { words: self.words.clone(), said }
    }

    /// The profile for a program or a site that has none yet. Sites follow their browser, where typing may be off.
    pub fn new_profile(&self, name: &str) -> AppProfile {
        let mut profile = AppProfile::new(name);
        profile.input = profile.browser().is_none_or(|browser| self.types_into(browser));
        profile
    }

    pub fn types_into(&self, app: &str) -> bool {
        self.app(app).map_or_else(|| self.new_profile(app).input, |app| app.input)
    }

    /// Shift and Ctrl held together with Caps Lock overrule the mode for one dictation. Shift is the safer one, so it
    /// wins: Enter can send a message or run a command.
    pub fn presses_enter(&self, app: &str, shift: bool, ctrl: bool) -> bool {
        let by_mode = match self.enter {
            EnterMode::Always => true,
            EnterMode::PerApp => self.app(app).is_some_and(|app| app.enter),
            EnterMode::Never => false,
        };
        self.types_into(app) && !shift && (ctrl || by_mode)
    }

    /// The defaults if there is no file yet.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        let json = match read(path) {
            Ok(json) => json,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(LoadError::Read(e)),
        };
        serde_json::from_slice(&json).map_err(|_| {
            match Self::set_aside(path) {
                Ok(kept) => LoadError::Damaged(kept),
                Err(e) => LoadError::Read(e),
            }
        })
    }

    /// Only looks into the file and never sets it aside: another copy of the program may be using it.
    pub fn language_in(path: &Path) -> Option<String> {
        serde_json::from_slice::<Self>(&read(path).ok()?).ok()?.language
    }

    /// Renames a file that could not be used, so that saving does not destroy it. Returns the new name.
    fn set_aside(path: &Path) -> io::Result<PathBuf> {
        let kept = path.with_extension("damaged.json");
        match fs::rename(path, &kept) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(kept),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        replace(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Adds one program to the file and leaves the rest of it alone. The user has not asked to save anything, and the
    /// file may be edited by hand by now or have something from a newer version.
    pub fn add_app(path: &Path, app: &AppProfile) -> io::Result<()> {
        let mut file: Value = match read(path) {
            Ok(json) => serde_json::from_slice(&json)?,
            Err(e) if e.kind() == ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e),
        };
        // Settings that this version cannot read are not for it to change.
        if !file.is_object() {
            return Err(ErrorKind::InvalidData.into()); // a list would pass for a structure
        }
        if Self::deserialize(&file)?.app(&app.name).is_some() {
            return Ok(());
        }
        let app = serde_json::to_value(app)?;
        match file.get_mut("apps").and_then(Value::as_array_mut) {
            Some(apps) => apps.push(app),
            None => file["apps"] = json!([app]),
        }
        replace(path, &serde_json::to_vec_pretty(&file)?)
    }
}

/// Without the mark that some editors put at the beginning of a file in UTF-8.
fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut content = fs::read(path)?;
    if content.starts_with(b"\xef\xbb\xbf") {
        content.drain(..3);
    }
    Ok(content)
}

/// Changes the file in one step: a crash leaves either the old or the new content.
pub fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let new = path.with_extension("new.json");
    let mut file = File::create(&new)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, path)
}

/// The folder for everything the program stores.
pub fn directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from).join("Capscribe")
}

/// Whether the folder was not there yet. Creates it, so the answer is yes only once.
pub fn is_first_start() -> bool {
    fs::create_dir(directory()).is_ok()
}

pub fn path() -> PathBuf {
    directory().join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for each test, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("capscribe-test-{}-{name}", std::process::id()));
            Self(folder)
        }

        fn file(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn decides_about_enter() {
        let mut settings = Settings::default();
        assert!(!settings.presses_enter("chat", false, false));
        assert!(settings.presses_enter("chat", false, true));
        assert!(!settings.presses_enter("chat", true, true));
        settings.enter = EnterMode::Always;
        assert!(settings.presses_enter("chat", false, false));
        assert!(!settings.presses_enter("chat", true, false));
    }

    #[test]
    fn follows_the_profile_of_the_app() {
        let mut settings = Settings {
            enter: EnterMode::PerApp,
            apps: vec![
                AppProfile { enter: true, ..AppProfile::new("Чат") },
                AppProfile { input: false, enter: true, ..AppProfile::new("Bank") },
                AppProfile::new("Code"),
            ],
            ..Default::default()
        };
        assert!(settings.presses_enter("чат", false, false));
        assert!(!settings.presses_enter("чат", true, false));
        assert!(!settings.presses_enter("code", false, false));
        assert!(settings.presses_enter("code", false, true));
        // No profile yet, or Windows does not tell the name.
        assert!(settings.types_into("other") && !settings.presses_enter("other", false, false));
        assert!(settings.types_into("") && !settings.presses_enter("", false, false));
        // Without the text there is no Enter in any mode.
        for enter in [EnterMode::PerApp, EnterMode::Always, EnterMode::Never] {
            settings.enter = enter;
            assert!(!settings.types_into("bank") && !settings.presses_enter("bank", false, true));
        }
    }

    #[test]
    fn a_new_site_follows_its_browser() {
        let mut settings = Settings {
            enter: EnterMode::PerApp,
            apps: vec![AppProfile { input: false, enter: true, ..AppProfile::new("Chrome") }],
            ..Default::default()
        };
        let site = site_profile("chrome", "example.org");
        assert!(!settings.types_into(&site) && !settings.new_profile(&site).input);
        settings.apps[0].input = true;
        assert_eq!(settings.new_profile(&site), AppProfile::new(&site));
        assert!(settings.types_into(&site) && !settings.presses_enter(&site, false, false));
        settings.apps.push(AppProfile { input: false, ..AppProfile::new(&site) });
        assert!(!settings.types_into(&site));
    }

    #[test]
    fn keeps_what_was_saved() {
        let folder = Folder::new("saved");
        assert_eq!(Settings::load(&folder.file()).unwrap(), Settings::default());
        for settings in [
            Settings {
                language: Some("ru".to_owned()),
                speech_language: Some("de".to_owned()),
                microphone: Some(Device { id: "{0}.{1}".to_owned(), name: "Микрофон".to_owned() }),
                words: vec!["бином Ньютона".to_owned()],
                replacements: vec![Replacement { said: "новая строка".to_owned(), written: "\n".to_owned() }],
                enter: EnterMode::Always,
                sites: true,
                auto_update: false,
                apps: Vec::new(),
            },
            Settings {
                language: None,
                speech_language: None,
                microphone: None,
                words: Vec::new(),
                replacements: Vec::new(),
                enter: EnterMode::PerApp,
                sites: false,
                auto_update: true,
                apps: vec![AppProfile { name: "Чат".to_owned(), input: false, enter: true }],
            },
        ] {
            settings.save(&folder.file()).unwrap();
            assert_eq!(Settings::load(&folder.file()).unwrap(), settings);
            assert_eq!(Settings::language_in(&folder.file()), settings.language);
        }
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
    }

    #[test]
    fn reads_files_of_other_versions() {
        let folder = Folder::new("versions");
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.file(), r#"{"enter": "always", "unknown": [1]}"#).unwrap();
        let expected = Settings { enter: EnterMode::Always, ..Default::default() };
        assert_eq!(Settings::load(&folder.file()).unwrap(), expected);
        fs::write(
            folder.file(),
            r#"{"language": "new", "enter": "some_new_mode", "apps": [{"name": "chat", "new": 1}]}"#,
        )
        .unwrap();
        let expected =
            Settings {
                language: Some("new".to_owned()),
                apps: vec![AppProfile::new("chat")],
                ..Default::default()
            };
        assert_eq!(Settings::load(&folder.file()).unwrap(), expected);
    }

    #[test]
    fn reads_a_file_with_a_mark_at_the_beginning() {
        let folder = Folder::new("mark");
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.file(), "\u{feff}{\"language\": \"ru\"}").unwrap();
        assert_eq!(Settings::language_in(&folder.file()).as_deref(), Some("ru"));
        Settings::add_app(&folder.file(), &AppProfile::new("Chat")).unwrap();
        fs::write(folder.file(), "\u{feff}{\"language\": \"ru\"}").unwrap();
        let expected = Settings { language: Some("ru".to_owned()), ..Default::default() };
        assert_eq!(Settings::load(&folder.file()).unwrap(), expected);
    }

    #[test]
    fn adds_an_app_and_leaves_the_rest_alone() {
        let folder = Folder::new("added");
        let app = AppProfile::new("Chat");
        Settings::add_app(&folder.file(), &app).unwrap();
        let expected = Settings { apps: vec![app.clone()], ..Default::default() };
        assert_eq!(Settings::load(&folder.file()).unwrap(), expected);

        let newer = r#"{"enter": "new_mode", "new": 1, "apps": [{"name": "Code", "input": false, "new": 2}]}"#;
        fs::write(folder.file(), newer).unwrap();
        Settings::add_app(&folder.file(), &app).unwrap();
        Settings::add_app(&folder.file(), &AppProfile::new("code")).unwrap();
        let file: Value = serde_json::from_slice(&fs::read(folder.file()).unwrap()).unwrap();
        let expected = json!({"enter": "new_mode", "new": 1, "apps": [
            {"name": "Code", "input": false, "new": 2},
            {"name": "Chat", "input": true, "enter": false},
        ]});
        assert_eq!(file, expected);

        for unusable in ["{", "[]", "1", r#"{"apps": 1}"#] {
            fs::write(folder.file(), unusable).unwrap();
            assert!(Settings::add_app(&folder.file(), &app).is_err(), "{unusable}");
            assert_eq!(fs::read(folder.file()).unwrap(), unusable.as_bytes());
        }
    }

    #[test]
    fn sets_a_damaged_file_aside() {
        let folder = Folder::new("damaged");
        fs::create_dir_all(&folder.0).unwrap();
        fs::write(folder.file(), "{").unwrap();
        assert_eq!(Settings::language_in(&folder.file()), None);
        let Err(LoadError::Damaged(kept)) = Settings::load(&folder.file()) else { panic!("must be damaged") };
        assert_eq!(fs::read(kept).unwrap(), b"{");
        assert_eq!(Settings::load(&folder.file()).unwrap(), Settings::default());
    }
}
