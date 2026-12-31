//! Speech recognition: a finished recording in, text out.

use std::fmt;
use std::io::{self, Read};
use std::path::Path;

use flate2::read::GzDecoder;
use tinyasr::{DEFAULT_BEAM, Files, Models, Transcription, Word};

use crate::dictionary::{Dictionary, Entries};
use crate::meter::Detector;
use crate::replacements::is_east_asian;

/// Recordings must have this sample rate (mono).
pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// More threads are hardly faster, even if the processor has more cores.
pub const DEFAULT_THREADS: usize = 4;

/// Tells speech from other sounds. Every language model needs it, so it is built in.
const VAD: &[u8] = include_bytes!("../assets/silero_vad.onnx.gz");

/// The interface picks its own text for each variant, in the user's language. `Display` is for logs and the console.
#[derive(Debug)]
pub enum LoadError {
    /// The file is missing or cannot be read.
    Read(io::Error),
    /// The file is incomplete or is not a speech model: downloading it again may help.
    Format(String),
    /// The model was not trained for this language.
    Language(String),
    /// The model is that of another version of the program and does not work with this one.
    Outdated,
}

impl LoadError {
    /// Whether the model has to be downloaded, for the first time or again.
    pub fn needs_download(&self) -> bool {
        match self {
            Self::Read(e) => e.kind() == io::ErrorKind::NotFound,
            Self::Format(_) | Self::Outdated => true,
            Self::Language(_) => false,
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(e) => write!(f, "cannot read the model: {e}"),
            Self::Format(e) => write!(f, "the model file is damaged: {e}"),
            Self::Language(lang) => write!(f, "the model does not know the language \"{lang}\""),
            Self::Outdated => write!(f, "the model is that of another version of the program"),
        }
    }
}

impl std::error::Error for LoadError {}

pub struct Recognizer {
    models: Models,
    lang: String,
    words: Entries,
    /// Made of `words`.
    dictionary: Dictionary,
}

impl Recognizer {
    /// `model`: a `.tzf.gz` file. `lang`: one of the languages it was trained for.
    pub fn load(model: &Path, lang: &str, threads: usize) -> Result<Self, LoadError> {
        let asr = unzip(&std::fs::read(model).map_err(LoadError::Read)?)?;
        let vad = unzip(VAD)?;
        let mut models = Models::load(Files { asr: &asr, vad: &vad }).map_err(|e| LoadError::Format(e.to_owned()))?;
        if Transcription::new(&models, lang, DEFAULT_BEAM).is_err() {
            return Err(LoadError::Language(lang.to_owned()));
        }
        models.set_threads(threads);
        Ok(Self { models, lang: lang.to_owned(), words: Entries::default(), dictionary: Dictionary::default() })
    }

    pub fn languages(&self) -> Vec<&str> {
        self.models.langs()
    }

    /// What it takes for speech.
    pub(crate) fn detector(&self) -> Detector<'_> {
        let (vad, begins, goes_on) = self.models.detector();
        Detector { vad, begins, goes_on }
    }

    /// The user's own words, see [`Dictionary`].
    pub fn set_words(&mut self, words: &Entries) {
        if *words == self.words {
            return;
        }
        let (size, tokens) = self.models.vocabulary(&self.lang).expect("`load` has tried this language");
        self.dictionary = Dictionary::new(words, &self.lang, size, tokens);
        self.words = words.clone();
    }

    pub fn transcribe(&self, samples: &[f32]) -> String {
        let mut pieces = Transcription::new(&self.models, &self.lang, DEFAULT_BEAM).expect("`load` has tried this language");
        pieces.set_context_graph(self.dictionary.hint());
        pieces.push(samples);
        pieces.finish();
        let mut text = String::new();
        for words in pieces {
            append(&mut text, &words);
        }
        self.dictionary.respell(&text)
    }
}

fn unzip(gz: &[u8]) -> Result<Vec<u8>, LoadError> {
    let mut bytes = Vec::new();
    GzDecoder::new(gz).read_to_end(&mut bytes).map_err(|e| LoadError::Format(e.to_string()))?;
    Ok(bytes)
}

/// Adds a piece. Languages without spaces between words mark them with `join`, except the first word of a piece.
fn append(text: &mut String, words: &[Word]) {
    for (number, word) in words.iter().enumerate() {
        let joins = word.join || number == 0 && text.ends_with(is_east_asian) && word.text.starts_with(is_east_asian);
        if !text.is_empty() && !joins {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
}

#[cfg(test)]
pub(crate) fn vad() -> tinyasr::Vad {
    tinyasr::Vad::from_onnx(&unzip(VAD).unwrap()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, join: bool) -> Word {
        Word { text: text.to_owned(), start: 0.0, end: 0.0, join }
    }

    #[test]
    fn separates_words_unless_joined() {
        let mut text = String::new();
        append(&mut text, &[word("Привет,", false), word("мир!", false)]);
        append(&mut text, &[word("你", false), word("好", true)]);
        append(&mut text, &[word("吗？", false)]);
        append(&mut text, &[word("다시", false), word("봐요", false)]);
        assert_eq!(text, "Привет, мир! 你好吗？ 다시 봐요");
    }

    #[test]
    fn reports_missing_and_broken_models() {
        let missing = Path::new("no-such-model.tzf.gz");
        assert!(matches!(Recognizer::load(missing, "ru", 1), Err(LoadError::Read(_))));
        // Valid gzip, but not a speech model.
        let other = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/silero_vad.onnx.gz");
        assert!(matches!(Recognizer::load(&other, "ru", 1), Err(LoadError::Format(_))));
    }

    #[test]
    fn reports_incomplete_and_foreign_downloads_as_damaged() {
        assert!(matches!(unzip(&VAD[..VAD.len() / 2]), Err(LoadError::Format(_))));
        assert!(matches!(unzip(b"<html>404</html>"), Err(LoadError::Format(_))));
        assert!(matches!(unzip(b""), Err(LoadError::Format(_))));
    }

    /// Needs the 32 MB default model: `cargo test --release -- --ignored`.
    #[test]
    #[ignore = "needs the downloaded default model"]
    fn default_model_loads_and_ignores_silence() {
        let path = crate::models::MODELS[0].file("ru").unwrap();
        assert!(matches!(Recognizer::load(&path, "de", 1), Err(LoadError::Language(_))));
        let recognizer = Recognizer::load(&path, "ru", DEFAULT_THREADS).unwrap();
        assert_eq!(recognizer.languages(), ["en", "ru", "uk"]);
        let detector = recognizer.detector();
        assert_eq!((detector.begins, detector.goes_on), (0.5, 0.35));
        assert_eq!(recognizer.transcribe(&vec![0.0; SAMPLE_RATE as usize * 2]), "");
        assert_eq!(recognizer.transcribe(&[]), "");
    }
}
