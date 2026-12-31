//! Saves the strip of a dictation, one PNG file for every 40 ms, for `scripts/pictures`:
//! `cargo run --release --example recording -- <folder> <language of the texts> <program> <language of the dictation>`

use std::path::PathBuf;
use std::time::Duration;

use capscribe::language::{self, LANGUAGES};
use capscribe::overlay::{BARS, Outcome, Source, View, save_preview};

const FRAMES: usize = 90;
const RECOGNIZING_FRAMES: usize = 12;
/// For screens with a scale of 200 %.
const SCALE: f32 = 2.0;

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [folder, code, app, spoken] = &args[..] else { panic!("four arguments are needed") };
    let folder = PathBuf::from(folder);
    language::select(LANGUAGES.iter().position(|language| language.code == code).expect("unknown language"));
    let source = |now: usize| {
        let bars: [f32; BARS] = std::array::from_fn(|bar| (now + bar + 1).checked_sub(BARS).map_or(0.0, loudness));
        bars
    };
    let time = |now: usize| Duration::from_millis(now as u64 * 40);
    let save = |view: &View, name: String| assert!(save_preview(view, SCALE, &folder.join(name)), "cannot save the picture");
    for now in 0..FRAMES {
        let bars = source(now);
        let view = View::Recording(Source { app, language: spoken, bars: &bars, time: time(now) }, Outcome::Type);
        save(&view, format!("{now:02}.png"));
    }
    let bars = source(FRAMES - 1);
    for now in FRAMES..FRAMES + RECOGNIZING_FRAMES {
        let view = View::Recognizing(Source { app, language: spoken, bars: &bars, time: time(now) });
        save(&view, format!("recognizing-{now:03}.png"));
    }
}

/// Like speech: syllables, with pauses between the words.
fn loudness(time: usize) -> f32 {
    let t = time as f32;
    let word = ((t * 0.19).sin() + 0.55).clamp(0.0, 1.0);
    let syllable = (t * 0.83).sin().abs() * 0.75 + (t * 1.7 + 1.0).sin().abs() * 0.35;
    if time < 4 { 0.0 } else { (word * syllable).min(1.0) }
}
