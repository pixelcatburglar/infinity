//! Persistent and actor assertions shared by the three real player-flow groups.
//! These reads observe business results; they never repair or inject lifecycle rows.
use crate::{client::Client, db::Db, space::World};
use infinity_storage::dao::abyssal::{self as dao, types::{MemberState, RunState}};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Assets {
    pub rows: Vec<(i64, i32, i64, i32, i64, bool)>,
    pub conditions: Vec<(i64, i32, f64, i64)>,
    pub charges: Vec<(i64,i32,i32,i64)>,
    pub wallets: Vec<(i64,String)>,
}

impl Assets {
    pub async fn read(db: &Db, character: i64) -> Self {
        let rows = db.query("SELECT item_id,type_id,location_id,flag_id,quantity,singleton FROM game.items WHERE owner_id=$1 ORDER BY item_id", &[&character]).await.unwrap()
            .iter().map(|r| (r.get("item_id"), r.get("type_id"), r.get("location_id"), r.get("flag_id"), r.get("quantity"), r.get("singleton"))).collect();
        let conditions = db.query("SELECT a.item_id,a.attribute_id,a.value,a.updated_at FROM game.item_attributes a JOIN game.items i ON i.item_id=a.item_id WHERE i.owner_id=$1 ORDER BY a.item_id,a.attribute_id", &[&character]).await.unwrap()
            .iter().map(|r| (r.get("item_id"),r.get("attribute_id"),r.get("value"),r.get("updated_at"))).collect();
        let charges=db.query("SELECT c.ship_id,c.flag_id,c.type_id,c.quantity FROM game.module_charges c JOIN game.items i ON i.item_id=c.ship_id WHERE i.owner_id=$1 ORDER BY c.ship_id,c.flag_id",&[&character]).await.unwrap()
            .iter().map(|r|(r.get("ship_id"),r.get("flag_id"),r.get("type_id"),r.get("quantity"))).collect();
        let wallets=vec![(character,infinity_storage::dao::wallets::characters::balance(db,character).await.unwrap().decimal())];
        Self { rows, conditions, charges, wallets }
    }
    pub fn at_origin(mut self, ship: i64, origin: i64) -> Self {
        let row = self.rows.iter_mut().find(|r| r.0 == ship).expect("surviving hull exists before evacuation");
        row.2 = origin;
        self
    }
}

pub(super) async fn member(client: &Client, run: i64, room: i64) {
    let character = client.session.int("charid").unwrap();
    let ship = client.session.int("shipid").unwrap();
    let m = dao::members::get(&client.db, run, character).await.unwrap().unwrap();
    assert_eq!((m.state,m.room,m.ship_id), (MemberState::Inside,Some(room),ship));
    let rooms = dao::rooms::list(&client.db,run).await.unwrap();
    assert_eq!(rooms.len(),3);
    let system = rooms.iter().find(|r|r.room==room).unwrap().system_id;
    assert_eq!(client.session.int("solarsystemid2"),Some(system));
    assert_eq!(client.session.int("solarsystemid"),Some(system));
    let location = infinity_storage::dao::characters::ship::current(&client.db,character).await.unwrap().unwrap();
    assert_eq!((location.ship,location.system,location.station),(Some(ship),Some(system),None));
    assert_eq!(client.world.with(system,move |s|s.pilot_ball(character).map(|b|b.id)).await.flatten(),Some(ship));
    let leases = dao::leases::list(&client.db,run).await.unwrap();
    assert_eq!(leases.len(),3);
    assert_eq!(leases.iter().map(|l|l.system_id).collect::<std::collections::BTreeSet<_>>().len(),3);
}

pub(super) async fn terminal(db: &Db, run: i64, state: RunState) {
    let r = dao::runs::get(db,run).await.unwrap().unwrap();
    assert_eq!(r.state,state);
    assert!(r.finished_at.is_some());
    assert!(!r.entrance_open);
    assert!(dao::members::list(db,run).await.unwrap().iter().all(|m|m.state!=MemberState::Inside));
    assert!(dao::leases::list(db,run).await.unwrap().is_empty(),"all three leases reclaimed only after settlement");
}

pub(super) async fn full_loss(db: &Db, world: &Arc<World>, run: i64, character: i64, ship: i64, implant: i64, home: i64) {
    let m=dao::members::get(db,run,character).await.unwrap().unwrap();
    assert_eq!(m.state,MemberState::Lost);
    assert_eq!(m.ship_id,ship);
    assert!(m.finished_at.is_some());
    let hulls=infinity_storage::dao::items::loading::load_items(db,infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.unwrap();
    if let Some(hull)=hulls.first() {
        use infinity_storage::dao::repairable_ship::{self as recovery,ItemId,RecoveryGroupId};
        assert_eq!(recovery::escrow_beneficiary(db,ItemId::new(ship).unwrap()).await.unwrap(),Some(character),
            "a retained lost hull must be in authoritative recovery custody, not usable inventory");
        let group=recovery::get_group(db,RecoveryGroupId::new(hull.location_id).unwrap()).await.unwrap().unwrap();
        assert_eq!(group.loss_id,Some(ship),"recovery custody belongs to this original hull loss");
    }
    assert!(infinity_storage::dao::items::brain::get(db,character,implant).await.unwrap().is_none(),"active body implant was destroyed in hull settlement");
    let location=infinity_storage::dao::characters::ship::current(db,character).await.unwrap().unwrap();
    assert_eq!(location.station,Some(home),"medical home, not an escape capsule in the Abyss");
    let replacement=location.ship.unwrap();
    assert_ne!(replacement,ship);
    let rows=infinity_storage::dao::items::loading::load_items(db,infinity_storage::dao::items::loading::ItemQuery::Id(replacement)).await.unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0].location_id,home);
    assert_eq!(rows[0].type_id,infinity_core::consts::TYPE_CAPSULE);
    for room in dao::rooms::list(db,run).await.unwrap() {
        assert!(world.ball(room.system_id,ship).await.is_none());
        assert!(world.ball(room.system_id,replacement).await.is_none(),"no postcommit escape capsule");
    }
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await.unwrap().get::<_,i64>("n"),1,"one authoritative hull loss");
    terminal(db,run,RunState::Lost).await;
}
