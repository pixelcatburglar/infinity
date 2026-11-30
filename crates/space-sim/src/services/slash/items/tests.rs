//! Real slash item scenarios use shared live-pilot fixtures and RPC dispatch.
use super::*;
mod unfit;

#[test]
fn ammunition_requires_matching_group_and_optional_size() {
    let weapon = |attribute| match attribute {
        604 => Some(42.0),
        CHARGE_SIZE => Some(2.0),
        _ => None,
    };
    assert!(charge_compatible(42, Some(2.0), weapon));
    assert!(!charge_compatible(43, Some(2.0), weapon));
    assert!(!charge_compatible(42, Some(1.0), weapon));
    assert!(!charge_compatible(42, None, weapon));
    assert!(charge_compatible(42, None, |attribute| (attribute == 604).then_some(42.0)));
}

#[test]
fn quantities_must_be_positive_and_fit_i32() {
    let parse = |text: &str| {
        let values = [text.to_string()];
        positive(&Args::new(&values), 0)
    };
    assert!(matches!(parse("1"), Ok(1)));
    assert!(parse("0").is_err());
    assert!(parse("-1").is_err());
    assert!(parse("2147483648").is_err());
    assert!(parse("x").is_err());
}

use infinity_core::consts::{CATEGORY_MATERIAL, FILETIME_SECOND, FLAG_FLEET_HANGAR, ROLE_GML};
use marshal::Value;
use crate::services::slash::tests::support::{register_online, rpc};

struct JetcanFixture {
    pilot: crate::services::drones::tests::fixture::Fixture,
    cargo_type: i32,
    notices: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
}

impl JetcanFixture {
    async fn new() -> Self {
        let mut pilot = crate::services::drones::tests::fixture::Fixture::real_system().await;
        let system = pilot.sde.map.system(pilot.system).unwrap();
        pilot.db.execute("UPDATE game.characters SET constellation_id=$2, region_id=$3 WHERE character_id=$1",
            &[&pilot.owner, &system.constellation_id.unwrap(), &system.region_id.unwrap()]).await.unwrap();
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        crate::services::tests::fixture::start_content_host(&config, &pilot.db, &pilot.sde, &pilot.world).await;
        pilot.client.login.role = ROLE_GML;
        pilot.client.session.apply(vec![("userid", Value::Int(pilot.account))]);
        let online = infinity_core::session::OnlineSession::from_session(&pilot.client.session).unwrap();
        let notices = register_online(&pilot.world, online);
        let cargo_type = pilot.sde.types.iter().find(|ty| ty.published == Some(true)
            && ty.category_id == Some(CATEGORY_MATERIAL) && pilot.sde.is_tradable(ty.type_id)
            && ty.volume.is_some_and(|volume| volume > 0.0 && volume < 1.0)).unwrap().type_id;
        Self { pilot, cargo_type, notices }
    }

    async fn item(&self, quantity: i64, flag: i32, name: &str) -> i64 {
        let ship = self.pilot.client.session.int("shipid").unwrap();
        self.pilot.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton,name,custom_info) VALUES($1,$2,$3,$4,$5,false,$6,$6) RETURNING item_id",
            &[&self.cargo_type, &self.pilot.owner, &ship, &flag, &quantity, &name]).await.unwrap().get("item_id")
    }

    async fn roots(&self) -> Vec<infinity_storage::dao::items::space_items::SpaceItem> {
        let ids: Vec<i64> = self.pilot.db.query("SELECT item_id FROM game.items WHERE owner_id=$1 AND type_id=$2 ORDER BY item_id",
            &[&self.pilot.owner, &infinity_core::consts::TYPE_CARGO_CONTAINER]).await.unwrap()
            .iter().map(|row| row.get("item_id")).collect();
        let mut roots = Vec::new();
        for id in ids { roots.push(infinity_storage::dao::items::space_items::get(&self.pilot.db, id).await.unwrap().unwrap()); }
        roots
    }

    async fn cargo(&self, location: i64) -> Vec<(i64, i64, bool, Option<String>, Option<String>)> {
        self.pilot.db.query("SELECT item_id,quantity,singleton,name,custom_info FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3 AND flag_id=$4 ORDER BY item_id",
            &[&self.pilot.owner, &location, &self.cargo_type, &FLAG_CARGO]).await.unwrap().iter()
            .map(|row| (row.get("item_id"), row.get("quantity"), row.get("singleton"), row.get("name"), row.get("custom_info"))).collect()
    }

    async fn cleanup(self) {
        let deployments: Vec<i64> = self.roots().await.iter().map(|root| root.deployment_id).collect();
        self.pilot.db.execute("DELETE FROM game.jobs WHERE kind='deployable-lifecycle' AND (payload::jsonb->>'deployment_id')::bigint=ANY($1)", &[&deployments]).await.unwrap();
        self.pilot.db.execute("DELETE FROM game.space_item_state WHERE deployment_id=ANY($1)", &[&deployments]).await.unwrap();
        self.pilot.cleanup().await;
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn jetcan_multistack_preserves_metadata_and_gm_has_no_cooldown() {
    let mut b = JetcanFixture::new().await;
    let result = crate::tests::catch_scenario(Box::pin(async {
        let ship = b.pilot.client.session.int("shipid").unwrap();
        let first = b.item(2, FLAG_CARGO, "first cargo").await;
        let last = b.item(3, FLAG_CARGO, "last cargo").await;
        let help = rpc(&mut b.pilot.client, "/help").await.unwrap();
        assert!(help.as_text().unwrap().contains("/jetcan"));
        let line = format!("/jetcan {} 4", b.cargo_type);
        rpc(&mut b.pilot.client, &line).await.unwrap();
        let roots = b.roots().await;
        assert_eq!(roots.len(), 1);
        let root = &roots[0];
        assert_eq!(root.expires_at - root.deployed_at, 7200 * FILETIME_SECOND);
        let cargo = b.cargo(root.item_id).await;
        assert_eq!(cargo.len(), 2);
        assert_eq!(cargo[0], (first, 2, false, Some("first cargo".into()), Some("first cargo".into())));
        assert_ne!(cargo[1].0, last);
        assert_eq!((cargo[1].1, cargo[1].2, cargo[1].3.as_deref(), cargo[1].4.as_deref()),
            (2, false, Some("last cargo"), Some("last cargo")));
        assert_eq!(b.cargo(ship).await, vec![(last, 1, false, Some("last cargo".into()), Some("last cargo".into()))]);
        let rights = infinity_storage::dao::items::loot_rights::get(&b.pilot.db, root.item_id).await.unwrap().unwrap();
        assert_eq!(rights.rights.owner, b.pilot.owner);
        assert!(b.pilot.world.ball(b.pilot.system, root.item_id).await.is_some());
        let line = format!("/jetcan {}", b.cargo_type);
        rpc(&mut b.pilot.client, &line).await.unwrap();
        let after = b.roots().await;
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].item_id, root.item_id);
        assert_eq!(after[0].expires_at, root.expires_at);
        assert_ne!(after[1].item_id, root.item_id);
        assert_eq!(after[1].expires_at - after[1].deployed_at, 7200 * FILETIME_SECOND);
        assert_eq!(b.cargo(after[1].item_id).await, vec![(last, 1, false, Some("last cargo".into()), Some("last cargo".into()))]);
        assert!(b.cargo(ship).await.is_empty());
        assert!(std::iter::from_fn(|| b.notices.try_recv().ok()).any(|(name, _)| name == "OnItemChange"));
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn jetcan_insufficient_cargo_and_non_gm_leave_assets_unchanged() {
    let mut b = JetcanFixture::new().await;
    let result = crate::tests::catch_scenario(Box::pin(async {
        let ship = b.pilot.client.session.int("shipid").unwrap();
        b.item(1, FLAG_CARGO, "ordinary cargo").await;
        let other = b.item(10, FLAG_FLEET_HANGAR, "other hold").await;
        let before = b.cargo(ship).await;
        while b.notices.try_recv().is_ok() {}
        let line = format!("/jetcan {} 2", b.cargo_type);
        assert!(matches!(rpc(&mut b.pilot.client, &line).await, Err(CallError::User { .. })));
        b.pilot.client.login.role = 0;
        let line = format!("/jetcan {}", b.cargo_type);
        assert!(matches!(rpc(&mut b.pilot.client, &line).await, Err(CallError::User { .. })));
        assert_eq!(b.cargo(ship).await, before);
        let row = b.pilot.db.query_one("SELECT location_id,flag_id,quantity FROM game.items WHERE item_id=$1", &[&other]).await.unwrap();
        assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id"), row.get::<_, i64>("quantity")),
            (ship, FLAG_FLEET_HANGAR, 10));
        assert!(b.roots().await.is_empty());
        assert!(!std::iter::from_fn(|| b.notices.try_recv().ok()).any(|(name, _)| name == "OnItemChange"));
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
