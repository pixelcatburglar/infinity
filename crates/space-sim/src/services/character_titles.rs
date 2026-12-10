//! Character title ownership, equipment and GM changes for request_messenger.py.
//! Uses the immutable CDN catalogue and game.character_titles/equipped_titles.
//! All sources share grant_in; ownership never automatically equips a title.
//! Notices are ephemeral post-commit effects; reconnect queries restore state.
use infinity_content::character_titles::TitleId;
use infinity_storage::{dao::{character_titles as dao, accounts::authentication, characters::selection}, Executor, transaction::TransactionError};
use crate::{db::{Db, outbox::{Outbox, dispatch_world}}, space::World};
use crate::gateway::character_titles::wire;

#[derive(Debug)]
pub(crate) enum Error { Forbidden, Missing, NotOwned, Database(infinity_storage::Error), Internal(anyhow::Error) }
impl From<infinity_storage::Error> for Error { fn from(error: infinity_storage::Error) -> Self { Self::Database(error) } }
impl TransactionError for Error {
    fn is_retryable_transaction(&self) -> bool { matches!(self, Self::Database(error) if error.is_retryable_transaction()) }
}
fn defined(sde: &infinity_sde::Sde, title: &TitleId) -> Result<(), Error> {
    if sde.character_titles.contains(title) { Ok(()) } else { Err(Error::Missing) }
}
/// The transaction's ownership receiver, used by the GM operation below.
/// A reward caller must pass its own transaction/outbox so its ledger commits
/// with ownership. The INSERT deduplicates every source and never equips.
pub(crate) async fn grant_in(tx: &(impl Executor + ?Sized), outbox: &mut Outbox, sde: &infinity_sde::Sde, character: i64, title: &TitleId, at: i64) -> Result<bool, Error> {
    defined(sde, title)?;
    selection::lock_character(tx, character).await?;
    let granted = dao::grant(tx, character, title, at).await?;
    if granted { outbox.notify_gateway(wire::ownership_notice("GrantedNotice", character, title).map_err(Error::Internal)?); }
    Ok(granted)
}
#[derive(Clone, Copy)]
pub(crate) enum Change { Equip(TitleId), Unequip, Grant(TitleId), Revoke(TitleId) }
/// The gateway has already bound character/user and checked the trusted online
/// GM role. Actual account permission is independently checked in this transaction.
pub(crate) async fn change(db: &Db, world: &World, character: i64, user: i64, change: Change) -> Result<(), Error> {
    let sde = std::sync::Arc::clone(world.sde());
    if let Change::Equip(title) | Change::Revoke(title) = change { defined(&sde, &title)?; }
    let at = infinity_core::time::filetime_now();
    // Keep same-character commits and ephemeral Set notices in publication order.
    let _publication = world.notice_hub().title_publication(character).await;
    db.transaction(
        move |tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
            if matches!(change, Change::Grant(_) | Change::Revoke(_))
                && authentication::role(tx, user).await?.is_none_or(|role| role & infinity_core::consts::ROLE_GML == 0) {
                return Err(Error::Forbidden);
            }
            if let Change::Grant(title) = change {
                grant_in(tx, outbox, &sde, character, &title, at).await?;
                return Ok(());
            }
            selection::lock_character(tx, character).await?;
            match change {
                Change::Equip(title) => {
                    if !dao::equip(tx, character, &title).await? { return Err(Error::NotOwned); }
                    outbox.notify_gateway(wire::set_notice(character, Some(&title)).map_err(Error::Internal)?);
                }
                Change::Unequip => {
                    if dao::unequip(tx, character).await? {
                        outbox.notify_gateway(wire::set_notice(character, None).map_err(Error::Internal)?);
                    }
                }
                Change::Revoke(title) => {
                    let was_equipped = dao::equipped(tx, character).await?.is_some_and(|id| id.as_slice() == title.as_slice());
                    if dao::revoke(tx, character, &title).await? {
                        outbox.notify_gateway(wire::ownership_notice("RevokedNotice", character, &title).map_err(Error::Internal)?);
                        if was_equipped { outbox.notify_gateway(wire::set_notice(character, None).map_err(Error::Internal)?); }
                    }
                }
                Change::Grant(_) => unreachable!(),
            }
            Ok(())
        })},
        |value, outbox| async move { dispatch_world(value, outbox, world).map_err(|e| Error::Internal(anyhow::anyhow!("title notice dispatch: {e:?}"))) },
    ).await
}
