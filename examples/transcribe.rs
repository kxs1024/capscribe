//! Recognizes a 16 kHz mono 16-bit WAV file and prints the text with timings:
//! `cargo run --release --example transcribe -- recording.wav ru [threads] [repeats]`

use std::process::ExitCode;
use std::time::Instant;

use capscribe::{asr, models};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("usage: transcribe <file.wav> <lang> [threads] [repeats]")?;
    let lang = args.next().unwrap_or_else(|| "ru".to_owned());
    let threads = args.next().map_or(Ok(asr::DEFAULT_THREADS), |n| n.parse())?;
    let repeats = args.next().map_or(Ok(5), |n| n.parse::<usize>())?.max(1);

    let mut wav = hound::WavReader::open(file)?;
    let spec = wav.spec();
    if (spec.sample_rate, spec.channels, spec.bits_per_sample) != (asr::SAMPLE_RATE, 1, 16) {
        return Err(format!("expected 16 kHz mono 16-bit, got {spec:?}").into());
    }
    let samples = wav.samples::<i16>().map(|s| s.map(|s| f32::from(s) / 32768.0)).collect::<Result<Vec<_>, _>>()?;

    let start = Instant::now();
    let model = models::model_for(&lang).ok_or("unknown language")?.file(&lang).ok_or("the model is not downloaded")?;
    let recognizer = asr::Recognizer::load(&model, &lang, threads)?;
    println!("load: {} ms", start.elapsed().as_millis());

    let mut times = Vec::new();
    let mut text = String::new();
    for _ in 0..repeats {
        let start = Instant::now();
        text = recognizer.transcribe(&samples);
        times.push(start.elapsed().as_millis());
    }
    let first = times.first().copied().unwrap_or_default();
    times.sort_unstable();
    let median = times.get(times.len() / 2).copied().unwrap_or_default();
    println!("{lang}, threads {threads}: first {first} ms, median {median} ms, audio {:.2} s", samples.len() as f32 / asr::SAMPLE_RATE as f32);
    println!("{text}");
    Ok(())
}
