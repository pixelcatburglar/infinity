//! Typed completion facts retain their codec and Lua representation.
use super::GameEvent;
use crate::progress::codec::{decode, encode, SCHEMA_VERSION};
#[test]
fn committed_completion_facts_preserve_typed_fields_and_lua_projection() {
    use infinity_service::facts::{FactContext, FactOrigin, IndustryOutput, MarketFillDetails, MissionCompletionDetails, SiteKind};
    use infinity_core::isk::IskAmount;
    let context = FactContext { corporation_id: None, alliance_id: None, faction_id: None,
        ship_id: None, ship_type_id: None, system_id: Some(4), station_id: None, origin: FactOrigin::Natural };
    let events = [
        GameEvent::IndustryJobCompleted { char_id: 1, delivered_by: 2, job_id: 3, owner_id: 1, activity_id: 1,
            successful_runs: 2, outputs: vec![IndustryOutput { type_id: 5, quantity: 8 }], occurred_at: 10, context },
        GameEvent::EpicArcCompleted { char_id: 1, arc_id: 3, faction_id: None, occurred_at: 10 },
        GameEvent::ExplorationSiteEntered { char_id: 1, site_id: 3, dungeon_type: 5, archetype: None, system_id: 4, occurred_at: 10 },
        GameEvent::ExplorationSiteCompleted { site_id: 3, dungeon_type: 5, archetype: None, kind: SiteKind::Data,
            participants: vec![1, 2], system_id: 4, occurred_at: 10 },
        GameEvent::DuelAccepted { duel_id: "accepted-challenge".into(), challenger_id: 1, challenged_id: 2,
            challenge_expires_at: 20, engagement_expires_at: 30, occurred_at: 10 },
        GameEvent::MissionCompleted { char_id: 1, agent_id: 2, mission_id: 3,
            details: Some(MissionCompletionDetails { agent_division: 22, agent_level: 1, agent_faction: 5, occurred_at: 10 }) },
        GameEvent::MarketOrderFilled { order_id: 1, buyer_id: 2, seller_id: 3, type_id: 4, quantity: 2,
            price: IskAmount::parse_decimal("1.25").unwrap(),
            details: Some(MarketFillDetails { fill_id: 5, buyer_issuer_id: Some(2), seller_issuer_id: Some(3),
                buyer_owner_id: 2, seller_owner_id: 3, buyer_wallet_key: 1000, seller_wallet_key: 1000,
                regional: true, gross: IskAmount::parse_decimal("2.50").unwrap(),
                sales_tax: IskAmount::parse_decimal("0.10").unwrap(), occurred_at: 10 }) },
    ];
    let lua = mlua::Lua::new();
    for event in events {
        assert!(crate::lua::events::known_kind(event.kind()));
        assert_eq!(decode(SCHEMA_VERSION, event.kind(), &encode(&event).unwrap()).unwrap(), event);
        assert_eq!(crate::lua::events::operations::occurred_at(&event), Some(10));
        let table = event.to_lua(&lua).unwrap();
        assert_eq!(table.get::<String>("kind").unwrap(), event.kind());
        match event {
            GameEvent::ExplorationSiteCompleted { .. } => {
                assert_eq!(table.get::<String>("kind").unwrap(), "ExplorationSiteCompleted");
                assert_eq!(table.get::<String>("site_kind").unwrap(), "Data");
                let participants: mlua::Table = table.get("participants").unwrap();
                assert_eq!(participants.get::<i64>(2).unwrap(), 2);
            }
            GameEvent::MarketOrderFilled { .. } => {
                let details: mlua::Table = table.get("details").unwrap();
                assert_eq!(details.get::<i64>("fill_id").unwrap(), 5);
                assert_eq!(details.get::<f64>("gross").unwrap(), 2.5);
            }
            _ => {}
        }
    }
}
