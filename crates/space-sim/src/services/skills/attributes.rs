//! Cold character Fit evaluation used by skill transport and runtime consumers.
use infinity_service::call::CallError;
use crate::{client::Client, services::fit::Fit};
use infinity_storage::Executor;
use infinity_core::consts::dogma::CHAR_ATTRIBUTES;
use infinity_dogma::Key;
use std::{collections::HashMap, sync::Arc};
/// Effective character attribute values {attributeID: value}.
pub(crate) async fn character_attributes(c: &Client, char_id: i64) -> Result<HashMap<i64, f64>, CallError> {
    character_attributes_db(&c.db, &c.sde, char_id).await
}

pub(super) async fn character_attributes_db(db: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, char_id: i64) -> Result<HashMap<i64, f64>, CallError> {
    let fit = Fit::load(db, Arc::clone(sde), char_id, 0).await?;
    Ok(CHAR_ATTRIBUTES.iter().map(|&attr| (attr, fit.dogma.value(Key::Char, attr as i32))).collect())
}

