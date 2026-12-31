//! The speech models of tinyasr: which there are, and where the downloaded ones live.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::download::{self, Error, Expected, Server};
use crate::language;
use crate::settings::{self, Settings};

/// The files must fit the recognizer, so they come from the same revision as `third_party/tinyasr`.
const SERVER: Server = Server { name: "raw.githubusercontent.com", port: 443, https: true };
const FOLDER: &str = "/kxs1024/tinyasr/c2e03f26442ab2e4b9e14c3919a85eede2f86d84/models";

#[derive(PartialEq, Eq)]
pub struct Model {
    id: &'static str,
    /// Of the file, in bytes.
    size: usize,
    /// SHA-256 of the file.
    hash: &'static str,
    /// Codes of [`LANGUAGES`]. The file may know more: dialects, and languages that another model knows better.
    pub languages: &'static [&'static str],
}

const fn model(id: &'static str, size: usize, hash: &'static str, languages: &'static [&'static str]) -> Model {
    Model { id, size, hash, languages }
}

/// If several know a language, the best one comes first.
#[rustfmt::skip]
pub static MODELS: &[Model] = &[
    model("en-ru-uk", 33400935, "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53", &["en", "ru", "uk"]),
    model("en-es-it-pt", 32201841, "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20", &["en", "es", "it", "pt"]),
    model("am", 36730123, "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827", &["am"]),
    model("ar", 31288207, "5fe1ead077de58c3ad899b9ca8f25bf64797872ca8f8a380d41a8ed927e8cbb4", &["ar"]),
    model("be", 36771925, "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744", &["be"]),
    model("bg-sr-hr-bs-sl-mk", 36792926, "633afa5ce0d5f8395bf340c40d74135e8c688e9039d7a29b2f3793ceb1fe55a9", &["bg", "sr", "sr_latn", "hr", "bs", "sl", "mk"]),
    model("bn", 35834382, "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791", &["bn"]),
    model("el", 35845004, "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361", &["el"]),
    model("en-km", 30127841, "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590", &["km"]),
    model("fa", 35815700, "aaec798b1752cac92070a21f76ade1eb5773d118990345006f92891978a81514", &["fa"]),
    model("fr-de", 32274593, "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226", &["fr", "de"]),
    model("gu-bn-pa-si-or-as", 38290793, "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d", &["gu", "pa", "si", "or", "as"]),
    model("he", 37799563, "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365", &["he"]),
    model("hi-mr-ur", 31845599, "5f537351717b1770462a9d5b5c073e02a8f861b7610afcf517f7b7127cff3840", &["hi", "mr", "ur"]),
    model("hu-fi-et", 37774766, "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353", &["hu", "fi", "et"]),
    model("id-ms", 31307751, "6182c427226c7ac59e92690fb86cde8414eba8ecb41af1d048bfb19d0e552756", &["id", "ms"]),
    model("ja", 38764152, "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7", &["ja"]),
    model("ka-hy", 36813389, "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b", &["ka", "hy"]),
    model("kk-ky", 37766871, "8cebf29c2f128fbbeed46a93681f47303dc80d0418a723671ba56fe2c2da1f06", &["kk", "ky"]),
    model("ko", 37771646, "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0", &["ko"]),
    model("ku", 36787172, "9036cad19914bbdef6e57e75632c397bfea8a38fa2c247ac07098deb73e4b04a", &["ku-Kurmanji", "ku-Sorani"]),
    model("lt-lv", 36807639, "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991", &["lt", "lv"]),
    model("mn", 36715471, "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295", &["mn"]),
    model("my", 35838550, "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce", &["my"]),
    model("nl-sv-no-da-is-af", 38278216, "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234", &["nl", "sv", "no-Bokmål", "no-Nynorsk", "da", "is", "af"]),
    model("pl-cs-sk", 31813790, "571550b959e5214de3d8426db75cf108eda63bb532795200c32f0838fbb91849", &["pl", "cs", "sk"]),
    model("ro-sq", 36809390, "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91", &["ro", "sq"]),
    model("ta-te-kn-ml", 38749394, "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853", &["ta", "te", "kn", "ml"]),
    model("tg", 36742404, "33eaf337b15c98673606e8865be06aa5847c329aed16fd623ac80cdf46592785", &["tg"]),
    model("th-lo", 36804890, "eb8454822468b5d6b84846cd51ad92b1714278d435cefb818f8b43de68916e5c", &["th", "lo"]),
    model("tk", 36778359, "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967", &["tk"]),
    model("tr-az", 31313514, "84120b4649fa4d0d44888ef149d03cac9e4cdfd895d3dd17739f07cc63c85f67", &["tr", "az"]),
    model("tt-ba", 37754690, "ef115fb5378a2dfed47504c39383fb64a57561fdc417044e1732a2959b7feb7c", &["tt", "ba"]),
    model("uz", 34192850, "525696fb30a35ca5adb5615faec55553f451b9c2aa5401b33fa15bec2ae833b6", &["uz-Latn", "uz-Cyrl"]),
    model("vi", 36794081, "3181dd5e2382c447fb09e204b90dd43f5cf93d44dab32ee20bb2b162cee139bb", &["vi"]),
    model("yue", 39728127, "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e", &["yue"]),
    model("zh", 37248441, "5c381dab6ed388ac485c957835e3fe0d67edaebf00c98163b0666dabab478eea", &["zh-Hans", "zh-Hant"]),
];

/// Models with another name in earlier versions of the program: the name then, and the model that knows its languages now.
/// If they are divided among several, each has its own line.
const RENAMED: &[(&str, &str)] = &[];

/// What can be dictated: the codes, as in the models, and the names in the languages themselves. In the order of the
/// list in the settings window: by script, then by alphabet.
#[rustfmt::skip]
pub static LANGUAGES: &[(&str, &str)] = &[
    ("af", "Afrikaans"),
    ("az", "Azərbaycanca"),
    ("id", "Bahasa Indonesia"),
    ("ms", "Bahasa Melayu"),
    ("bs", "Bosanski"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("et", "Eesti"),
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("hr", "Hrvatski"),
    ("is", "Íslenska"),
    ("it", "Italiano"),
    ("ku-Kurmanji", "Kurdî (Kurmancî)"),
    ("lv", "Latviešu"),
    ("lt", "Lietuvių"),
    ("hu", "Magyar"),
    ("nl", "Nederlands"),
    ("no-Bokmål", "Norsk bokmål"),
    ("no-Nynorsk", "Norsk nynorsk"),
    ("uz-Latn", "Oʻzbekcha"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ro", "Română"),
    ("sq", "Shqip"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sr_latn", "Srpski (latinica)"),
    ("fi", "Suomi"),
    ("sv", "Svenska"),
    ("vi", "Tiếng Việt"),
    ("tr", "Türkçe"),
    ("tk", "Türkmençe"),
    ("el", "Ελληνικά"),
    ("ba", "Башҡортса"),
    ("be", "Беларуская"),
    ("bg", "Български"),
    ("kk", "Қазақша"),
    ("ky", "Кыргызча"),
    ("mk", "Македонски"),
    ("mn", "Монгол"),
    ("ru", "Русский"),
    ("sr", "Српски (ћирилица)"),
    ("tt", "Татарча"),
    ("tg", "Тоҷикӣ"),
    ("uk", "Українська"),
    ("uz-Cyrl", "Ўзбекча"),
    ("hy", "Հայերեն"),
    ("ka", "ქართული"),
    ("he", "עברית"),
    ("ar", "العربية"),
    ("fa", "فارسی"),
    ("ur", "اردو"),
    ("ku-Sorani", "کوردی (سۆرانی)\u{200F}"), // the mark keeps the bracket in its place in a text from left to right
    ("am", "አማርኛ"),
    ("hi", "हिन्दी"),
    ("mr", "मराठी"),
    ("bn", "বাংলা"),
    ("as", "অসমীয়া"),
    ("pa", "ਪੰਜਾਬੀ"),
    ("gu", "ગુજરાતી"),
    ("or", "ଓଡ଼ିଆ"),
    ("ta", "தமிழ்"),
    ("te", "తెలుగు"),
    ("kn", "ಕನ್ನಡ"),
    ("ml", "മലയാളം"),
    ("si", "සිංහල"),
    ("th", "ไทย"),
    ("lo", "ລາວ"),
    ("my", "မြန်မာ"),
    ("km", "ខ្មែរ"),
    ("ko", "한국어"),
    ("ja", "日本語"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
    ("yue", "粵語"),
];

const EXTENSION: &str = ".tzf.gz";

/// Files that cannot be loaded, but are still there: not at all, or only for this language.
static USELESS: Mutex<Vec<(PathBuf, Option<&str>)>> = Mutex::new(Vec::new());

/// What [`Model::update`] has already done, well or not.
static TRIED: Mutex<Vec<&str>> = Mutex::new(Vec::new());

impl Model {
    /// Only complete files get this name. That of another version of the program has another hash in it.
    fn file_name(&self) -> String {
        format!("{}.{}{EXTENSION}", self.id, &self.hash[..8])
    }

    fn path(&self) -> PathBuf {
        directory().join(self.file_name())
    }

    /// Whether another version of the program has downloaded this file for the same languages.
    fn is_other_version(&self, name: &str) -> bool {
        let id = name.split('.').next().unwrap_or_default();
        name != self.file_name() && (id == self.id || RENAMED.contains(&(id, self.id)))
    }

    /// What to load for this language: the file of another version is good enough until the right one is there.
    pub fn file(&self, language: &str) -> Option<PathBuf> {
        self.file_among(&names(), language)
    }

    fn file_among(&self, names: &[String], language: &str) -> Option<PathBuf> {
        let right = names.iter().filter(|name| **name == self.file_name());
        let others = names.iter().filter(|name| self.is_other_version(name));
        let useless = USELESS.lock().unwrap();
        let is_useless =
            |file: &PathBuf| useless.iter().any(|(other, only)| other == file && only.is_none_or(|only| only == language));
        right.chain(others).map(|name| directory().join(name)).find(|file| !is_useless(file))
    }

    /// Whether the program still has to replace the file of another version, even if that cannot be loaded.
    pub fn is_outdated(&self) -> bool {
        self.is_outdated_among(&names())
    }

    fn is_outdated_among(&self, names: &[String]) -> bool {
        let is_tried = TRIED.lock().unwrap().contains(&self.id);
        !is_tried && !names.contains(&self.file_name()) && names.iter().any(|name| self.is_other_version(name))
    }

    /// In MB, as Explorer counts.
    pub fn megabytes(&self) -> usize {
        self.size.div_ceil(1024 * 1024)
    }

    /// Blocks until the file is there. `progress` gets the percentage and returns whether to go on.
    pub fn download(&self, mut progress: impl FnMut(usize) -> bool) -> Result<(), Error> {
        let path = format!("{FOLDER}/{}{EXTENSION}", self.id);
        let expected = Expected { size: self.size, hash: self.hash };
        let file = download::fetch(&SERVER, &path, &expected, |bytes| progress(bytes * 100 / self.size))?;
        self.install(&file).map_err(Error::Save)
    }

    /// The same without being asked. Only once, unless the connection fails: if the file cannot be saved or an antivirus
    /// takes it away, the program would download it again and again.
    pub fn update(&self, mut progress: impl FnMut(usize)) -> Result<(), Error> {
        let result = self.download(|percent| {
            progress(percent);
            true
        });
        if !matches!(result, Err(Error::Network(_))) {
            TRIED.lock().unwrap().push(self.id);
        }
        result
    }

    fn install(&self, content: &[u8]) -> io::Result<()> {
        fs::create_dir_all(directory())?;
        let new = directory().join(format!("{}.new", self.id));
        let written = fs::File::create(&new)
            .and_then(|mut file| {
                file.write_all(content)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&new, self.path()))
            .and_then(|()| fs::metadata(self.path()).map(drop)); // an antivirus may be fast
        if written.is_err() {
            let _ = fs::remove_file(&new); // the disk may be full
        } else {
            USELESS.lock().unwrap().retain(|(file, _)| *file != self.path());
        }
        written
    }

    /// Whether this file of the model is for this version of the program.
    pub(crate) fn is_right(&self, file: &Path) -> bool {
        file == self.path()
    }

    /// This file of the model cannot be loaded, or only not for this language.
    pub(crate) fn discard(&self, file: &Path, only: Option<&'static str>) {
        // Another version of the program may still need its own: it comes back if this one does not start.
        if !self.is_right(file) || remove(file).is_err() {
            USELESS.lock().unwrap().push((file.to_owned(), only));
        }
    }

    pub fn delete(&self) -> io::Result<()> {
        let names = names();
        let files = names.iter().filter(|name| **name == self.file_name() || self.is_other_version(name));
        files.map(|name| remove(&directory().join(name))).fold(Ok(()), io::Result::and)
    }
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Of the files with models.
fn names() -> Vec<String> {
    let files = fs::read_dir(directory()).into_iter().flatten().flatten();
    files.filter_map(|file| file.file_name().into_string().ok()).filter(|name| name.ends_with(EXTENSION)).collect()
}

/// The models that work, also those of another version.
pub fn installed() -> Vec<&'static Model> {
    let names = names();
    let works = |model: &&Model| model.languages.iter().any(|language| model.file_among(&names, language).is_some());
    MODELS.iter().filter(works).collect()
}

/// Codes and names of the languages that these models know.
pub fn installed_languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    let names = names();
    let is_there = move |code| {
        MODELS.iter().any(|model| model.languages.contains(&code) && model.file_among(&names, code).is_some())
    };
    LANGUAGES.iter().copied().filter(move |&(code, _)| is_there(code))
}

/// A model that has to be replaced with the one for this version, this one before all others.
pub fn outdated(first: &'static Model) -> Option<&'static Model> {
    let names = names();
    [first].into_iter().chain(MODELS).find(|model| model.is_outdated_among(&names))
}

/// Deletes the files of other versions that have been replaced.
pub fn delete_replaced() {
    for name in replaced(&names()) {
        let _ = remove(&directory().join(name)); // or the next time
    }
}

fn replaced(names: &[String]) -> Vec<&String> {
    let is_replaced = |name: &&String| {
        let mut models = MODELS.iter().filter(|model| model.is_other_version(name)).peekable();
        models.peek().is_some() && models.all(|model| names.contains(&model.file_name()))
    };
    names.iter().filter(is_replaced).collect()
}

fn directory() -> PathBuf {
    settings::directory().join("models")
}

/// The place of the language in [`LANGUAGES`].
pub fn number(language: &str) -> Option<usize> {
    LANGUAGES.iter().position(|(code, _)| *code == language)
}

/// The model for this language, rather one that need not be downloaded.
pub fn model_for(language: &str) -> Option<&'static Model> {
    let mut models = MODELS.iter().filter(|model| model.languages.contains(&language));
    let names = names();
    let mut all = models.clone();
    let outdated = models.clone().find(|model| model.is_outdated_among(&names));
    models.find(|model| model.file_among(&names, language).is_some()).or(outdated).or_else(|| all.next())
}

/// In the language itself.
pub fn name(language: &str) -> Option<&'static str> {
    number(language).map(|number| LANGUAGES[number].1)
}

/// What to load for the dictation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Speech {
    pub model: &'static Model,
    pub language: &'static str,
}

impl Speech {
    /// What to load, if it is there.
    pub fn file(&self) -> Option<PathBuf> {
        self.model.file(self.language)
    }

    /// The language the user has chosen. Until then that of Windows, but many have Windows in English and speak another
    /// language: it is among their keyboard layouts.
    pub fn chosen(settings: &Settings) -> Self {
        let chosen = settings.speech_language.as_deref().and_then(number).map(|number| LANGUAGES[number].0);
        let language = chosen.unwrap_or_else(|| guess(&language::of_windows(), &language::of_keyboard()));
        Self { model: model_for(language).expect("each language has a model"), language }
    }
}

fn guess(windows: &str, keyboard: &[String]) -> &'static str {
    let locales = std::iter::once(windows).chain(keyboard.iter().map(String::as_str));
    locales.filter_map(like).find(|&language| language != "en").unwrap_or("en")
}

/// The language for a locale of Windows like `ru-RU`.
fn like(locale: &str) -> Option<&'static str> {
    let language = locale.split('-').next()?;
    let code = match language {
        "nb" => "no-Bokmål",
        "nn" => "no-Nynorsk",
        "zh" if ["Hant", "TW", "HK", "MO"].iter().any(|part| locale.contains(part)) => "zh-Hant",
        "zh" => "zh-Hans",
        "sr" if locale.contains("Latn") => "sr_latn",
        "uz" if locale.contains("Cyrl") => "uz-Cyrl",
        "uz" => "uz-Latn",
        "ku" => "ku-Sorani", // the only one in Windows
        _ => language,
    };
    number(code).map(|number| LANGUAGES[number].0)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn tables_fit_together() {
        let known: BTreeSet<_> = LANGUAGES.iter().map(|(code, _)| *code).collect();
        let used: BTreeSet<_> = MODELS.iter().flat_map(|model| model.languages).copied().collect();
        assert_eq!(known, used);
        assert_eq!(known.len(), LANGUAGES.len());
        assert_eq!(MODELS.iter().map(|model| model.id).collect::<BTreeSet<_>>().len(), MODELS.len());
        assert!(MODELS.iter().all(|model| model.hash.len() == 64 && model.size > 1 << 20));
        let is_there = |id: &str| MODELS.iter().any(|model| model.id == id);
        assert!(RENAMED.iter().all(|(old, new)| !is_there(old) && is_there(new)));
    }

    #[test]
    fn tells_the_files_of_other_versions() {
        let (first, second) = (&MODELS[0], &MODELS[1]);
        let names = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        let (right, old) = (first.file_name(), "en-ru-uk.01234567.tzf.gz");
        assert_eq!(right, "en-ru-uk.5215d4e6.tzf.gz");
        assert_eq!(first.file_among(&names(&[]), "ru"), None);
        assert!(!first.is_outdated_among(&names(&[])));
        // There is only the old one.
        for old in [old, "en-ru-uk.tzf.gz"] {
            let names = names(&["ja.01234567.tzf.gz", old]);
            assert_eq!(first.file_among(&names, "ru"), Some(directory().join(old)));
            assert!(first.is_outdated_among(&names) && !second.is_outdated_among(&names));
            assert!(replaced(&names).is_empty());
        }
        // Both, and one that this version knows nothing about.
        let both = names(&[old, "xx.01234567.tzf.gz", &right]);
        assert_eq!(first.file_among(&both, "ru"), Some(first.path()));
        assert!(!first.is_outdated_among(&both));
        assert_eq!(replaced(&both), [old]);
    }

    #[test]
    fn an_old_file_that_cannot_be_loaded_is_still_to_be_replaced() {
        let model = MODELS.last().unwrap();
        let names = [format!("{}.01234567{EXTENSION}", model.id)];
        let [first, second] = model.languages else { panic!("it has two") };
        let file = model.file_among(&names, first).unwrap();
        // It does not know one of the languages yet.
        model.discard(&file, Some(second));
        assert_eq!(model.file_among(&names, second), None);
        assert_eq!(model.file_among(&names, first).as_ref(), Some(&file));
        model.discard(&file, None);
        assert_eq!(model.file_among(&names, first), None);
        assert!(model.is_outdated_among(&names));
        // Not again and again.
        TRIED.lock().unwrap().push(model.id);
        assert!(!model.is_outdated_among(&names));
    }

    #[test]
    fn guesses_the_language() {
        let layouts = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        assert_eq!(guess("ru-RU", &layouts(&["en-US", "ru-RU"])), "ru");
        assert_eq!(guess("en-US", &layouts(&["en-US", "ru-BY"])), "ru");
        assert_eq!(guess("de-AT", &layouts(&["ru-RU"])), "de");
        assert_eq!(guess("en-GB", &layouts(&["en-GB"])), "en");
        // No model for it.
        assert_eq!(guess("eu-ES", &layouts(&["en-US"])), "en");
        assert_eq!(like("zh-CN"), Some("zh-Hans"));
        assert_eq!(like("zh-TW"), Some("zh-Hant"));
        assert_eq!(like("nb-NO"), Some("no-Bokmål"));
        assert_eq!(like("sr-Latn-RS"), Some("sr_latn"));
    }

    #[test]
    fn follows_the_settings() {
        let speech = |code: &str| {
            Speech::chosen(&Settings { speech_language: Some(code.to_owned()), ..Default::default() })
        };
        assert_eq!(speech("fr").language, "fr");
        assert!(speech("fr").model.languages.contains(&"fr"));
        // One that only a newer version has.
        assert!(speech("xx") == Speech::chosen(&Settings::default()));
    }

    /// Gets 32 MB from the internet, but does not save them: `cargo test --release -- --ignored`.
    #[test]
    #[ignore = "needs the internet"]
    fn the_server_has_the_model() {
        let model = &MODELS[0];
        let expected = Expected { size: model.size, hash: model.hash };
        download::fetch(&SERVER, &format!("{FOLDER}/{}{EXTENSION}", model.id), &expected, |_| true).unwrap();
    }
}
