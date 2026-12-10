//! Pre-dispatch expectations and collection of genuinely delivered MTO traffic.
//! Captured identifiers select a frozen expectation; payload fields never become
//! their own expected values. Unrelated den/space messages are not replayed.
use super::super::mto_capture::Capture;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use prost_reflect::ReflectMessage;

#[derive(Default)]
pub(super) struct Events {
    notices: BTreeMap<(String, Vec<u8>), Value>,
    events: Vec<(String, Vec<marshal::Value>, Value, Value)>,
    pub seen: BTreeSet<String>,
    ordinal: usize,
}
impl Events {
    pub(super) fn notice(&mut self, kind: &str, id: &[u8], expected: Value) {
        self.notices.insert((format!("eve_public.sovereignty.mercenaryden.activity.api.{kind}Notice"), id.to_vec()), expected);
    }
    pub(super) fn event(&mut self, name: &str, args: Vec<marshal::Value>, decoded: Value, expected: Value) {
        self.events.push((name.into(), args, decoded, expected));
    }
    pub(super) fn drain(&mut self, capture: &mut Capture,
        notices: &mut tokio::sync::mpsc::Receiver<bytes::Bytes>,
        events: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>) {
        while let Ok(frame) = notices.try_recv() {
            let (_, notice) = crate::gateway::tests::decode_notice(&frame);
            let name = notice.descriptor().full_name().to_owned();
            if !name.starts_with("eve_public.sovereignty.mercenaryden.activity.api.") { continue; }
            let id = crate::gateway::mercenary_dens::tests::msg_field(&notice, "id").unwrap();
            let bytes = id.get_field_by_name("uuid").unwrap().as_bytes().unwrap().to_vec();
            let expected = self.notices.get(&(name.clone(), bytes)).expect("notice must have a pre-dispatch expectation");
            capture.notice(&format!("notice-{}", self.ordinal), &notice, expected.clone());
            self.ordinal += 1; self.seen.insert(name);
        }
        while let Ok((name, args)) = events.try_recv() {
            assert!(!matches!(name.as_str(), "OnDungeonEntered" | "OnDungeonExited" | "MercDenNewMTO"),
                "client-local signals must not be network notices");
            if !matches!(name.as_str(), "OnEnteringDungeonRoom" | "OnDungeonValues" | "OnDungeonMessage" |
                "OnDungeonCompleted" | "OnExitingDungeon") { continue; }
            let (_, _, decoded, expected) = self.events.iter().find(|(n, a, _, _)| n == &name && a == &args)
                .unwrap_or_else(|| panic!("unexpected real dungeon event {name}: {args:?}"));
            capture.marshal(&format!("event-{}", self.ordinal), "marshal_event", &name, &args,
                decoded.clone(), expected.clone());
            self.ordinal += 1; self.seen.insert(name);
        }
    }
    pub(super) fn terminal(&mut self, row: &infinity_storage::dao::mercenary_den_activities::Row,
        deltas: [i64; 3]) {
        self.notice("Completed", &super::initial::uuid(row), json!({"den_id": row.den_id,
            "activity_id": row.id, "development_impact": deltas[0], "anarchy_impact": deltas[1],
            "infomorph_bonus": deltas[2]}));
    }
}
