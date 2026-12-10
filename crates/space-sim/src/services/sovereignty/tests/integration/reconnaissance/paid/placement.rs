//! Test scene placement without replacing a live same-system combat incarnation.
//! Cold admission is reserved for a source with no residual actor-owned obligations.
use super::super::super::{fixture::Fixture,native};
use infinity_core::vector::V3;

pub(in super::super) async fn place(f:&Fixture,pilot:usize,system:i64,position:V3) {
    let ship=f.ids.ships[pilot];
    let character=f.ids.characters[pilot];
    let source=f.identity(pilot).system_id.unwrap();
    let live=f.resources.world.with(source,move |actor|actor.pilot_ball(character).is_some_and(|ball|ball.id==ship)).await.expect("source actor unavailable during fixture placement");
    if source==system && live {
        let (receipt,applied)=f.resources.world.with(system,move |actor| {
            let (reply,receipt)=tokio::sync::oneshot::channel();
            let (done,applied)=tokio::sync::oneshot::channel();
            actor.set_ball_position(ship,position,move |ball,_| {
                let accepted=ball.char_id==Some(character);
                let _=reply.send((accepted,ball.vel));
                accepted
            });
            actor.command(ship,move |ball,_,_| {
                let _=done.send((ball.pos,ball.vel));
                Vec::new()
            });
            (receipt,applied)
        }).await.unwrap();
        let ((accepted,before_velocity),(actual,after_velocity))=tokio::time::timeout(std::time::Duration::from_secs(5),async {
            (receipt.await.expect("position action guard receipt"),applied.await.expect("position action applied receipt"))
        }).await.expect("same-system position action deadline");
        assert!(accepted);
        assert_eq!(actual,position,"ordered follow-on action observes SetBallPosition");
        assert_eq!(after_velocity,before_velocity,"placement preserves motion without a stop/reset");
        return;
    }
    if live {
        // Only the source Client leaves: its existing logout settlement drains
        // loaded/cargo/module obligations before any destination cold admission.
        let (mut client,_peer)=native::client(f,pilot,source).await;
        client.leave_world().await.expect("real source logout before cross-system fixture placement");
    }
    for location in [source,system] {
        let clean=f.resources.world.with(location,move |actor|actor.ball(ship).is_none()
            && actor.combat_membership_generation(ship).is_none() && actor.combat_phase(ship).is_none()
            && actor.resident_fit(ship,|_,_|()).is_none() && !actor.has_loaded_obligations(ship)
            && actor.capture_module_conditions(&[ship]).is_empty()).await.expect("actor unavailable during cold-admission proof");
        assert!(clean,"cold fixture admission cannot overwrite a live/residual ship record");
    }
    f.install_pilot_in_system(pilot,system,position).await;
}
