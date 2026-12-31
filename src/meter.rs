//! The heights of the bars that show the user's voice during a recording.

use tinyasr::{Vad, VadState};

/// How many samples [`Vad`] judges at once: 32 ms.
const CHUNK: usize = 512;

/// In decibels. A softer sound is not seen even in speech.
const VISIBLE: f32 = -55.0;
/// The lower, the higher the bars of ordinary speech, and the less loud speech differs from it.
const SOFTNESS: f32 = 14.0;

/// Tells speech from other sounds.
pub struct Detector<'a> {
    pub vad: &'a Vad,
    /// How sure it has to be that speech begins, and that it goes on.
    pub begins: f32,
    pub goes_on: f32,
}

/// Only what the recognition takes for speech has bars.
pub struct Meter {
    state: VadState,
    /// Samples that do not make a whole chunk yet.
    rest: Vec<f32>,
    is_speech: bool,
}

impl Meter {
    /// For one recording.
    pub fn new() -> Self {
        Self { state: VadState::new(), rest: Vec::new(), is_speech: false }
    }

    /// From 0 to 1, for the next part of the recording. It should not be shorter than a chunk.
    pub fn height(&mut self, samples: &[f32], detector: &Detector) -> f32 {
        self.rest.extend_from_slice(samples);
        let mut has_speech = false;
        let chunks = self.rest.chunks_exact(CHUNK);
        let rest = chunks.remainder().to_vec();
        for chunk in chunks {
            let needed = if self.is_speech { detector.goes_on } else { detector.begins };
            self.is_speech = detector.vad.chunk(&mut self.state, chunk) > needed;
            has_speech |= self.is_speech;
        }
        self.rest = rest;
        if has_speech { height(loudness(samples)) } else { 0.0 }
    }
}

fn height(loudness: f32) -> f32 {
    1.0 - (-(loudness - VISIBLE).max(0.0) / SOFTNESS).exp()
}

/// In decibels: 0 is the loudest possible, about -90 is complete silence.
fn loudness(samples: &[f32]) -> f32 {
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt();
    20.0 * rms.max(1.0 / 32768.0).log10()
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;

    use super::*;
    use crate::asr;

    const RATE: usize = asr::SAMPLE_RATE as usize;

    /// White noise of this loudness.
    fn noise(seconds: usize, level: f32) -> Vec<f32> {
        let (mut number, peak) = (1u32, 10f32.powf(level / 20.0) * 3f32.sqrt());
        let mut next = || {
            number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            number as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        (0..seconds * RATE).map(|_| next() * peak).collect()
    }

    /// Something like "ya-ya-ya", four times in a second: pulses of a voice that ring in a mouth which opens and closes.
    fn voice(seconds: usize, level: f32) -> Vec<f32> {
        let rate = RATE as f32;
        let (mut phase, mut pulses, mut rings) = (0.0, 0.0, [(0.0, 0.0); 3]);
        let mut next = |i: usize| {
            let turn = i as f32 / rate * TAU;
            phase += 120.0 * (1.0 + 0.15 * (turn * 0.7).sin()) / rate;
            let pulse = phase.floor();
            phase -= pulse;
            pulses = 0.9 * pulses + pulse;
            let open = 0.5 + 0.5 * (turn * 2.0).sin();
            let shape = [(300.0 + 430.0 * open, 80.0), (2200.0 - 1100.0 * open, 110.0), (2900.0 - 400.0 * open, 170.0)];
            let mut sound = pulses;
            for ((frequency, width), (last, before)) in shape.into_iter().zip(&mut rings) {
                let fading = (-TAU / 2.0 * width / rate).exp();
                let (first, second) = (2.0 * fading * (TAU * frequency / rate).cos(), -fading * fading);
                sound = sound * (1.0 - first - second) + first * *last + second * *before;
                (*before, *last) = (*last, sound);
            }
            sound * (0.55 - 0.45 * (turn * 4.0).cos())
        };
        let sound: Vec<_> = (0..seconds * RATE).map(&mut next).collect();
        let gain = 10f32.powf((level - loudness(&sound)) / 20.0);
        sound.iter().map(|s| s * gain).collect()
    }

    fn heights(vad: &Vad, sound: &[f32]) -> Vec<f32> {
        let (mut meter, detector) = (Meter::new(), Detector { vad, begins: 0.5, goes_on: 0.35 });
        sound.chunks_exact(RATE / 25).map(|part| meter.height(part, &detector)).collect()
    }

    fn mix(sounds: [Vec<f32>; 2]) -> Vec<f32> {
        let [first, second] = sounds;
        first.iter().zip(&second).map(|(a, b)| a + b).collect()
    }

    #[test]
    fn noise_has_no_bars() {
        let vad = asr::vad();
        // Every sixth of a second a click that fades within some milliseconds.
        let clicks = noise(5, -12.0).iter().enumerate().map(|(i, s)| s * (-((i % (RATE / 6)) as f32) / 200.0).exp()).collect();
        for sound in [vec![0.0; RATE], noise(5, -62.0), noise(5, -30.0), mix([clicks, noise(5, -62.0)])] {
            assert!(heights(&vad, &sound).iter().all(|&height| height == 0.0));
        }
    }

    #[test]
    fn speech_has_bars_even_in_noise() {
        let vad = asr::vad();
        for (level, background) in [(-30.0, -62.0), (-42.0, -70.0), (-30.0, -48.0)] {
            let heights = heights(&vad, &mix([voice(5, level), noise(5, background)]));
            let highest = heights.iter().copied().fold(0.0, f32::max);
            let shown = heights.iter().filter(|&&height| height > 0.2).count();
            assert!(highest > 0.5 && shown > heights.len() / 3, "{level} {background}: {highest}, {shown} of {}", heights.len());
        }
    }

    #[test]
    fn loud_speech_is_higher_than_ordinary() {
        let heights = [-60.0, -45.0, -36.0, -26.0, 0.0].map(height);
        assert!(heights.is_sorted_by(|a, b| a < b), "{heights:?}");
        assert!(heights[0] == 0.0 && heights[2] > 0.6 && heights[4] <= 1.0, "{heights:?}");
    }

    #[test]
    fn loudness_covers_silence_to_loud_speech() {
        assert!(loudness(&[]) < -90.0);
        assert!(loudness(&[0.0; 640]) < -90.0);
        assert!((-31.0..-29.0).contains(&loudness(&noise(1, -30.0))));
        assert_eq!(loudness(&[-1.0; 640]), 0.0);
    }
}
