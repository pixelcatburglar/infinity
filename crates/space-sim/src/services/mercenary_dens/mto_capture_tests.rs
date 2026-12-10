//! Receipts for real tactical-operation requests, delivered notices and movement.
//! Expectations are frozen by the caller before dispatch from the saved world and
//! content contract, never reconstructed from captured protobuf or marshal bytes.
//! This separate envelope has a different native consumer and source-receipt
//! contract from the den-economy capture; it does not emulate a graphical client.
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage};
use serde_json::{json, Value};

pub(super) struct Capture {
    records: Vec<Value>,
    receipt: Value,
    phase: &'static str,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Capture {
    pub(super) fn new(phase: &'static str) -> Self {
        crate::services::tests::fixture::combat::init_logging();
        use std::io::Read;
        use sha2::Digest;
        let source: Value = serde_json::from_str(&std::env::var("INFINITY_MTO_CAPTURE_SOURCE")
            .expect("complete source receipt JSON")).unwrap();
        for key in ["base_sha", "head_sha", "dirty", "wip_summary", "producer_command"] {
            assert!(source.get(key).is_some(), "source receipt lacks {key}");
        }
        let run = std::env::var("INFINITY_MTO_CAPTURE_RUN").expect("unique exact run identity");
        assert!(!run.is_empty());
        let mut file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let mut digest = sha2::Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let count = file.read(&mut buffer).unwrap();
            if count == 0 { break; }
            digest.update(&buffer[..count]);
        }
        Self { records: Vec::new(), receipt: json!({"source": source,
            "binary": hex(&digest.finalize()), "run": run}), phase }
    }

    fn record(&mut self, id: &str, kind: &str, identity: &str, bytes: &[u8],
        expected_decode: Value, expected: Value) -> Value {
        json!({"id": format!("{}/{id}", self.phase), "kind": kind, "identity": identity,
            "payload_hex": hex(bytes), "status": null, "receipt": self.receipt,
            "expectation": {"source": "persisted initial world and frozen tactical-operation content",
                "case": format!("{}/{id}", self.phase)},
            "expected_decode": expected_decode, "expected": expected})
    }

    pub(super) async fn response(&mut self, gateway: &crate::gateway::Gateway,
        request: DynamicMessage, user: i64, character: i64, id: &str,
        status: u32, expected: Value) -> infinity_wire::protocol::Response {
        let identity = request.descriptor().full_name().strip_suffix("Request").unwrap().to_owned() + "Response";
        let expected_decode = json!({"identity": identity, "status": status});
        let response = crate::gateway::mercenary_dens::tests::send(gateway, &request, user, character).await;
        let payload = response.payload.as_ref();
        let mut row = self.record(id, "protobuf_response", &identity,
            payload.map_or(&[][..], |payload| payload.value.as_slice()), expected_decode, expected);
        if payload.is_none() { row["payload_hex"] = Value::Null; }
        row["payload_present"] = json!(payload.is_some());
        row["payload_type_url"] = json!(payload.map(|payload| &payload.type_url));
        row["status"] = json!(response.status_code);
        row["status_message"] = json!(response.status_message);
        row["request_identity"] = json!(request.descriptor().full_name());
        row["request_hex"] = json!(hex(&request.encode_to_vec()));
        row["envelope_hex"] = json!(hex(&response.encode_to_vec()));
        self.records.push(row);
        // Preserve the actual failed exchange before any assertion can unwind.
        // An absent typed payload stays null; envelope bytes remain separate.
        self.save();
        assert_eq!(response.status_code, status, "{id}: {}", response.status_message);
        let payload = payload.expect("typed response, including business refusals");
        assert_eq!(crate::gateway::mercenary_dens::tests::type_name(&payload.type_url), identity);
        response
    }

    pub(super) fn notice(&mut self, id: &str, notice: &DynamicMessage, expected: Value) {
        let identity = notice.descriptor().full_name().to_owned();
        let row = self.record(id, "protobuf_notice", &identity, &notice.encode_to_vec(),
            json!({"identity": identity}), expected);
        self.records.push(row);
    }

    pub(super) fn marshal(&mut self, id: &str, kind: &str, identity: &str,
        args: &[marshal::Value], expected_decode: Value, expected: Value) {
        assert!(matches!(kind, "marshal_event" | "marshal_call"));
        let row = self.record(id, kind, identity, &marshal::dumps(&marshal::Value::Tuple(args.to_vec())),
            expected_decode, expected);
        self.records.push(row);
    }

    pub(super) fn save(&self) {
        assert!(!self.records.is_empty());
        let mut ids = std::collections::BTreeSet::new();
        for record in &self.records { assert!(ids.insert(record["id"].as_str().unwrap())); }
        let output = std::env::var_os("INFINITY_MTO_CAPTURE_OUTPUT").expect("unique subset output path");
        let report = json!({"schema": "mercenary-tactical-operations-production-capture-v1",
            "fixture": "real-gameplay", "records": self.records});
        std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
}
