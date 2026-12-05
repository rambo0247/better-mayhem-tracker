//! Which stretches of a recorded game become clips. Pure: the game's events,
//! the settings, the video's clock offset and length in, merged windows on
//! the video's timeline out.

use super::events::{GameEvent, Side};
use super::settings::RecordingSettings;

/// One clip to cut, on the video's timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipWindow {
    pub start_ms: u64,
    pub end_ms: u64,
    /// The highest moment inside: `pentaKill`, `ace`, `death`, ...
    pub kind: &'static str,
    pub title: String,
}

/// A moment worth a clip, on the game's clock.
#[derive(Debug, Clone, PartialEq)]
struct Moment {
    start_ms: i64,
    end_ms: i64,
    /// When the moment itself happened: the kill that completed it
    at_ms: i64,
    kind: &'static str,
    title: String,
    /// The player a multikill belongs to, so a double folded into the triple
    /// it became isn't named twice
    multikill_by: Option<String>,
}

/// Higher wins when moments merge into one clip.
fn rank(kind: &str) -> u8 {
    match kind {
        "pentaKill" => 9,
        "quadraKill" => 8,
        "tripleKill" => 7,
        "ace" => 6,
        "doubleKill" => 5,
        "killStreak" => 4,
        "firstBlood" => 3,
        "bookmark" => 2,
        _ => 1,
    }
}

fn multikill(streak: i64) -> (&'static str, &'static str) {
    match streak {
        2 => ("doubleKill", "Double kill"),
        3 => ("tripleKill", "Triple kill"),
        4 => ("quadraKill", "Quadra kill"),
        _ => ("pentaKill", "Penta kill"),
    }
}

/// How long the announcer keeps a multikill's banner up: a double kill's
/// stayed 2.75 s in a recorded game.
const BANNER_MS: i64 = 3_000;

/// How long a multikill clip holds after its last banner has gone.
const AFTER_BANNER_MS: i64 = 1_000;

/// When the banner for the last of a streak's multikills, at `times` in
/// order, leaves the screen. One banner shows at a time; a multikill that
/// comes while one is up waits for it, and a later one takes its place, so a
/// quick quadra shows DOUBLE KILL and then QUADRA KILL, never the triple.
fn banners_end(times: &[i64]) -> i64 {
    let mut shown_until = i64::MIN;
    let mut waiting = false;
    for &at in times {
        if waiting && shown_until <= at {
            shown_until += BANNER_MS;
            waiting = false;
        }
        if shown_until <= at {
            shown_until = at + BANNER_MS;
        } else {
            waiting = true;
        }
    }
    if waiting {
        shown_until += BANNER_MS;
    }
    shown_until
}

fn is_kill(event: &GameEvent) -> bool {
    event.kind == "ChampionKill"
}

fn killer_name(event: &GameEvent) -> Option<&str> {
    event.killer.as_ref().map(|k| k.name.as_str())
}

fn killer_side(event: &GameEvent) -> Option<Side> {
    event.killer.as_ref().map(|k| k.side)
}

/// Every moment the settings ask for, before merging.
fn moments(events: &[GameEvent], settings: &RecordingSettings) -> Vec<Moment> {
    let picks = &settings.clip_events;
    let before = i64::from(settings.seconds_before) * 1000;
    let after = i64::from(settings.seconds_after) * 1000;
    let around = |at: i64, kind, title: String| Moment {
        start_ms: at - before,
        end_ms: at + after,
        at_ms: at,
        kind,
        title,
        multikill_by: None,
    };
    let mut out = Vec::new();
    let mut streak = 0;
    for (i, event) in events.iter().enumerate() {
        let at = event.game_time_ms;
        match event.kind.as_str() {
            "Multikill" => {
                let Some(n) = event.kill_streak().filter(|n| *n >= 2) else {
                    continue;
                };
                let side = killer_side(event);
                let wanted_side = side == Some(Side::Me)
                    || (settings.ally_multikills && side == Some(Side::Ally));
                let (kind, name) = multikill(n);
                let wanted = match kind {
                    "doubleKill" => picks.double_kill,
                    "tripleKill" => picks.triple_kill,
                    "quadraKill" => picks.quadra_kill,
                    _ => picks.penta_kill,
                };
                if !wanted_side || !wanted {
                    continue;
                }
                // The clip opens on the streak's first kill: the n-th kill by
                // the same player counting back from this one
                let killer = killer_name(event);
                let first = events[..=i]
                    .iter()
                    .rev()
                    .filter(|e| is_kill(e) && killer_name(e) == killer && e.game_time_ms <= at)
                    .nth((n - 1) as usize)
                    .map_or(at, |e| e.game_time_ms);
                // The clip runs on a moment past the streak's last banner
                let streak: Vec<i64> = events[..=i]
                    .iter()
                    .filter(|e| {
                        e.kind == "Multikill"
                            && killer_name(e) == killer
                            && (first..=at).contains(&e.game_time_ms)
                    })
                    .map(|e| e.game_time_ms)
                    .collect();
                let title = if side == Some(Side::Ally) {
                    let who = killer.unwrap_or("Ally");
                    format!("{name} by {who}")
                } else {
                    name.to_owned()
                };
                out.push(Moment {
                    start_ms: first - before,
                    end_ms: (at + after).max(banners_end(&streak) + AFTER_BANNER_MS),
                    at_ms: at,
                    kind,
                    title,
                    multikill_by: Some(killer.unwrap_or_default().to_owned()),
                });
            }
            "Ace" if picks.ace => {
                let side = event.detail.get("acingSide").and_then(|s| s.as_str());
                let ours = side.map_or(killer_side(event).is_some_and(Side::is_friendly), |s| {
                    s == "ally" || s == "me"
                });
                if ours {
                    out.push(around(at, "ace", "Ace".into()));
                }
            }
            "FirstBlood" if picks.first_blood && killer_side(event) == Some(Side::Me) => {
                out.push(around(at, "firstBlood", "First blood".into()));
            }
            "Bookmark" if picks.bookmarks => {
                out.push(around(at, "bookmark", "Bookmark".into()));
            }
            "ChampionKill" => {
                if event.victim.as_ref().is_some_and(|v| v.side == Side::Me) {
                    streak = 0;
                    if picks.deaths {
                        out.push(around(at, "death", "Death".into()));
                    }
                } else if killer_side(event) == Some(Side::Me) {
                    streak += 1;
                    if streak == 5 && picks.kill_streak {
                        out.push(around(at, "killStreak", "Kill streak".into()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The clips to cut from a video of `duration_ms` whose clock sits
/// `offset_ms` after the game's (`video_ms = game_ms + offset_ms`): each
/// moment's window, clamped to the video, with overlapping or touching
/// windows merged into one clip named for the moments in it.
pub fn plan_clips(
    events: &[GameEvent],
    settings: &RecordingSettings,
    offset_ms: i64,
    duration_ms: u64,
) -> Vec<ClipWindow> {
    let length = duration_ms as i64;
    let mut placed: Vec<Moment> = moments(events, settings)
        .into_iter()
        .map(|m| Moment {
            start_ms: (m.start_ms + offset_ms).clamp(0, length),
            end_ms: (m.end_ms + offset_ms).clamp(0, length),
            at_ms: m.at_ms + offset_ms,
            ..m
        })
        // A moment the video doesn't show, only its tail or lead-in: the
        // recording started after it (the app opened mid-game) or ended before
        .filter(|m| (0..=length).contains(&m.at_ms) && m.end_ms > m.start_ms)
        .collect();
    placed.sort_by_key(|m| (m.start_ms, m.end_ms));

    let mut clips: Vec<Vec<Moment>> = Vec::new();
    for moment in placed {
        match clips.last_mut() {
            Some(clip) if moment.start_ms <= clip.iter().map(|m| m.end_ms).max().unwrap_or(0) => {
                clip.push(moment)
            }
            _ => clips.push(vec![moment]),
        }
    }
    clips.into_iter().map(merge).collect()
}

/// One clip from overlapping moments: their span, the best kind, and a title
/// that leads with the best moment and names each player's multikill once.
fn merge(mut moments: Vec<Moment>) -> ClipWindow {
    let start_ms = moments.iter().map(|m| m.start_ms).min().unwrap_or(0);
    let end_ms = moments.iter().map(|m| m.end_ms).max().unwrap_or(0);
    moments.sort_by_key(|m| std::cmp::Reverse(rank(m.kind)));
    let mut titles: Vec<String> = Vec::new();
    let mut multikills: Vec<&str> = Vec::new();
    for moment in &moments {
        if let Some(who) = &moment.multikill_by {
            if multikills.contains(&who.as_str()) {
                continue;
            }
            multikills.push(who);
        }
        if !titles.contains(&moment.title) {
            titles.push(moment.title.clone());
        }
    }
    ClipWindow {
        start_ms: start_ms as u64,
        end_ms: end_ms as u64,
        kind: moments[0].kind,
        title: titles.join(" + "),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::recording::events::EventActor;
    use crate::recording::settings::ClipEvents;

    fn actor(name: &str, side: Side) -> Option<EventActor> {
        Some(EventActor {
            name: name.into(),
            champion_id: Some(1),
            side,
        })
    }

    fn kill(seq: i64, seconds: f64, killer: (&str, Side), victim: (&str, Side)) -> GameEvent {
        GameEvent {
            seq,
            kind: "ChampionKill".into(),
            game_time_ms: (seconds * 1000.0) as i64,
            killer: actor(killer.0, killer.1),
            victim: actor(victim.0, victim.1),
            assisters: vec![],
            detail: json!({}),
        }
    }

    fn event(
        seq: i64,
        kind: &str,
        seconds: f64,
        killer: (&str, Side),
        detail: serde_json::Value,
    ) -> GameEvent {
        GameEvent {
            seq,
            kind: kind.into(),
            game_time_ms: (seconds * 1000.0) as i64,
            killer: actor(killer.0, killer.1),
            victim: None,
            assisters: vec![],
            detail,
        }
    }

    const ME: (&str, Side) = ("Me", Side::Me);
    const FRIEND: (&str, Side) = ("Friend", Side::Ally);
    const FOE: (&str, Side) = ("Foe", Side::Enemy);

    fn settings() -> RecordingSettings {
        RecordingSettings::default()
    }

    /// My triple kill: kills at 100, 104 and 109 s, with the feed's
    /// Multikill(2) and Multikill(3) after the second and third.
    fn triple() -> Vec<GameEvent> {
        vec![
            kill(1, 100.0, ME, FOE),
            kill(2, 104.0, ME, FOE),
            event(3, "Multikill", 104.0, ME, json!({"KillStreak": 2})),
            kill(4, 109.0, ME, FOE),
            event(5, "Multikill", 109.0, ME, json!({"KillStreak": 3})),
        ]
    }

    #[test]
    fn a_multikill_clip_opens_on_its_first_kill() {
        let clips = plan_clips(&triple(), &settings(), 0, 600_000);
        assert_eq!(
            clips,
            [ClipWindow {
                start_ms: 85_000,
                end_ms: 114_000,
                kind: "tripleKill",
                title: "Triple kill".into(),
            }]
        );
    }

    #[test]
    fn a_quick_multikill_clip_runs_on_past_its_banner() {
        // A recorded quadra: the double's banner held the screen, the triple
        // never showed, and QUADRA KILL came up as the double's went
        let events = vec![
            kill(1, 302.670, FRIEND, FOE),
            kill(2, 308.087, FRIEND, FOE),
            event(3, "Multikill", 308.087, FRIEND, json!({"KillStreak": 2})),
            kill(4, 308.754, FRIEND, FOE),
            event(5, "Multikill", 308.754, FRIEND, json!({"KillStreak": 3})),
            kill(6, 309.253, FRIEND, FOE),
            event(7, "Multikill", 309.253, FRIEND, json!({"KillStreak": 4})),
        ];
        let mut s = settings();
        s.ally_multikills = true;
        s.seconds_after = 1;
        let clips = plan_clips(&events, &s, 0, 600_000);
        // QUADRA KILL shows 311.087..314.087, and the clip holds a second
        assert_eq!(clips[0].end_ms, 315_087);
        // A longer wait after the kill than the banners needs no more
        s.seconds_after = 8;
        assert_eq!(plan_clips(&events, &s, 0, 600_000)[0].end_ms, 317_253);
    }

    #[test]
    fn banners_queue_one_at_a_time_and_the_latest_waiting_one_shows() {
        assert_eq!(banners_end(&[0]), 3_000);
        // Far apart, each shows as it comes
        assert_eq!(banners_end(&[0, 5_000]), 8_000);
        // The triple and quadra wait on the double; only the quadra shows
        assert_eq!(banners_end(&[0, 1_000, 2_000]), 6_000);
        // A penta after the waiting quadra has shown waits on it in turn
        assert_eq!(banners_end(&[0, 1_000, 2_000, 4_000]), 9_000);
    }

    #[test]
    fn the_double_inside_a_triple_merges_into_it_when_both_are_on() {
        let mut s = settings();
        s.clip_events.double_kill = true;
        let clips = plan_clips(&triple(), &s, 0, 600_000);
        assert_eq!(clips.len(), 1);
        assert_eq!((clips[0].start_ms, clips[0].kind), (85_000, "tripleKill"));
        assert_eq!(clips[0].title, "Triple kill");
    }

    #[test]
    fn overlapping_moments_merge_and_take_the_best_kind() {
        let mut events = triple();
        events.push(event(6, "Ace", 112.0, FRIEND, json!({"acingSide": "ally"})));
        events.push(event(7, "Ace", 400.0, FOE, json!({"acingSide": "enemy"})));
        let clips = plan_clips(&events, &settings(), 0, 600_000);
        assert_eq!(clips.len(), 1, "the enemy's ace is not ours");
        assert_eq!((clips[0].start_ms, clips[0].end_ms), (85_000, 117_000));
        assert_eq!(clips[0].kind, "tripleKill");
        assert_eq!(clips[0].title, "Triple kill + Ace");
    }

    #[test]
    fn windows_sit_on_the_video_clock_and_are_clamped_to_the_video() {
        // The video began 90 s into the game, and is 20 s long
        let clips = plan_clips(&triple(), &settings(), -90_000, 20_000);
        assert_eq!((clips[0].start_ms, clips[0].end_ms), (0, 20_000));
        // A moment wholly outside the video makes no clip
        assert!(plan_clips(&triple(), &settings(), -200_000, 60_000).is_empty());
        // Nor one whose kill came before the video, with only its tail in it:
        // the app opened mid-game 1 s after the triple
        assert!(plan_clips(&triple(), &settings(), -110_000, 60_000).is_empty());
    }

    #[test]
    fn allies_multikills_only_with_the_toggle() {
        let events = vec![
            kill(1, 50.0, FRIEND, FOE),
            kill(2, 52.0, FRIEND, FOE),
            kill(3, 53.0, FRIEND, FOE),
            event(4, "Multikill", 53.0, FRIEND, json!({"KillStreak": 3})),
            event(5, "Multikill", 60.0, FOE, json!({"KillStreak": 5})),
        ];
        assert!(plan_clips(&events, &settings(), 0, 600_000).is_empty());
        let mut s = settings();
        s.ally_multikills = true;
        let clips = plan_clips(&events, &s, 0, 600_000);
        assert_eq!(clips.len(), 1, "never the enemy's penta");
        assert_eq!(clips[0].title, "Triple kill by Friend");
        assert_eq!(clips[0].start_ms, 35_000);
    }

    #[test]
    fn deaths_first_blood_bookmarks_and_streaks_follow_their_switches() {
        let mut events = vec![
            event(1, "FirstBlood", 60.0, ME, json!({})),
            kill(2, 60.0, ME, FOE),
            kill(3, 200.0, FOE, ME),
            event(4, "Bookmark", 300.0, ME, json!({})),
        ];
        // Five kills in a row without dying, from 400 s
        for i in 0..5 {
            events.push(kill(10 + i, 400.0 + 60.0 * i as f64, ME, FOE));
        }
        let none = ClipEvents {
            double_kill: false,
            triple_kill: false,
            quadra_kill: false,
            penta_kill: false,
            ace: false,
            first_blood: false,
            kill_streak: false,
            deaths: false,
            bookmarks: false,
        };
        let mut s = settings();
        s.clip_events = none.clone();
        assert!(plan_clips(&events, &s, 0, 900_000).is_empty());
        s.clip_events = ClipEvents {
            first_blood: true,
            deaths: true,
            bookmarks: true,
            kill_streak: true,
            ..none
        };
        let kinds: Vec<_> = plan_clips(&events, &s, 0, 900_000)
            .into_iter()
            .map(|c| (c.kind, c.start_ms))
            .collect();
        // The streak's fifth kill is the one after the death: kills at 400..640 s
        assert_eq!(
            kinds,
            [
                ("firstBlood", 45_000),
                ("death", 185_000),
                ("bookmark", 285_000),
                ("killStreak", 625_000),
            ]
        );
    }

    #[test]
    fn seconds_before_and_after_come_from_the_settings() {
        let mut s = settings();
        s.seconds_before = 3;
        s.seconds_after = 10;
        let events = vec![event(1, "Bookmark", 50.0, ME, json!({}))];
        let clips = plan_clips(&events, &s, 1_000, 600_000);
        assert_eq!((clips[0].start_ms, clips[0].end_ms), (48_000, 61_000));
    }
}
