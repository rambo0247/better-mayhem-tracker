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
/// display, which may be faster. A frame more than a quarter interval early
/// for its slot waits until then, so jitter never costs a frame at the cap.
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

    /// How long, in 100 ns units, a frame stamped `time_100ns` waits for its
    /// slot.
    pub fn early_by(&self, time_100ns: i64) -> i64 {
        self.next
            .map_or(0, |next| (next - self.interval / 4 - time_100ns).max(0))
    }

    /// Takes the frame stamped `time_100ns` for the next slot.
    pub fn take(&mut self, time_100ns: i64) {
        // A slot missed (the window paused painting) restarts the schedule
        // from this frame rather than letting a burst catch up
        self.next = Some(match self.next {
            Some(next) if next + self.interval > time_100ns => next + self.interval,
            _ => time_100ns + self.interval,
        });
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

    /// Frames taken in `seconds` from a source painting at `source_hz`, as a
    /// capture holding one frame sees it: after a frame is taken, the next is
    /// the first paint from then on, and it waits for its slot.
    fn taken(fps: u32, source_hz: f64, seconds: f64) -> usize {
        let mut pacer = Pacer::new(fps);
        let period = 10_000_000.0 / source_hz;
        let end = (seconds * 10_000_000.0) as i64;
        let mut free_from = 0;
        let mut count = 0;
        for n in 0.. {
            let paint = (f64::from(n) * period) as i64;
            if paint >= end {
                break;
            }
            if paint < free_from {
                continue;
            }
            free_from = paint + pacer.early_by(paint);
            if free_from >= end {
                break;
            }
            pacer.take(paint);
            count += 1;
        }
        count
    }

    #[test]
    fn caps_a_faster_source_to_the_frame_rate() {
        let at_30 = taken(30, 60.0, 10.0);
        assert!((299..=301).contains(&at_30), "{at_30}");
        assert_eq!(taken(60, 60.0, 10.0), 600);
        let at_144 = taken(60, 144.0, 10.0);
        assert!((590..=601).contains(&at_144), "{at_144}");
        let at_240 = taken(60, 240.0, 10.0);
        assert!((590..=601).contains(&at_240), "{at_240}");
        // A slower source keeps every frame
        assert_eq!(taken(60, 24.0, 10.0), 240);
    }

    #[test]
    fn an_early_frame_waits_for_its_slot() {
        let mut pacer = Pacer::new(60);
        assert_eq!(pacer.early_by(0), 0);
        pacer.take(0);
        // The next slot is at 166_666; a quarter interval early is on time
        assert_eq!(pacer.early_by(125_000), 0);
        assert_eq!(pacer.early_by(25_000), 100_000);
    }

    #[test]
    fn a_pause_does_not_release_a_burst() {
        let mut pacer = Pacer::new(30);
        pacer.take(0);
        // Two seconds without paint, then 60 Hz again
        assert_eq!(pacer.early_by(20_000_000), 0);
        pacer.take(20_000_000);
        assert!(pacer.early_by(20_166_666) > 0);
        assert_eq!(pacer.early_by(20_333_333), 0);
    }
}
