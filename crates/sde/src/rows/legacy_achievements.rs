//! Native startup rows for the legacy integer task tracker.
//! The JSON payload is consumed only by the startup Lua compiler, never at runtime.
pub struct Row {
    pub key: String,
    pub data: String,
}
