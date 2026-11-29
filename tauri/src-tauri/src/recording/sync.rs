//! Lining the game's clock up with the video's. Each poll of the game pairs
//! its `gameTime` with the moment the answer was read; the video's first
//! keyframe is video time 0. Both moments are measured on the capture's own
//! clock (microseconds since its `t0`), so `video_ms = game_time_ms +
//! video_offset_ms`.

/// The offset from one poll: `read_at_us` and `video_start_us` are both
/// microseconds since the capture's `t0`, `game_time_s` the game's clock in
/// that answer. Negative when the game clock ran before the video began.
pub fn video_offset_ms(video_start_us: i64, read_at_us: i64, game_time_s: f64) -> i64 {
    let video_ms_at_read = (read_at_us - video_start_us) as f64 / 1000.0;
    (video_ms_at_read - game_time_s * 1000.0).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_read_after_the_video_started_places_the_game_clock() {
        // Video began 2 s into the capture; a poll read 32 s in says 120 s
        // of game time: game time 120 s is video time 30 s
        assert_eq!(video_offset_ms(2_000_000, 32_000_000, 120.0), -90_000);
        // The game's 0 then sits 90 s before the video began
        let offset = video_offset_ms(2_000_000, 32_000_000, 120.0);
        assert_eq!(120_000 + offset, 30_000);
    }

    #[test]
    fn a_game_clock_that_starts_after_the_video_gives_a_positive_offset() {
        // The loading screen was recorded for 15 s before game time 0
        assert_eq!(video_offset_ms(0, 15_500_000, 0.5), 15_000);
    }

    #[test]
    fn a_poll_read_before_the_first_keyframe_still_lines_up() {
        // Read 0.5 s before the video began, at game time 10.25 s
        assert_eq!(video_offset_ms(1_000_000, 500_000, 10.25), -10_750);
    }

    #[test]
    fn fractions_round_to_the_millisecond() {
        assert_eq!(video_offset_ms(0, 1_000_400, 0.0), 1_000);
        assert_eq!(video_offset_ms(0, 1_000_600, 0.0), 1_001);
    }
}
