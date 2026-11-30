//! Real TCP consumers for shared Destiny and notification/response batching.
use super::*;
use super::skill_queue_diagnostics::{frame, packet, request};
use crate::space::destiny_batch::DestinyBatch;

pub(super) async fn capture() -> Vec<Vec<u8>> {
    let mut first = PublicationFixture::new().await;
    let mut second = PublicationFixture::new().await;
    second.client.login.user_id = 2;
    second.client.login.client_id = 2;
    let events = vec![crate::space::event(2, "SetSpeedFraction", vec![Value::Int(20)]),
        crate::space::event(1, "SetSpeedFraction", vec![Value::Int(10)]),
        crate::space::event(2, "SetSpeedFraction", vec![Value::Int(21)])];
    let batch = DestinyBatch::new(events);
    let mut captured = Vec::new();
    for (fixture, wait) in [(&mut first, false), (&mut second, true)] {
        fixture.client.notify("Other", vec![Value::Int(42)]);
        fixture.client.queue_scene_delivery(crate::space::SceneDelivery::Destiny(batch.clone()), wait);
        let mut call = request("skillHandler", "GetSkillChangesForISIS", vec![], 7);
        call.source = Address::Client { client_id: fixture.client.login.client_id, call_id: Value::Int(7), service: None };
        call.user_id = Value::Int(fixture.client.login.user_id);
        let read = async {
            let mut frames = Vec::new();
            for _ in 0..4 { frames.push(frame(&mut fixture.peer).await); }
            frames
        };
        let (result, frames) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(fixture.client.handle_call(call.clone()), read)
        }).await.unwrap();
        result.unwrap();
        for (index, bytes) in frames.iter().enumerate() {
            let packet = packet(bytes);
            if index == 3 {
                assert_eq!(packet.command, cmd::CALL_RSP);
                assert_eq!(packet.destination, call.source);
                assert_eq!(marshal::loads(packet.body[0].as_bytes().unwrap()).unwrap(), Value::list([]));
                continue;
            }
            assert_eq!(packet.command, cmd::NOTIFICATION);
            assert_eq!(packet.user_id, Value::Int(fixture.client.login.user_id));
            let Address::Broadcast { broadcast_id, .. } = &packet.destination else { panic!("broadcast expected") };
            assert_eq!(broadcast_id.as_text().as_deref(), Some(if index == 0 { "Other" } else { "DoDestinyUpdate" }));
            let payload = marshal::loads(packet.body[0].items().unwrap()[1].as_bytes().unwrap()).unwrap();
            let args = payload.items().unwrap()[1].items().unwrap();
            if index == 0 { assert_eq!(args, &[Value::Int(42)]); }
            else {
                assert_eq!(args[1], Value::Bool(wait));
                let events = batch.events();
                let expected = if index == 1 { &events[..1] } else { &events[1..] };
                assert_eq!(args[0].items().unwrap(), expected);
            }
        }
        captured.extend(frames);
    }
    first.db.assert_publication_fixture_unused();
    second.db.assert_publication_fixture_unused();
    captured
}

#[tokio::test]
async fn shared_destiny_keeps_receiver_wait_and_notifications_before_rpc_response() {
    capture().await;
}
