//! Legal actions over the real server-generated board; no injected outcome.
use super::*;

pub(in crate::services) async fn lose(client: &mut Client) {
    let character = client.session.int("charid").unwrap();
    for _ in 0..512 {
        let coord = {
            let all = games();
            let Some(game) = all.get(&character) else { return };
            game.tiles.values().filter(|tile| tile.kind != TYPE_CORE)
                .filter(|tile| (!tile.hidden && tile.hostile()) || (tile.hidden && game.flippable(tile.coord)))
                .max_by_key(|tile| (!tile.hidden && tile.hostile(), tile.kind == TYPE_DEFENSESOFTWARE, tile.strength))
                .map(|tile| tile.coord).expect("generated board must expose a non-core action before the virus dies")
        };
        let args = [Value::tuple([Value::Int(coord.0), Value::Int(coord.1)])];
        dispatch(client, &Call { request: None, service:"hackingMgr", method:"ClickedOnTile", args:&args,
            kwargs:&Value::None, bound:false, bind_params:None }).await.unwrap().unwrap();
    }
    panic!("the real low-strength analyzer did not lose its generated board");
}
