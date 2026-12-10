//! Optional production-marshal records for the external bytecode consumer harness.
//! Callers supply scenario facts and real RPC/actor/notification values.
use marshal::Value;
pub(super) fn record(environment:&str,id:&str,value:&Value,mut metadata:serde_json::Value) {
    let Ok(directory)=std::env::var(environment) else {return;};
    let wire=marshal::dumps(value);
    metadata["id"]=id.into();
    metadata["wire_hex"]=wire.iter().map(|byte|format!("{byte:02x}")).collect::<String>().into();
    metadata["wire_size"]=wire.len().into();
    std::fs::write(std::path::Path::new(&directory).join(format!("{id}.json")),serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();
}
