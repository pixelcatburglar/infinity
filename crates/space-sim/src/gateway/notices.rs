//! Ephemeral post-commit gateway notices; no durable replay or World back-reference.
//! The client derives its tenant from token, startup, server and preferences in
//! monolithconfig/__init__.py:328-344, normalizes it in publicGatewaySvc.py:69-74,
//! and noticeConsumer.py:92-103,135-152 does not compare notice tenants.
//! Routing resolves one current in-memory pilot per stream per notice, unioning
//! current corporation membership with persisted earned-right holders when supplied.
//! This has no database access or locks held across awaits.

pub(super) mod registry;
pub(crate) use registry::NoticeHub;

use std::sync::Arc;
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage};
use infinity_core::consts::UUID_LEN;
use {super::{error::GatewayError, message}, infinity_wire::protocol::{self, target_group::Target}};

/// Server design name for its single deployment.
const DEPLOYMENT_TENANT: &str = "infinity";

/// Protobuf signed seconds and nanos varints can each occupy ten bytes; allow
/// this conservative additional growth when the dispatch timestamp changes.
const TIMESTAMP_ENCODED_GROWTH_BUDGET: usize = 20;

fn validate_target(target: &Target) -> Result<(), GatewayError> {
    if let Target::ApplicationInstanceUuid(uuid) = target {
        if uuid.len() != UUID_LEN {
            return Err(GatewayError::Internal(anyhow::anyhow!("invalid gateway notice application UUID length")));
        }
    }
    Ok(())
}

pub struct GatewayNotice {
    target: Target,
    uuid: Arc<[u8]>,
    payload: Arc<[u8]>,
    /// Application excluded from delivery, and the member snapshot committed
    /// with the write. Ordinary notices leave both unset.
    excluded_application: Option<[u8; UUID_LEN]>,
    allowed_characters: Option<Arc<[i64]>>,
    /// Public title interest registered by an equipped-title query.
    title_subject: Option<i64>,
    /// Sorted persisted earned-right holders supplementing a corporation target.
    retained_characters: Option<Arc<[i64]>>,
}

impl GatewayNotice {
    pub(crate) fn new(target: Target, payload: &DynamicMessage) -> Result<Self, GatewayError> {
        validate_target(&target)?;
        let descriptor = payload.descriptor();
        if message::message(descriptor.full_name()).as_ref() != Some(&descriptor) {
            return Err(GatewayError::Internal(anyhow::anyhow!("noncanonical gateway notice descriptor {}", descriptor.full_name())));
        }
        let mut value = Vec::with_capacity(payload.encoded_len());
        payload.encode(&mut value).map_err(|e| GatewayError::Internal(e.into()))?;
        let payload = prost_types::Any { type_url: format!("type.googleapis.com/{}", descriptor.full_name()), value }.encode_to_vec();
        let uuid = message::new_uuid();
        let envelope = protocol::Notice {
            dispatched: Some(protocol::now_timestamp()),
            uuid: uuid.clone(), internal_origin: DEPLOYMENT_TENANT.into(), tenant: DEPLOYMENT_TENANT.into(),
            payload: None,
            target_group: Some(protocol::TargetGroup { target: Some(Target::ApplicationInstanceUuid(vec![0; 16])) }),
        };
        let len = envelope.encoded_len_with_payload(&payload).checked_add(TIMESTAMP_ENCODED_GROWTH_BUDGET)
            .ok_or_else(|| GatewayError::Internal(anyhow::anyhow!("gateway notice exceeds gRPC frame limit")))?;
        u32::try_from(len).map_err(|_| GatewayError::Internal(anyhow::anyhow!("gateway notice exceeds gRPC frame limit")))?;
        Ok(Self { target, uuid: uuid.into(), payload: payload.into(), excluded_application: None, allowed_characters: None, title_subject: None, retained_characters: None })
    }

    pub(crate) fn retarget(&self, target: Target) -> Result<Self, GatewayError> {
        validate_target(&target)?;
        Ok(Self { target, uuid: self.uuid.clone(), payload: self.payload.clone(), excluded_application: self.excluded_application, allowed_characters: self.allowed_characters.clone(), title_subject: self.title_subject, retained_characters: self.retained_characters.clone() })
    }

    pub(crate) fn observed_title(mut self, character: i64) -> Self {
        self.title_subject = Some(character);
        self
    }

    /// Narrow a corporation notice to the committed member snapshot and drop the
    /// writing application. `members` is the sorted set the write committed.
    pub(crate) fn restrict_corporation(mut self, origin: Option<[u8; UUID_LEN]>, members: Arc<[i64]>) -> Self {
        self.excluded_application = origin;
        self.allowed_characters = Some(members);
        self
    }
    /// Supplement a corporation target with sorted, unique persisted earned-right
    /// holders. Current membership is resolved at dispatch, never subtracted here.
    /// Existing application exclusions and character allowlists still narrow both.
    pub(crate) fn with_retained_characters(mut self, characters: Arc<[i64]>) -> Self {
        self.retained_characters = Some(characters);
        self
    }

    fn delivers_to(&self, application: &[u8; UUID_LEN], session: Option<&infinity_core::session::OnlineSession>) -> bool {
        if self.excluded_application.as_ref() == Some(application) { return false; }
        let Some(allowed) = &self.allowed_characters else { return true; };
        session.is_some_and(|session| allowed.binary_search(&session.character_id).is_ok())
    }

    fn frame(&self) -> bytes::Bytes {
        let notice = protocol::Notice { dispatched: Some(protocol::now_timestamp()), uuid: self.uuid.to_vec(), internal_origin: DEPLOYMENT_TENANT.into(), tenant: DEPLOYMENT_TENANT.into(), payload: None, target_group: Some(protocol::TargetGroup { target: Some(self.target.clone()) }) };
        super::transport::grpc_frame_encoded(notice.encoded_len_with_payload(&self.payload), |buf| notice.encode_with_payload(&self.payload, buf))
    }
}

/// Converts producer construction faults to the existing internal service error.
pub(crate) fn producer_error(error: GatewayError) -> infinity_service::call::CallError {
    tracing::warn!(target: "infinity_server::gateway::notices", ?error, "gateway notice construction failed");
    infinity_service::call::CallError::Internal(anyhow::anyhow!("gateway notice construction failed"))
}

#[cfg(all(test, feature = "tests-gateway"))]
mod tests;
