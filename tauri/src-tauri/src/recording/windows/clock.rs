//! Frame times. Windows.Graphics.Capture stamps each frame with
//! SystemRelativeTime: the performance counter in 100 ns units. A capture's
//! timestamps count from its `t0`, an `Instant`, which reads the same counter
//! on Windows but keeps its raw value private, so the counter is read once next
//! to an `Instant` and `t0` is placed on the counter's scale from the gap.

use std::time::Duration;

/// Performance counter ticks in 100 ns units, without overflow for any
/// uptime.
pub fn ticks_to_100ns(ticks: i64, frequency: i64) -> i64 {
    (i128::from(ticks) * 10_000_000 / i128::from(frequency.max(1))) as i64
}

#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// `t0` on the performance counter's 100 ns scale
    t0_100ns: i64,
}

impl Clock {
    /// `now_100ns` is the counter read at the moment `since_t0` was measured.
    pub fn new(now_100ns: i64, since_t0: Duration) -> Self {
        let since = i64::try_from(since_t0.as_nanos() / 100).unwrap_or(i64::MAX);
        Self {
            t0_100ns: now_100ns - since,
        }
    }

    /// Microseconds since `t0` of a counter time in 100 ns units.
    pub fn micros(&self, time_100ns: i64) -> i64 {
        (time_100ns - self.t0_100ns).div_euclid(10)
    }
}

/// Holds a capture to a frame rate: the window repaints as fast as the
/// display, which may be faster. A frame is kept when it is at most a quarter
/// interval early for its slot, so a 60 Hz source at a 30 fps cap keeps every
/// other frame and jitter never drops a frame at the cap.
#[derive(Debug)]
pub struct Pacer {
    interval: i64,
    next: Option<i64>,
}

impl Pacer {
    pub fn new(fps: u32) -> Self {
        Self {
            interval: 10_000_000 / i64::from(fps.max(1)),
            next: None,
        }
    }

    /// The interval in 100 ns units.
    pub fn interval(&self) -> i64 {
        self.interval
    }

    pub fn accept(&mut self, time_100ns: i64) -> bool {
        let Some(next) = self.next else {
            self.next = Some(time_100ns + self.interval);
            return true;
        };
        if time_100ns + self.interval / 4 < next {
            return false;
        }
        // A slot missed (the window paused painting) restarts the schedule
        // from this frame rather than letting a burst catch up
        let next = next + self.interval;
        self.next = Some(if next <= time_100ns {
            time_100ns + self.interval
        } else {
            next
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_convert_at_any_frequency() {
        assert_eq!(ticks_to_100ns(10_000_000, 10_000_000), 10_000_000);
        assert_eq!(ticks_to_100ns(3_000_000, 3_000_000), 10_000_000);
        // A year of uptime at 3 GHz overflows i64 in the naive product
        let year = 3_000_000_000 * 86_400 * 365;
        assert_eq!(
            ticks_to_100ns(year, 3_000_000_000),
            86_400 * 365 * 10_000_000
        );
    }

    #[test]
    fn frame_times_count_from_t0() {
        // The counter read 5 s, and t0 was 2 s before that read
        let clock = Clock::new(50_000_000, Duration::from_secs(2));
        assert_eq!(clock.micros(30_000_000), 0);
        assert_eq!(clock.micros(30_166_667), 16_666);
        // A frame stamped before t0 stays negative, rounded down
        assert_eq!(clock.micros(29_999_995), -1);
    }

    fn kept(fps: u32, source_hz: f64, seconds: f64) -> usize {
        let mut pacer = Pacer::new(fps);
        let period = 10_000_000.0 / source_hz;
        let frames = (seconds * source_hz) as usize;
        (0..frames)
            .filter(|n| pacer.accept((*n as f64 * period) as i64))
            .count()
    }

    #[test]
    fn caps_a_faster_source_to_the_frame_rate() {
        assert_eq!(kept(30, 60.0, 10.0), 300);
        assert_eq!(kept(60, 60.0, 10.0), 600);
        let at_144 = kept(60, 144.0, 10.0);
        assert!((590..=610).contains(&at_144), "{at_144}");
        // A slower source keeps every frame
        assert_eq!(kept(60, 24.0, 10.0), 240);
    }

    #[test]
    fn a_pause_does_not_release_a_burst() {
        let mut pacer = Pacer::new(30);
        assert!(pacer.accept(0));
        // Two seconds without paint, then 60 Hz again
        assert!(pacer.accept(20_000_000));
        assert!(!pacer.accept(20_166_666));
        assert!(pacer.accept(20_333_333));
    }
}
