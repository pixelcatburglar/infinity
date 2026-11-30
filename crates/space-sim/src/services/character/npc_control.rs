//! Persistent per-character NPC target-ignore switch behind GM `/invu`.
//! The flag lives in `game.characters`; `true` makes the character's piloted
//! ship and owned space drones ineligible NPC targets without granting any
//! damage immunity. Reads never lock or publish. A write commits inside the
//! existing market guard, synchronously enqueues the change to every live
//! system actor before the guard is released, then awaits each actor's ack
//! after the unlock; a closed receiver means the flag is saved but that scene
//! was already gone and will pick the persisted value up on its next real
//! load. This service has no client wire contract; the slash service owns
//! authorization and reply text.
use crate::db::Db;
use infinity_service::call::CallError;
use infinity_service::identity::Identity;
use crate::space::World;

/// Caller intent: read, set explicitly, or atomically invert the flag.
#[derive(Clone, Copy)]
pub(crate) enum Request { Toggle, Set(bool), Status }

/// Committed result, distinguishing reads and incomplete live confirmation.
pub(crate) enum Outcome {
    Status(bool),
    Updated { ignored: bool, live_synced: bool },
}


/// Apply one `/invu` request to the caller's own selected character.
/// `Status` only reads; mutations serialize prepare/publish against the
/// existing market guard exactly like every production ship/drone load.
pub(crate) async fn execute(
    identity: &Identity, user: i64, db: &Db, world: &World, request: Request,
) -> Result<Outcome, CallError> {
    let character = infinity_social::character::npc_control::selected(identity)?;
    let desired = match request {
        Request::Status => {
            return Ok(Outcome::Status(infinity_social::character::npc_control::status(db, identity, user).await?));
        }
        Request::Toggle => None,
        Request::Set(ignored) => Some(ignored),
    };
    let (ignored, acks) = {
        let _market = infinity_economy::market::lock().await;
        db.transaction::<_, _, _, crate::db::outbox::Outbox, _, _, _>(
            move |tx, _| Box::pin(async move {
                infinity_social::character::npc_control::set(tx, character, user, desired).await
            }),
            move |ignored, _| std::future::ready(Ok::<_, CallError>((ignored, world.publish_npc_ignored(character, ignored)))),
        ).await?
    };
    let mut live_synced = true;
    for ack in acks { live_synced &= ack.await.is_ok(); }
    Ok(Outcome::Updated { ignored, live_synced })
}
