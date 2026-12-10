//! Optional production-dispatch wire captures for organization client consumers.

pub(crate) fn record(
    test_name: &str,
    id: &str,
    value: &marshal::Value,
    session: serde_json::Value,
    facts: serde_json::Value,
    notification: Option<(&str, i64)>,
) {
    let Some(directory) = std::env::var_os("ORGANIZATION_SOCIAL_CAPTURE_DIR") else { return; };
    let wire = marshal::dumps(value);
    let wire_hex: String = wire.iter().map(|byte| format!("{byte:02x}")).collect();
    let record = serde_json::json!({
        "id": id,
        "test": test_name,
        "wire_hex": wire_hex,
        "wire_size": wire.len(),
        "session": session,
        "facts": facts,
        "notification": notification.map(|(event, recipient)| serde_json::json!({
            "event": event, "recipient": recipient
        })),
    });
    let path = std::path::Path::new(&directory).join(format!("{test_name}--{id}.json"));
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .expect("create organization capture");
    serde_json::to_writer_pretty(file, &record).expect("write organization capture");
}
