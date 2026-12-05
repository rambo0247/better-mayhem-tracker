//! Lining the game's clock up with the video's. Each poll of the game pairs
//! its `gameTime` with the moment the request went out; the video's first
//! keyframe is video time 0. Both moments are measured on the capture's own
//! clock (microseconds since its `t0`), so `video_ms = game_time_ms +
//! video_offset_ms`.

/// When the game clock read 0, on the capture's clock, from every poll so
/// far.
///
/// One poll bounds it from one side only. The game reads its clock after the
/// request went out, and a clock that has not started yet (the game answers
/// through its loading screen at 0) reads more than the time that has really
/// passed, so `asked_at - game_time` is never later than the true 0. The
/// latest of those over the game is the closest: the first poll alone could
/// put every clip as far off as the loading screen was long.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameZero(Option<i64>);

impl GameZero {
    /// Takes one poll: `asked_at_us` is µs since `t0` when the request went
    /// out, `game_time_s` the game clock in its answer.
    pub fn poll(&mut self, asked_at_us: i64, game_time_s: f64) {
        let zero = asked_at_us - (game_time_s * 1_000_000.0).round() as i64;
        self.0 = Some(self.0.map_or(zero, |known| known.max(zero)));
    }

    /// The offset for a video whose first keyframe sits `video_start_us`
    /// after `t0`. Negative when the game clock ran before the video began.
    pub fn video_offset_ms(self, video_start_us: i64) -> Option<i64> {
        self.0
            .map(|zero| ((zero - video_start_us) as f64 / 1000.0).round() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offset(polls: &[(i64, f64)], video_start_us: i64) -> Option<i64> {
        let mut zero = GameZero::default();
        for &(asked_at_us, game_time_s) in polls {
            zero.poll(asked_at_us, game_time_s);
        }
        zero.video_offset_ms(video_start_us)
    }

    #[test]
    fn a_poll_asked_after_the_video_started_places_the_game_clock() {
        // Video began 2 s into the capture; a poll asked 32 s in says 120 s
        // of game time: game time 120 s is video time 30 s
        assert_eq!(offset(&[(32_000_000, 120.0)], 2_000_000), Some(-90_000));
    }

    #[test]
    fn a_game_clock_that_starts_after_the_video_gives_a_positive_offset() {
        // The loading screen was recorded for 15 s before game time 0
        assert_eq!(offset(&[(15_500_000, 0.5)], 0), Some(15_000));
    }

    #[test]
    fn a_poll_asked_before_the_first_keyframe_still_lines_up() {
        // Asked 0.5 s before the video began, at game time 10.25 s
        assert_eq!(offset(&[(500_000, 10.25)], 1_000_000), Some(-10_750));
    }

    #[test]
    fn fractions_round_to_the_millisecond() {
        assert_eq!(offset(&[(1_000_400, 0.0)], 0), Some(1_000));
        assert_eq!(offset(&[(1_000_600, 0.0)], 0), Some(1_001));
    }

    #[test]
    fn a_clock_held_at_zero_through_the_loading_screen_is_overruled_once_it_runs() {
        // Polls 3 s and 20 s into the capture find the clock not started;
        // it starts 40 s in, so a poll 45 s in reads 5 s
        let polls = [(3_000_000, 0.0), (20_000_000, 0.0), (45_000_000, 5.0)];
        assert_eq!(offset(&polls, 0), Some(40_000));
        // The order they arrive in changes nothing
        let reversed = [polls[2], polls[1], polls[0]];
        assert_eq!(offset(&reversed, 0), Some(40_000));
    }

    #[test]
    fn the_quickest_answer_wins_over_slow_ones() {
        // The clock started 10 s in. One answer read its clock 1.2 s after
        // the request went out, the other 5 ms after
        let polls = [(20_000_000, 11.2), (30_000_000, 20.005)];
        assert_eq!(offset(&polls, 0), Some(9_995));
    }

    #[test]
    fn no_poll_no_offset() {
        assert_eq!(offset(&[], 0), None);
    }
}
