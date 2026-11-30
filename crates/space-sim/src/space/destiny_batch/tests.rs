//! Test-only event inspection through the same encoded payloads sent to clients.
use super::*;

impl DestinyBatch {
    pub fn events(&self) -> Vec<Value> {
        self.payloads(false).flat_map(|payload| {
            let Value::Tuple(mut outer) = marshal::loads(payload.as_bytes().unwrap()).unwrap() else { panic!("Destiny envelope") };
            let Value::Tuple(mut args) = outer.pop().unwrap() else { panic!("Destiny arguments") };
            let Value::List(events) = args.remove(0) else { panic!("Destiny events") };
            events
        }).collect()
    }
}
