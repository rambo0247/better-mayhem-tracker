//! Game recording: the events each game's live feed reported.

use tauri::Runtime;

use super::{CommandResult, Ctx, Domain, whole};
use crate::db;
use crate::js_arg::Js;
use crate::recording::events::{self, GameEvent};

pub struct Hooks;
impl Domain for Hooks {}

pub async fn get_game_events<R: Runtime>(
    ctx: Ctx<R>,
    game_id: Js<i64>,
) -> CommandResult<Vec<GameEvent>> {
    let game_id = whole(&game_id)?;
    db::run(&ctx, move |conn| events::game_events(conn, game_id)).await
}
