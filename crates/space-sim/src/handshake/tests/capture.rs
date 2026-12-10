//! Optional marshal records shared by the two real configuration transports.
//! Mirrors dailygoals/client/featureFlag.py; uses production return values only.
//! No client-derived data or database writes are stored here.

pub(super) fn record(test: &str, id: &str, value: &marshal::Value) {
    let Some(directory) = std::env::var_os("DAILY_GOALS_RELEASE_CAPTURE_DIR") else { return; };
    let wire = marshal::dumps(value);
    let wire_hex: String = wire.iter().map(|byte| format!("{byte:02x}")).collect();
    let record = serde_json::json!({
        "id": id, "test": test, "wire_hex": wire_hex, "wire_size": wire.len(),
    });
    let path = std::path::Path::new(&directory).join(format!("{id}.json"));
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .expect("create daily goals configuration capture");
    serde_json::to_writer_pretty(file, &record).expect("write daily goals configuration capture");
}

pub(super) fn assert_flags(config: &marshal::Value, enabled: bool) {
    let expected = if enabled { "1" } else { "0" };
    for key in ["ld-daily-goals-enabled-feature-flag", "ld-daily-goal-payment-enabled-feature-flag"] {
        assert_eq!(config.get(key).and_then(marshal::Value::as_text).as_deref(), Some(expected));
    }
}
