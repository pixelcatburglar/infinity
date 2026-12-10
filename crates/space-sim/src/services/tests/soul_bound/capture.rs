//! Optional real marshal producer. Expectations are authored before dispatch,
//! from fixture identities and the client contract, never decoded observations.
use super::*;
use serde_json::{json, Value as Json};

pub(super) struct Capture { directory: Option<std::path::PathBuf>, records: Vec<Json> }
impl Capture {
    pub(super) fn freeze(records: Vec<Json>) -> Self {
        let directory = std::env::var_os("SOUL_BOUND_CAPTURE_DIR").map(std::path::PathBuf::from);
        if let Some(directory) = &directory {
            let expected = json!({"schema":"soul-bound-items-expectations-v1", "records":records});
            let bytes = serde_json::to_vec_pretty(&expected).unwrap();
            let file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join("independent-expectations.json")).unwrap();
            use std::io::Write;
            let mut file = file;
            file.write_all(&bytes).unwrap();
            eprintln!("soul-bound expectations frozen before first captured dispatch: sha256={}", infinity_core::hash::sha256_hex(&bytes));
        }
        Self { directory, records: Vec::new() }
    }
    pub(super) fn record(&mut self, id: &str, kind: &str, service: &str, method: &str, value: &Value) {
        let bytes = marshal::dumps(value);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        // invInventory is the runtime adapter's name for a bound invbroker object.
        let service = if service == "invInventory" { "invbroker" } else { service };
        self.records.push(json!({"id":id,"kind":kind,"service":service,"method":method,"marshal_hex":hex}));
    }
    pub(super) async fn call(&mut self, id: &str, c: &mut Client, service: &str, method: &str, args: &[Value], kwargs: &Value, bind: Option<&Value>) -> CallResult {
        self.record(&format!("{id}.request"), "request", service, method, &Value::tuple([Value::Tuple(args.to_vec()), kwargs.clone()]));
        let result = rpc(c, service, method, args, kwargs, bind).await;
        if let Ok(value) = &result { self.record(&format!("{id}.response"), "response", service, method, value); }
        else { eprintln!("soul-bound {id} actual dispatch refusal: {result:?}"); }
        result
    }
    pub(super) fn finish(self) {
        if let Some(directory) = self.directory {
            let run_id = std::env::var("SOUL_BOUND_CAPTURE_RUN_ID").expect("capture requires actual run identity");
            let value = json!({"schema":"soul-bound-items-production-capture-v1","fixture":"real-gameplay","run_id":run_id,"records":self.records});
            let file = std::fs::OpenOptions::new().write(true).create_new(true).open(directory.join("production-capture.json")).unwrap();
            serde_json::to_writer_pretty(file, &value).unwrap();
        }
    }
}
pub(super) fn expected(id: &str, kind: &str, service: &str, method: &str, value: Json) -> Json {
    json!({"id":id,"kind":kind,"service":service,"method":method,"value":value})
}
