//! Authoritative destinations for bookmark navigation consumers in
//! `eve/client/script/ui/shared/bookmarks/bookmarkSvc.py` and the in-flight menu.
//! Reads bookmark folders, access-group memberships, bookmark rows and SDE systems.
//! Item identity is retained for GM transport; ordinary ship consumers keep their
//! saved-point navigation semantics. Agent bookmarks are not handled here.
use super::{access, dao, Executor}; use infinity_service::call::{db_err, notify_error, CallError};
use infinity_sde::Sde;
use infinity_core::time::filetime_now;
use infinity_core::messages;

pub struct Destination {
    pub system: i64,
    pub pos: [f64; 3],
    pub bookmark_id: i64,
}

/// The one personal/shared USE, expiry and subfolder authority for consumers.
pub async fn authorized_record(db: &(impl Executor + ?Sized), character: Option<i64>, bookmark_id: i64) -> Result<dao::Bookmark, CallError> {
    let invalid = || notify_error(messages::bookmarks::BOOKMARK_INVALID_TARGET);
    let denied = || notify_error(messages::bookmarks::BOOKMARK_ACCESS_DENIED);
    let character = character.ok_or_else(denied)?;
    let _guard = crate::access_groups::lock().await;
    let bookmark = dao::bookmark(db, bookmark_id).await.map_err(db_err)?.ok_or_else(invalid)?;
    let folder = dao::folder(db, bookmark.folder_id).await.map_err(db_err)?.ok_or_else(invalid)?;
    let tier = access::tier(db, character, &folder).await?;
    if tier != access::PERSONAL && tier < access::USE { return Err(denied()); }
    if let Some(subfolder) = bookmark.subfolder_id {
        if dao::subfolder(db, folder.folder_id, subfolder).await.map_err(db_err)?.is_none() {
            return Err(invalid());
        }
    }
    if bookmark.expiry.is_some_and(|expiry| expiry <= filetime_now()) { return Err(invalid()); }
    Ok(bookmark)
}

/// Validate saved coordinates only for consumers that actually use that point.
pub fn stored_destination(sde: &Sde, bookmark: &dao::Bookmark) -> Result<Destination, CallError> {
    let invalid = || notify_error(messages::bookmarks::BOOKMARK_INVALID_TARGET);
    let pos = [bookmark.x, bookmark.y, bookmark.z];
    if pos.iter().any(|value| !value.is_finite()) || sde.map.system(bookmark.location_id).is_none()
    {
        return Err(invalid());
    }
    Ok(Destination { system: bookmark.location_id, pos, bookmark_id: bookmark.bookmark_id })
}

pub async fn resolve_for_use(db: &(impl Executor + ?Sized), sde: &Sde, character: Option<i64>, bookmark_id: i64) -> Result<Destination, CallError> {
    stored_destination(sde, &authorized_record(db, character, bookmark_id).await?)
}
