//! What a Caps Lock press means: a short tap still switches the case, a hold starts dictation.

use std::time::Duration;

/// Shorter presses are taps.
pub const HOLD: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Caps {
    #[default]
    Up,
    /// Down, and not clear yet whether it is a tap or a hold.
    Pressed,
    /// Down, but its meaning is already decided: releasing it is not a tap.
    Used,
}

impl Caps {
    pub fn is_down(self) -> bool {
        self != Self::Up
    }

    pub fn press(&mut self) {
        if *self == Self::Up {
            *self = Self::Pressed;
        }
    }

    /// True once per press, when it has lasted long enough to start dictation.
    pub fn hold(&mut self, held: Duration) -> bool {
        self.use_if(held >= HOLD)
    }

    /// Another key went down. True if Caps Lock was meant as a tap by somebody typing fast.
    pub fn chord(&mut self, held: Duration) -> bool {
        self.use_if(held < HOLD)
    }

    pub fn cancel(&mut self) {
        self.use_if(true);
    }

    /// True if it was a tap.
    pub fn release(&mut self, held: Duration) -> bool {
        std::mem::take(self) == Self::Pressed && held < HOLD
    }

    fn use_if(&mut self, condition: bool) -> bool {
        let used = *self == Self::Pressed && condition;
        if used {
            *self = Self::Used;
        }
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn pressed() -> Caps {
        let mut caps = Caps::default();
        caps.press();
        caps
    }

    #[test]
    fn short_press_is_a_tap() {
        let mut caps = pressed();
        assert!(!caps.hold(ms(299)));
        assert!(caps.release(ms(299)));
        assert!(!caps.is_down());
        assert!(!pressed().release(ms(305)));
    }

    #[test]
    fn hold_starts_once_despite_key_repeat() {
        let mut caps = pressed();
        assert!(caps.hold(ms(300)));
        caps.press();
        assert!(!caps.hold(ms(600)));
        assert!(!caps.release(ms(900)));
    }

    #[test]
    fn cancelled_press_does_nothing_more() {
        let mut caps = pressed();
        caps.cancel();
        assert!(!caps.hold(ms(350)));
        assert!(!caps.release(ms(100)));
        caps.cancel();
        assert!(!caps.is_down());
    }

    #[test]
    fn chord_is_a_tap_only_before_the_hold() {
        let mut caps = pressed();
        assert!(caps.chord(ms(50)));
        assert!(!caps.chord(ms(60)));
        assert!(!caps.release(ms(100)));
        assert!(!pressed().chord(ms(300)));
        assert!(!Caps::default().chord(ms(50)));
    }
}
