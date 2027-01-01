//! The strip at the bottom of the screen. It never takes the focus and lets clicks through.

use std::f32::consts::TAU;
use std::path::Path;
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, HWND_TOPMOST, IsWindowVisible, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetWindowPos, ShowWindow,
};

use crate::canvas::{Align, Canvas, Color, Rect};
use crate::dictation::MAX_RECORDING;
use crate::texts;

/// Loudness bars, 40 ms each. So many fit next to a short name.
pub const BARS: usize = 52;

pub enum View<'a> {
    Recording(Source<'a>, Outcome),
    Recognizing(Source<'a>),
    /// The first line is the news, the rest explains it.
    Message(Tone, &'a str),
}

/// What is being recorded or recognized.
pub struct Source<'a> {
    /// The program or the site where the dictation started. May be empty.
    pub app: &'a str,
    /// The name of the language of the dictation.
    pub language: &'a str,
    /// From 0 to 1.
    pub bars: &'a [f32; BARS],
    /// Since the recording began.
    pub time: Duration,
}

/// What will happen to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Type,
    TypeAndEnter,
    /// The text will only be kept for copying.
    Keep,
    /// The browser has not told the site yet, and typing may be off there.
    Checking,
    /// The user has left the field, so the text will not be typed.
    WindowChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Neutral,
    /// The user has to do something.
    Warning,
    Bad,
}

const BACKGROUND: Color = 0xFF1B_1B1F;
const EDGE: Color = 0xFF3F_3F46;
const TEXT: Color = 0xFFFA_FAFA;
const QUIET: Color = 0xFFA1_A1AA;
const SOUND: Color = 0xFF6E_A8FE;
const SILENCE: Color = 0xFF52_525B;
const GOOD: Color = 0xFF4A_DE80;
const WARNING: Color = 0xFFFB_BF24;
const BAD: Color = 0xFFF8_7171;
/// Behind a label.
const LABEL: Color = 0xFF2E_2E33;
const WARNING_LABEL: Color = 0xFF43_371A;
/// One of the layers of the shadow.
const SHADE: Color = 0x0700_0000;

/// It cancels the dictation.
const CANCEL_KEY: &str = "Esc";

/// Around the strip, for its shadow.
const MARGIN: f32 = 10.0;
/// Between the strip and the taskbar.
const BOTTOM_MARGIN: f32 = 36.0;
const DOT: f32 = 12.0;
/// The dot of the recording grows and shrinks between these sizes in so many seconds, and its halo with it.
const PULSE: (f32, f32) = (10.0, 13.5);
const PULSE_TIME: f32 = 1.6;
/// The size of the halo and how opaque it is, from 0 to 1, when the dot is at its largest.
const HALO: f32 = 25.0;
const HALO_STRENGTH: f32 = 0.33;
/// The ring around the halo. During the recording it shows how much time is left, in another color for the last seconds.
const RING: f32 = 31.0;
const RING_WIDTH: f32 = 2.2;
const LAST_TIME: Duration = Duration::from_secs(10);
/// During the recognition there is no dot in it. A part of it, in degrees, is bright and goes round in so many seconds.
const RING_PART: f32 = 100.0;
const RING_TIME: f32 = 0.9;
/// From the left edge to the middle of the dot, to the text of a message, and to the name next to the ring.
const DOT_PLACE: f32 = 30.0;
const TEXT_PLACE: f32 = 44.0;
const NAME_PLACE: f32 = 49.0;

const NAME_SIZE: f32 = 17.5;
const SMALL_SIZE: f32 = 15.0;
const LABEL_SIZE: f32 = 15.5;

/// The size of the strip during the recording and the recognition, whatever is on it. A message has its own size.
const WIDTH: f32 = 572.0;
const HEIGHT: f32 = 62.0;
const NAME_MAX_WIDTH: f32 = 177.0;
/// Between the name and the bars.
const NAME_GAP: f32 = 14.0;
/// From one bar to the next.
const STEP: f32 = 7.8;
/// So many bars at each end are paler, the more the closer to the end.
const PALE: usize = 4;
const LABEL_HEIGHT: f32 = 28.0;

const NEWS_SIZE: f32 = 18.0;
const MORE_SIZE: f32 = 16.0;
const MESSAGE_MIN_HEIGHT: f32 = 57.0;
/// Of the text in a message.
const MESSAGE_MAX_WIDTH: f32 = 700.0;
const MESSAGE_MAX_HEIGHT: f32 = 260.0;

pub struct Overlay {
    window: HWND,
}

impl Overlay {
    /// `window` must be a layered one, belong to this thread and outlive the overlay.
    pub fn new(window: HWND) -> Self {
        Self { window }
    }

    /// Shows the strip on the monitor where the user works.
    pub fn show(&self, view: &View) {
        let (area, scale) = active_monitor();
        let Some(canvas) = draw(view, scale) else { return };
        let size = canvas.size();
        let position = POINT {
            x: area.left + (area.right - area.left - size.cx) / 2,
            y: area.bottom - size.cy - ((BOTTOM_MARGIN - MARGIN) * scale) as i32,
        };
        canvas.show_in(self.window, position);
        // SAFETY: plain calls on our own window.
        unsafe {
            if IsWindowVisible(self.window) == 0 {
                let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
                SetWindowPos(self.window, HWND_TOPMOST, 0, 0, 0, 0, flags);
            }
        }
    }

    pub fn hide(&self) {
        // SAFETY: a plain call on our own window.
        unsafe { ShowWindow(self.window, SW_HIDE) };
    }
}

/// Saves the strip as a PNG file, to look at it without dictating.
pub fn save_preview(view: &View, scale: f32, path: &Path) -> bool {
    draw(view, scale).is_some_and(|canvas| canvas.save_png(path))
}

/// Work area without the taskbar, and the display scale.
fn active_monitor() -> (RECT, f32) {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: the pointers are valid for the calls. Without a foreground window it is the primary monitor.
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        GetMonitorInfoW(monitor, ptr::from_mut(&mut info));
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    (info.rcWork, dpi as f32 / 96.0)
}

/// Nothing for the usual outcome.
fn describe(outcome: Outcome) -> Option<(&'static str, Color, Color)> {
    match outcome {
        Outcome::Type => None,
        Outcome::TypeAndEnter => Some((texts::with_enter(), WARNING, WARNING_LABEL)),
        Outcome::Keep => Some((texts::no_input(), QUIET, LABEL)),
        Outcome::Checking => Some((texts::checking_site(), QUIET, LABEL)),
        Outcome::WindowChanged => Some((texts::window_changed(), WARNING, WARNING_LABEL)),
    }
}

/// An empty strip with its shadow.
fn panel(width: f32, height: f32, scale: f32) -> Option<Canvas> {
    let canvas = Canvas::new(width + 2.0 * MARGIN, height + 2.0 * MARGIN, scale)?;
    let radius = (height / 2.0).min(31.0);
    let layer = |grow: f32, down: f32, color| {
        let area = Rect {
            x: MARGIN - grow,
            y: MARGIN - grow + down,
            width: width + 2.0 * grow,
            height: height + 2.0 * grow,
        };
        canvas.rounded_rect(area, radius + grow, color);
    };
    for grow in (1..=8).rev() {
        layer(grow as f32, 2.0, SHADE);
    }
    layer(0.0, 0.0, EDGE);
    layer(-1.0, 0.0, BACKGROUND);
    Some(canvas)
}

/// Rounded up with a spare unit, or the drawing may wrap or cut what fitted when measured.
fn measure(text: &str, size: f32, scale: f32) -> Option<(f32, f32)> {
    let (width, height) = Canvas::new(1.0, 1.0, scale)?.measure(text, size, MESSAGE_MAX_WIDTH, MESSAGE_MAX_HEIGHT);
    Some((width.ceil() + 1.0, height.ceil() + 1.0))
}

fn draw(view: &View, scale: f32) -> Option<Canvas> {
    match view {
        View::Recording(source, outcome) => {
            let (canvas, left) = draw_source(source, scale)?;
            draw_pulse(&canvas, source.time);
            let rest = MAX_RECORDING.saturating_sub(source.time);
            let color = if rest > LAST_TIME { QUIET } else { WARNING };
            draw_ring(&canvas, 0.0, 360.0 * rest.div_duration_f32(MAX_RECORDING), color);
            let mut right = MARGIN + WIDTH - 18.0;
            let middle = MARGIN + HEIGHT / 2.0;
            let mut label = |text, size, padding: f32, radius, (color, background)| {
                let width = measure(text, size, scale)?.0 + 2.0 * padding;
                right -= width;
                let area = Rect { x: right, y: middle - LABEL_HEIGHT / 2.0, width, height: LABEL_HEIGHT };
                canvas.rounded_rect(area, radius, background);
                canvas.text(text, size, area, Align::Center, color);
                right -= 8.0;
                Some(())
            };
            label(CANCEL_KEY, SMALL_SIZE, 6.0, 7.0, (QUIET, LABEL))?;
            if let Some((text, color, background)) = describe(*outcome) {
                label(text, LABEL_SIZE, 6.0, LABEL_HEIGHT / 2.0, (color, background))?;
            }
            draw_bars(&canvas, source.bars, left, right, SOUND);
            Some(canvas)
        }
        View::Recognizing(source) => {
            let (canvas, left) = draw_source(source, scale)?;
            // Shows that the program is busy with the speech.
            draw_ring(&canvas, 360.0 * (source.time.as_secs_f32() / RING_TIME).fract(), RING_PART, SOUND);
            let text = texts::recognizing();
            let width = measure(text, MORE_SIZE, scale)?.0;
            let x = MARGIN + WIDTH - 24.0 - width;
            let area = Rect { x, y: MARGIN, width, height: HEIGHT };
            canvas.text(text, MORE_SIZE, area, Align::Left, QUIET);
            draw_bars(&canvas, source.bars, left, x - 8.0, SILENCE);
            Some(canvas)
        }
        View::Message(tone, text) => {
            let (news, more) = text.split_once('\n').unwrap_or((text, ""));
            let (news_width, news_height) = measure(news, NEWS_SIZE, scale)?;
            let (more_width, more_height) = if more.is_empty() { (0.0, 0.0) } else { measure(more, MORE_SIZE, scale)? };
            let text_width = news_width.max(more_width);
            let text_height = news_height + more_height;
            let height = (text_height + 24.0).max(MESSAGE_MIN_HEIGHT);
            let canvas = panel(TEXT_PLACE + text_width + 28.0, height, scale)?;
            let (x, y) = (MARGIN + TEXT_PLACE, MARGIN + (height - text_height) / 2.0);
            let color = match tone {
                Tone::Good => GOOD,
                Tone::Neutral => SILENCE,
                Tone::Warning => WARNING,
                Tone::Bad => BAD,
            };
            let line = measure("X", NEWS_SIZE, scale)?.1;
            canvas.dot(MARGIN + DOT_PLACE, y + line / 2.0, DOT, color);
            let area = Rect { x, y, width: text_width, height: news_height };
            canvas.text(news, NEWS_SIZE, area, Align::Left, TEXT);
            let area = Rect { x, y: y + news_height, width: text_width, height: more_height };
            canvas.text(more, MORE_SIZE, area, Align::Left, QUIET);
            Some(canvas)
        }
    }
}

/// `strength` is from 0 to 1.
fn fade(color: Color, strength: f32) -> Color {
    color & 0x00FF_FFFF | ((strength * 255.0) as Color) << 24
}

/// Shows that the program is listening, also while the user is silent.
fn draw_pulse(canvas: &Canvas, time: Duration) {
    let (x, y) = (MARGIN + DOT_PLACE, MARGIN + HEIGHT / 2.0);
    let (small, large) = PULSE;
    let size = 0.5 - 0.5 * (TAU * time.as_secs_f32() / PULSE_TIME).cos();
    canvas.dot(x, y, small + (HALO - small) * size, fade(BAD, HALO_STRENGTH * size));
    canvas.dot(x, y, small + (large - small) * size, BAD);
}

/// Only `part` of it has the color. Both angles are in degrees, clockwise, and `start` is from the top.
fn draw_ring(canvas: &Canvas, start: f32, part: f32, color: Color) {
    let middle = (MARGIN + DOT_PLACE, MARGIN + HEIGHT / 2.0);
    canvas.arc(middle, RING, RING_WIDTH, 0.0, 360.0, EDGE);
    canvas.arc(middle, RING, RING_WIDTH, start - 90.0, part, color);
}

/// The text on the left, which stays the same from the recording to the end. Also returns where the bars begin.
fn draw_source(source: &Source, scale: f32) -> Option<(Canvas, f32)> {
    let canvas = panel(WIDTH, HEIGHT, scale)?;
    let language_size = if source.app.is_empty() { NAME_SIZE } else { SMALL_SIZE };
    let width = measure(source.app, NAME_SIZE, scale)?.0.max(measure(source.language, language_size, scale)?.0);
    let width = width.min(NAME_MAX_WIDTH);
    let line = |y, height| Rect { x: MARGIN + NAME_PLACE, y: MARGIN + y, width, height };
    if source.app.is_empty() {
        canvas.text(source.language, language_size, line(0.0, HEIGHT), Align::Left, TEXT);
    } else {
        canvas.text(source.app, NAME_SIZE, line(5.0, 27.0), Align::Left, TEXT);
        canvas.text(source.language, language_size, line(30.0, 25.0), Align::Left, QUIET);
    }
    Some((canvas, MARGIN + NAME_PLACE + width + NAME_GAP))
}

/// As many of the last ones as fit.
fn draw_bars(canvas: &Canvas, bars: &[f32; BARS], left: f32, right: f32, color: Color) {
    let middle = MARGIN + HEIGHT / 2.0;
    let count = (((right - 8.0 - left) / STEP).max(0.0) as usize).min(BARS);
    for (i, &height) in bars[BARS - count..].iter().enumerate() {
        let x = left + STEP / 2.0 + i as f32 * STEP;
        let half = 0.5 + height * 20.5;
        let strength = ((i + 1).min(count - i) as f32 / (PALE + 1) as f32).min(1.0);
        let color = if height < 0.04 { SILENCE } else { color };
        canvas.bar(x, middle - half, middle + half, 4.0, fade(color, strength));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::{self, LANGUAGES};

    /// Otherwise there is an empty place between the name and the bars.
    #[test]
    fn long_names_take_the_whole_place() {
        let canvas = Canvas::new(1.0, 1.0, 1.0).unwrap();
        for name in ["api-docs.documentation.com", "Program with-a-very-long-name", "documentation.example.com"] {
            let width = canvas.measure(name, NAME_SIZE, NAME_MAX_WIDTH, 27.0).0;
            assert!(width > NAME_MAX_WIDTH - NAME_SIZE, "{name} takes only {width}");
        }
    }

    /// A translator does not see how little room there is to the right of the name.
    #[test]
    fn short_texts_fit_in_every_language() {
        // With at least a third of a second of the sound.
        let room = WIDTH - NAME_PLACE - NAME_MAX_WIDTH - NAME_GAP - 9.0 * STEP;
        for (number, language) in LANGUAGES.iter().enumerate() {
            language::select(number);
            let key = measure(CANCEL_KEY, SMALL_SIZE, 1.0).unwrap().0;
            let outcomes = [Outcome::TypeAndEnter, Outcome::Keep, Outcome::Checking, Outcome::WindowChanged];
            let labels = outcomes.map(|outcome| (describe(outcome).unwrap().0, LABEL_SIZE, key + 58.0));
            for (text, size, rest) in labels.into_iter().chain([(texts::recognizing(), MORE_SIZE, 40.0)]) {
                let width = measure(text, size, 1.0).unwrap().0 + rest;
                assert!(width <= room, "{}: {text} takes {width} of {room}", language.code);
            }
        }
        language::select(0);
    }
}
