//! Whether a device still works. One that is unplugged often says so, but not
//! always: PipeWire takes the only microphone away without a word, and when it
//! stops itself, all that comes is one unnamed error without end.

use cpal::ErrorKind::{DeviceNotAvailable, HostUnavailable, StreamInvalidated};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How often to look at a device ([`Watch::is_lost`]).
pub const LOOK: Duration = Duration::from_millis(100);
/// A device with this many errors in a row, and no sound between them, is lost.
const ERRORS: u32 = 10;
/// A device is lost when no sound passed in this many looks: 5 s. A Bluetooth
/// headset can take 2 s to begin with its microphone. Looks and not time, so
/// that a computer that slept doesn't count.
const SILENT_LOOKS: u32 = 50;

/// What a device's callbacks leave for [`Watch`]. They never wait.
#[derive(Default)]
pub struct Line {
    sounds: AtomicU32,
    errors: AtomicU32,
    lost: AtomicBool,
}

impl Line {
    /// Sound passed, silence too.
    pub fn sound(&self) {
        self.sounds.fetch_add(1, Ordering::Relaxed);
        self.errors.store(0, Ordering::Relaxed);
    }

    pub fn error(&self, err: &cpal::Error) {
        let in_a_row = self.errors.fetch_add(1, Ordering::Relaxed) + 1;
        // The last of these would have to be opened again.
        let ends = matches!(
            err.kind(),
            DeviceNotAvailable | HostUnavailable | StreamInvalidated
        );
        if ends || in_a_row >= ERRORS {
            self.lost.store(true, Ordering::Relaxed);
        }
    }
}

/// Follows a [`Line`].
pub struct Watch {
    line: Arc<Line>,
    sounds: u32,
    silent_looks: u32,
}

impl Watch {
    pub fn new(line: Arc<Line>) -> Self {
        Self {
            line,
            sounds: 0,
            silent_looks: 0,
        }
    }

    /// Ask once every [`LOOK`], or less often: each time counts as a look.
    pub fn is_lost(&mut self) -> bool {
        let sounds = self.line.sounds.load(Ordering::Relaxed);
        if sounds == self.sounds {
            self.silent_looks += 1;
        } else {
            self.sounds = sounds;
            self.silent_looks = 0;
        }
        self.silent_looks >= SILENT_LOOKS || self.line.lost.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::{Error, ErrorKind};

    fn line() -> (Arc<Line>, Watch) {
        let line = Arc::new(Line::default());
        (Arc::clone(&line), Watch::new(line))
    }

    #[test]
    fn a_device_that_says_it_is_gone_is_lost_at_once() {
        for kind in [DeviceNotAvailable, HostUnavailable, StreamInvalidated] {
            let (line, mut watch) = line();
            line.sound();
            assert!(!watch.is_lost());
            line.error(&Error::new(kind));
            assert!(watch.is_lost(), "{kind:?}");
        }
    }

    #[test]
    fn errors_with_sound_between_them_are_lived_with() {
        let (line, mut watch) = line();
        for _ in 0..5 * ERRORS {
            line.error(&Error::new(ErrorKind::Xrun));
            line.sound();
        }
        assert!(!watch.is_lost());
        for _ in 0..ERRORS {
            line.error(&Error::new(ErrorKind::Xrun));
        }
        assert!(watch.is_lost());
    }

    #[test]
    fn a_device_that_falls_silent_is_lost_after_a_while() {
        let (line, mut watch) = line();
        for _ in 0..3 {
            // Slow to begin, or away for a moment.
            assert!((1..SILENT_LOOKS).all(|_| !watch.is_lost()));
            line.sound();
            assert!(!watch.is_lost());
        }
        assert_eq!(
            (0..99).position(|_| watch.is_lost()),
            Some(SILENT_LOOKS as usize - 1)
        );
    }
}
