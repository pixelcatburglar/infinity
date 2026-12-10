//! Legal clicks on the sole generated board; never inserts or edits game state.
use super::*;

/// Walk a minimum-defense path to the core, using only legal revealed/frontier clicks.
/// Returning a terminal error leaves the real Won board available for Quit retry.
pub(in crate::services) async fn win(client: &mut Client) -> Result<(), CallError> {
    drive(client,false).await.map(|_| ())
}

/// Stop with a real revealed core one ordinary attack away from victory.
/// A random board loss returns false, allowing another lawful analyzer attempt.
pub(in crate::services) async fn ready(client: &mut Client) -> Result<bool, CallError> {
    drive(client,true).await
}

async fn drive(client: &mut Client, before_terminal: bool) -> Result<bool, CallError> {
    let character = client.session.int("charid").unwrap();
    for _ in 0..1024 {
        let coord = {
            let all = games();
            let Some(game) = all.get(&character) else { return Ok(false) };
            if matches!(game.terminal, Some(Outcome::Lost)) { panic!("legal analyzer lost before reaching the core"); }
            let core = game.tiles.values().find(|t| t.kind == TYPE_CORE).expect("generated core").coord;
            if before_terminal && !game.tiles[&core].hidden && game.tiles[&core].coherence <= game.strength {
                return Ok(true);
            }
            // Dijkstra prefers clear corridors over defenses; hidden topology is read
            // solely to choose player inputs, not to reveal or mutate a tile.
            let mut costs = HashMap::from([(core, 0_i64)]);
            let mut todo = vec![core];
            while !todo.is_empty() {
                let index = (0..todo.len()).min_by_key(|&i| costs[&todo[i]]).unwrap();
                let at = todo.swap_remove(index);
                let tile = &game.tiles[&at];
                let cost = costs[&at] + 1 + if tile.hostile() { tile.coherence } else { 0 };
                for next in neighbours(at).into_iter().filter(|n| game.tiles.contains_key(n)) {
                    if costs.get(&next).is_none_or(|old| cost < *old) {
                        costs.insert(next, cost);
                        todo.push(next);
                    }
                }
            }
            game.tiles.values().filter(|tile|
                (!tile.hidden && tile.hostile()) || (tile.hidden && game.flippable(tile.coord)))
                .min_by_key(|tile| (costs[&tile.coord], tile.coord)).expect("legal path to core").coord
        };
        let args = [Value::tuple([Value::Int(coord.0), Value::Int(coord.1)])];
        dispatch(client, &Call { request: None, service: "hackingMgr", method: "ClickedOnTile", args: &args,
            kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap()?;
    }
    panic!("generated board did not terminate within legal turn budget");
}
