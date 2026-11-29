//! `game_events`: every event the running game's live feed reports, kept for
//! every game the app watches, recording or not. The live poll hands each
//! `allgamedata` answer here ([`ingest`]); the scoreboard timeline, the clip
//! planner and the viewer's markers read it back ([`game_events`]).

use std::collections::HashMap;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::commands::live::LivePlayer;

/// Bookmarks share the table with the feed's events, numbered from here so
/// they never collide with Riot's EventIDs.
pub const BOOKMARK_SEQ_BASE: i64 = 1_000_000;
pub const BOOKMARK_KIND: &str = "Bookmark";

/// How an actor relates to the app's player. Minions and turrets take their
/// team's side; monsters are neutral.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Me,
    Ally,
    Enemy,
    Neutral,
}

impl Side {
    fn as_str(self) -> &'static str {
        match self {
            Self::Me => "me",
            Self::Ally => "ally",
            Self::Enemy => "enemy",
            Self::Neutral => "neutral",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "me" => Self::Me,
            "ally" => Self::Ally,
            "enemy" => Self::Enemy,
            _ => Self::Neutral,
        }
    }

    /// Me or an ally.
    pub fn is_friendly(self) -> bool {
        matches!(self, Self::Me | Self::Ally)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EventActor {
    /// As the feed wrote it: a player's name, or `Minion_T100...`, `Turret_...`, `SRU_...`
    pub name: String,
    /// The champion when the actor is a player
    pub champion_id: Option<i64>,
    pub side: Side,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct GameEvent {
    pub seq: i64,
    /// The feed's EventName (`ChampionKill`, `Multikill`, `Ace`, `FirstBlood`,
    /// `TurretKilled`, ...) or `Bookmark`
    pub kind: String,
    pub game_time_ms: i64,
    /// The killer; for `Ace` the acer, for `FirstBlood` the recipient
    pub killer: Option<EventActor>,
    pub victim: Option<EventActor>,
    pub assisters: Vec<EventActor>,
    /// The feed's own fields (`KillStreak`, `AcingTeam`, `TurretKilled`, ...)
    #[ts(type = "Record<string, unknown>")]
    pub detail: Value,
}

impl GameEvent {
    /// A multikill's streak length (2 for a double kill).
    pub fn kill_streak(&self) -> Option<i64> {
        self.detail.get("KillStreak").and_then(Value::as_i64)
    }
}

/// The game's players by every name the feed may use for them.
struct Roster {
    by_name: HashMap<String, (i64, i64, bool)>,
    my_team: Option<i64>,
}

impl Roster {
    fn new(players: &[LivePlayer]) -> Self {
        let mut by_name = HashMap::new();
        let mut my_team = None;
        for player in players {
            let entry = (player.champion_id.0 as i64, player.team_id, player.is_self);
            if player.is_self {
                my_team = Some(player.team_id);
            }
            by_name.insert(player.name.to_lowercase(), entry);
            if let Some(tag) = &player.tag_line {
                by_name.insert(format!("{}#{tag}", player.name).to_lowercase(), entry);
            }
        }
        Self { by_name, my_team }
    }

    fn side_of_team(&self, team: i64) -> Side {
        match self.my_team {
            Some(mine) if mine == team => Side::Ally,
            Some(_) => Side::Enemy,
            None => Side::Neutral,
        }
    }

    fn actor(&self, name: &str) -> EventActor {
        let lower = name.to_lowercase();
        let found = self.by_name.get(&lower).or_else(|| {
            lower
                .split('#')
                .next()
                .and_then(|game_name| self.by_name.get(game_name))
        });
        let (champion_id, side) = match found {
            Some((champion, _, true)) => (Some(*champion).filter(|id| *id > 0), Side::Me),
            Some((champion, team, false)) => (
                Some(*champion).filter(|id| *id > 0),
                self.side_of_team(*team),
            ),
            None => (
                None,
                structure_team(name).map_or(Side::Neutral, |t| self.side_of_team(t)),
            ),
        };
        EventActor {
            name: name.to_owned(),
            champion_id,
            side,
        }
    }
}

/// The team a minion or turret fights for, from its name: `Minion_T100L...`,
/// `Turret_T2_C_05_A` (T1 is blue, 100; T2 is red, 200).
fn structure_team(name: &str) -> Option<i64> {
    let rest = name
        .strip_prefix("Minion_T")
        .or_else(|| name.strip_prefix("Turret_T"))?;
    match rest.as_bytes() {
        [b'1', b'0', b'0', ..] | [b'1', b'_', ..] => Some(100),
        [b'2', b'0', b'0', ..] | [b'2', b'_', ..] => Some(200),
        _ => None,
    }
}

fn team_of(name: &str) -> Option<i64> {
    match name {
        "ORDER" => Some(100),
        "CHAOS" => Some(200),
        _ => None,
    }
}

/// The feed's events in storable form. `players` is the scoreboard the same
/// answer produced, which knows champions, teams and who the app's player is.
pub fn parse_events(feed: &[Value], players: &[LivePlayer]) -> Vec<GameEvent> {
    let roster = Roster::new(players);
    feed.iter()
        .filter_map(|event| parse_event(event, &roster))
        .collect()
}

fn parse_event(event: &Value, roster: &Roster) -> Option<GameEvent> {
    let seq = event.get("EventID")?.as_i64()?;
    let kind = event.get("EventName")?.as_str()?.to_owned();
    let time = event
        .get("EventTime")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let name = |key: &str| {
        event
            .get(key)
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
    };
    let killer_key = match kind.as_str() {
        "Ace" => "Acer",
        // The feed's own field; older clients wrote "Recorder"
        "FirstBlood" => {
            if name("Recipient").is_some() {
                "Recipient"
            } else {
                "Recorder"
            }
        }
        _ => "KillerName",
    };
    let killer = name(killer_key).map(|n| roster.actor(n));
    let victim = name("VictimName").map(|n| roster.actor(n));
    let assisters = event
        .get("Assisters")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(|n| roster.actor(n))
                .collect()
        })
        .unwrap_or_default();
    let mut detail = serde_json::Map::new();
    if let Some(fields) = event.as_object() {
        for (key, value) in fields {
            let stored_elsewhere = matches!(
                key.as_str(),
                "EventID" | "EventName" | "EventTime" | "KillerName" | "VictimName" | "Assisters"
            ) || key == killer_key;
            if !stored_elsewhere {
                detail.insert(key.clone(), value.clone());
            }
        }
    }
    // An ace's side is the team that aced, which the acer's own side says
    // unless the acer is a minion or unknown
    if kind == "Ace"
        && let Some(team) = name("AcingTeam").and_then(team_of)
    {
        detail.insert(
            "acingSide".into(),
            roster.side_of_team(team).as_str().into(),
        );
    }
    Some(GameEvent {
        seq,
        kind,
        game_time_ms: (time * 1000.0).round() as i64,
        killer,
        victim,
        assisters,
        detail: Value::Object(detail),
    })
}

/// Writes the events this table doesn't hold yet. The feed repeats every
/// event on every poll, so a repeat is ignored by its key.
pub fn store_events(
    conn: &Connection,
    game_id: i64,
    events: &[GameEvent],
) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare_cached(
        "INSERT OR IGNORE INTO game_events
           (game_id, seq, kind, game_time_ms, killer, killer_champion_id, killer_side,
            victim, victim_champion_id, victim_side, assisters_json, detail_json)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?;
    let mut added = 0;
    for event in events {
        let actor = |a: &Option<EventActor>| {
            a.as_ref()
                .map(|a| (a.name.clone(), a.champion_id, a.side.as_str()))
        };
        let (killer, victim) = (actor(&event.killer), actor(&event.victim));
        added += stmt.execute(params![
            game_id,
            event.seq,
            event.kind,
            event.game_time_ms,
            killer.as_ref().map(|k| &k.0),
            killer.as_ref().and_then(|k| k.1),
            killer.as_ref().map(|k| k.2),
            victim.as_ref().map(|v| &v.0),
            victim.as_ref().and_then(|v| v.1),
            victim.as_ref().map(|v| v.2),
            serde_json::to_string(&event.assisters).unwrap_or_else(|_| "[]".into()),
            event.detail.to_string(),
        ])?;
    }
    Ok(added)
}

/// One game's events in game-time order.
pub fn game_events(conn: &Connection, game_id: i64) -> rusqlite::Result<Vec<GameEvent>> {
    let mut stmt = conn.prepare_cached(
        "SELECT seq, kind, game_time_ms, killer, killer_champion_id, killer_side,
                victim, victim_champion_id, victim_side, assisters_json, detail_json
         FROM game_events WHERE game_id = ? ORDER BY game_time_ms, seq",
    )?;
    let rows = stmt.query_map([game_id], |row| {
        let actor = |name: usize| -> rusqlite::Result<Option<EventActor>> {
            Ok(row.get::<_, Option<String>>(name)?.map(|n| EventActor {
                name: n,
                champion_id: row.get(name + 1).ok().flatten(),
                side: Side::parse(
                    &row.get::<_, Option<String>>(name + 2)
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                ),
            }))
        };
        Ok(GameEvent {
            seq: row.get(0)?,
            kind: row.get(1)?,
            game_time_ms: row.get(2)?,
            killer: actor(3)?,
            victim: actor(6)?,
            assisters: serde_json::from_str(&row.get::<_, String>(9)?).unwrap_or_default(),
            detail: serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or(Value::Null),
        })
    })?;
    rows.collect()
}

/// Remembers how far each game's feed has been stored, so a poll writes only
/// what is new and the database sees one statement per new event.
#[derive(Default)]
pub struct EventLog {
    stored: std::sync::Mutex<Option<(i64, i64)>>,
}

impl EventLog {
    /// Stores `feed`'s new events for `game_id`. Never fails the poll: an
    /// error is the caller's to log.
    pub fn ingest(
        &self,
        conn: &Connection,
        game_id: i64,
        feed: &[Value],
        players: &[LivePlayer],
    ) -> rusqlite::Result<()> {
        let mut stored = self.stored.lock().expect("event log lock");
        let high = match *stored {
            Some((game, seq)) if game == game_id => seq,
            _ => -1,
        };
        let fresh: Vec<Value> = feed
            .iter()
            .filter(|e| {
                e.get("EventID")
                    .and_then(Value::as_i64)
                    .is_some_and(|id| id > high)
            })
            .cloned()
            .collect();
        if fresh.is_empty() {
            return Ok(());
        }
        let events = parse_events(&fresh, players);
        store_events(conn, game_id, &events)?;
        let top = events.iter().map(|e| e.seq).max().unwrap_or(high);
        *stored = Some((game_id, top.max(high)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::js_arg::JsNumber;

    fn player(name: &str, tag: &str, champion: f64, team: i64, me: bool) -> LivePlayer {
        LivePlayer {
            key: name.into(),
            name: name.into(),
            tag_line: Some(tag.into()),
            puuid: None,
            champion_id: JsNumber(champion),
            champion_name: String::new(),
            team_id: team,
            is_self: me,
            is_bot: false,
            level: JsNumber(1.0),
            kills: JsNumber(0.0),
            deaths: JsNumber(0.0),
            assists: JsNumber(0.0),
            creep_score: JsNumber(0.0),
            items: Vec::new(),
            is_dead: false,
            respawn_timer: JsNumber(0.0),
            spell1_id: None,
            spell2_id: None,
            champion_record: None,
            overall_record: None,
            games_with_us: 0,
            friend_key: None,
        }
    }

    fn roster() -> Vec<LivePlayer> {
        vec![
            player("Me", "EUW", 103.0, 100, true),
            player("Friend", "NA1", 22.0, 100, false),
            player("Foe", "KR", 238.0, 200, false),
        ]
    }

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::db::migrations::RECORDING_TABLES)
            .unwrap();
        conn
    }

    #[test]
    fn resolves_players_minions_turrets_and_monsters_to_sides() {
        let feed = [
            json!({"EventID": 3, "EventName": "ChampionKill", "EventTime": 61.25,
                   "KillerName": "Me", "VictimName": "Foe#KR", "Assisters": ["Friend"]}),
            json!({"EventID": 4, "EventName": "ChampionKill", "EventTime": 70.0,
                   "KillerName": "Minion_T200L1S01N0003", "VictimName": "Friend", "Assisters": []}),
            json!({"EventID": 5, "EventName": "ChampionKill", "EventTime": 71.0,
                   "KillerName": "Turret_T1_C_07_A", "VictimName": "Foe", "Assisters": []}),
            json!({"EventID": 6, "EventName": "ChampionKill", "EventTime": 72.0,
                   "KillerName": "SRU_Baron17.1.1", "VictimName": "Me", "Assisters": []}),
        ];
        let events = parse_events(&feed, &roster());
        let killer = |i: usize| events[i].killer.clone().unwrap();
        assert_eq!(events[0].game_time_ms, 61_250);
        assert_eq!(killer(0).side, Side::Me);
        assert_eq!(killer(0).champion_id, Some(103));
        let victim = events[0].victim.clone().unwrap();
        assert_eq!((victim.side, victim.champion_id), (Side::Enemy, Some(238)));
        assert_eq!(events[0].assisters[0].side, Side::Ally);
        assert_eq!((killer(1).side, killer(1).champion_id), (Side::Enemy, None));
        assert_eq!(killer(2).side, Side::Ally);
        assert_eq!(killer(3).side, Side::Neutral);
        assert_eq!(events[3].victim.clone().unwrap().side, Side::Me);
    }

    #[test]
    fn keeps_the_feeds_own_fields_and_names_the_acing_side() {
        let feed = [
            json!({"EventID": 9, "EventName": "Multikill", "EventTime": 100.0,
                   "KillerName": "Me", "KillStreak": 3}),
            json!({"EventID": 10, "EventName": "Ace", "EventTime": 101.0,
                   "Acer": "Friend", "AcingTeam": "ORDER"}),
            json!({"EventID": 11, "EventName": "FirstBlood", "EventTime": 50.0, "Recipient": "Foe"}),
        ];
        let events = parse_events(&feed, &roster());
        assert_eq!(events[0].kill_streak(), Some(3));
        assert_eq!(events[1].killer.clone().unwrap().name, "Friend");
        assert_eq!(events[1].detail["acingSide"], "ally");
        assert_eq!(events[2].killer.clone().unwrap().side, Side::Enemy);
    }

    #[test]
    fn stores_each_event_once_and_reads_them_back_in_time_order() {
        let conn = conn();
        let log = EventLog::default();
        let feed = vec![
            json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.02}),
            json!({"EventID": 2, "EventName": "ChampionKill", "EventTime": 90.0,
                   "KillerName": "Foe", "VictimName": "Me", "Assisters": ["Foe"]}),
            json!({"EventID": 1, "EventName": "FirstBlood", "EventTime": 89.0, "Recipient": "Foe"}),
        ];
        log.ingest(&conn, 7, &feed, &roster()).unwrap();
        log.ingest(&conn, 7, &feed, &roster()).unwrap();
        // A second process that never saw the first poll repeats it harmlessly
        store_events(&conn, 7, &parse_events(&feed, &roster())).unwrap();
        let events = game_events(&conn, 7).unwrap();
        assert_eq!(
            events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(events[2], parse_events(&feed[1..2], &roster())[0]);
        assert!(game_events(&conn, 8).unwrap().is_empty());
    }

    #[test]
    fn an_event_without_an_id_or_name_is_skipped() {
        let feed = [json!({"EventName": "ChampionKill"}), json!({"EventID": 1})];
        assert!(parse_events(&feed, &roster()).is_empty());
    }
}
