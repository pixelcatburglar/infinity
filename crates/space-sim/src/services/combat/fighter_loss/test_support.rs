use super::{MemberLossCompletion, MemberLossDisposition, MemberLossWork};

pub(crate) fn completion(
    callback: impl FnOnce(&mut crate::space::System, MemberLossDisposition, u64) -> MemberLossWork + Send + 'static,
) -> std::sync::Arc<MemberLossCompletion> {
    MemberLossCompletion::new(callback)
}
