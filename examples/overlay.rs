//! Saves the overlay views in each language as PNG files: `cargo run --example overlay -- <folder> [scale]`

use std::io::Error;
use std::path::PathBuf;
use std::time::Duration;

use capscribe::asr::LoadError;
use capscribe::language::{self, LANGUAGES};
use capscribe::microphone::MicError;
use capscribe::overlay::{BARS, Outcome, Source, Tone, View, save_preview};
use capscribe::texts;

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("usage: overlay <folder> [scale]"));
    let scale = args.next().map_or(1.0, |s| s.parse().expect("scale is a number"));
    let bars: [f32; BARS] = std::array::from_fn(|i| ((i as f32 * 0.7).sin() * (i as f32 * 0.21).sin()).max(0.0) * 0.8);
    let source = |app| Source { app, language: "Русский", bars: &bars, time: Duration::from_millis(700) };
    let recording = |app, outcome| View::Recording(source(app), outcome);
    let app = "Telegram";
    let late = || Source { time: Duration::from_secs(52), ..source(app) };
    let long_name = "Очень длинное имя программы без сокращений";
    for (number, language) in LANGUAGES.iter().enumerate() {
        language::select(number);
        const SHARING_VIOLATION: i32 = 32;
        let in_use = texts::load_error(&LoadError::Read(Error::from_raw_os_error(SHARING_VIOLATION)));
        let no_microphone = texts::mic_error(MicError::Missing);
        let texts = [texts::ready("Русский"), texts::kept(), texts::not_inserted(), texts::site_unknown()];
        let [ready, kept, not_inserted, site_unknown] = &texts;
        let views = [
            ("ready", View::Message(Tone::Good, ready)),
            ("recording", recording(app, Outcome::Type)),
            ("last-seconds", View::Recording(late(), Outcome::Type)),
            ("with-enter", recording(app, Outcome::TypeAndEnter)),
            ("no-input", recording(app, Outcome::Keep)),
            ("checking", recording("browser", Outcome::Checking)),
            ("window-changed", recording(app, Outcome::WindowChanged)),
            ("no-name", recording("", Outcome::Type)),
            ("long-name", recording(long_name, Outcome::Type)),
            ("long-site", recording("api-docs.documentation.com", Outcome::Type)),
            ("recognizing", View::Recognizing(source(app))),
            ("kept", View::Message(Tone::Neutral, kept)),
            ("not-inserted", View::Message(Tone::Warning, not_inserted)),
            ("site-unknown", View::Message(Tone::Warning, site_unknown)),
            ("no-microphone", View::Message(Tone::Bad, &no_microphone)),
            ("short", View::Message(Tone::Neutral, texts::cancelled())),
            ("long", View::Message(Tone::Bad, &in_use)),
        ];
        for (name, view) in views {
            let path = folder.join(format!("{}-{name}.png", language.code));
            assert!(save_preview(&view, scale, &path), "cannot save {}", path.display());
        }
    }
}
