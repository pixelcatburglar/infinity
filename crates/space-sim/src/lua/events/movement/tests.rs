//! Source fact serialization checks; no database or actor fixture is required.
use super::*;
use infinity_service::facts::FactOrigin;
use crate::progress::codec::{decode, encode, SCHEMA_VERSION};

fn warp() -> GameEvent {
    GameEvent::WarpCompleted {
        char_id: 1, ship_id: 2, ship_type_id: 3, system_id: 4, occurred_at: 5,
        context: FactContext { corporation_id: None, alliance_id: None, faction_id: None,
            ship_id: Some(2), ship_type_id: Some(3), system_id: Some(4), station_id: None, origin: FactOrigin::Natural },
    }
}

#[test]
fn committed_operation_facts_round_trip_with_lua_fields() {
    let lua = mlua::Lua::new();
    let events = vec![warp(),
        GameEvent::ModuleFitted { char_id: 1, ship_id: 2, item_id: 3, type_id: 4, slot_flag: 5 },
        GameEvent::ChargesLoaded { char_id: 1, ship_id: 2, module_id: 3, type_id: 4, quantity: 5 },
        GameEvent::ShipBoarded { char_id: 1, ship_id: 2, type_id: 3 },
        GameEvent::AgentConversationStarted { char_id: 1, agent_id: 2 },
        GameEvent::AgentMissionRequested { char_id: 1, agent_id: 2, mission_id: 3 },
        GameEvent::ConversationInvited { char_id: 1, conversation_id: "conversation".into(), invitee_id: 2 },
        GameEvent::SkillTrainingStarted { char_id: 1, type_id: 2, level: 3, occurred_at: 5 },
        GameEvent::SkillInjected { char_id: 1, type_id: 2, occurred_at: 5 },
        GameEvent::CorporationJoined { char_id: 1, corporation_id: 2, occurred_at: 5 },
        GameEvent::MailSent { char_id: 1, message_id: 2, occurred_at: 5 },
        GameEvent::ContactAdded { char_id: 1, contact_id: 2, occurred_at: 5 },
        GameEvent::ItemsReprocessed { char_id: 1, operation_id: 2, had_ore: true, occurred_at: 5, inputs: vec![] },
        GameEvent::StargateJumped { char_id: 1, ship_id: 2, from_system_id: 3, to_system_id: 4, occurred_at: 5, gate_id: Some(6) },
        GameEvent::WormholeEntered { char_id: 1, ship_id: 2, wormhole_id: 6, from_system_id: 3, to_system_id: 4, occurred_at: 5 },
        GameEvent::DistributionSiteEntered { char_id: 1, site_id: 2, system_id: 3, occurred_at: 5 },
        GameEvent::MiningCyclesCompleted { char_id: 1, cycle_count: 2, occurred_at: 5 },
        GameEvent::MiningLaserActivated { char_id: 1, ship_id: 2, module_id: 3, activation_count: 2, occurred_at: 5 },
    ];
    for event in events {
        assert!(crate::lua::events::known_kind(event.kind()));
        assert_eq!(decode(SCHEMA_VERSION, event.kind(), &encode(&event).unwrap()).unwrap(), event);
        assert_eq!(crate::lua::events::operations::subject(&event), Some(1));
        let table = event.to_lua(&lua).unwrap();
        assert_eq!(table.get::<String>("kind").unwrap(), event.kind());
        assert_eq!(table.get::<i64>("char_id").unwrap(), 1);
        if let Some(time) = crate::lua::events::operations::occurred_at(&event) {
            assert_eq!(table.get::<i64>("occurred_at").unwrap(), time);
        }
        if let Some((time, context)) = metadata(&event) {
            assert_eq!(time, 5);
            assert_eq!(context.ship_type_id, Some(3));
            let context: mlua::Table = table.get("context").unwrap();
            assert_eq!(context.get::<i32>("ship_type_id").unwrap(), 3);
            assert_eq!(context.get::<String>("origin").unwrap(), "natural");
        }
    }
}

#[test]
fn impossible_warp_context_and_empty_cycle_count_are_rejected() {
    let mut event = warp();
    if let GameEvent::WarpCompleted { context, .. } = &mut event { context.ship_type_id = None; }
    let payload = serde_json::to_string(&event).unwrap();
    assert!(encode(&event).is_err());
    assert!(decode(SCHEMA_VERSION, event.kind(), &payload).is_err());
    let event = GameEvent::MiningCyclesCompleted { char_id: 1, cycle_count: 0, occurred_at: 5 };
    assert!(encode(&event).is_err());
}
