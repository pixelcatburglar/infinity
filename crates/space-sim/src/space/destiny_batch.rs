//! Immutable Destiny batches shared by observers with the same ordered traffic.
//! Mirrors michelle.py DoDestinyUpdate: stable stamp groups and a receiver-owned
//! waitForBubble flag. Only inner Python byte strings are cached, never addresses
//! or event trees. Waiting payloads are decoded and encoded only on first use.
//! All state is batch-local memory; there is no database or persistent cache.

use marshal::Value;
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub struct DestinyBatch {
    payloads: Arc<[(Arc<[u8]>, OnceLock<Arc<[u8]>>)]>,
}

fn stamp(event: &Value) -> Option<i64> {
    let Value::Tuple(fields) = event else { return None };
    match fields.as_slice() {
        [Value::Int(stamp), Value::Tuple(call)]
            if matches!(call.as_slice(), [Value::Bytes(_) | Value::SharedBytes(_) | Value::Unicode(_), Value::Tuple(_)]) => Some(*stamp),
        _ => None,
    }
}

impl DestinyBatch {
    pub fn new(mut events: Vec<Value>) -> Self {
        let valid = events.iter().all(|event| stamp(event).is_some());
        if valid && !events.windows(2).all(|pair| stamp(&pair[0]) <= stamp(&pair[1])) {
            events.sort_by_key(stamp);
        }
        let mut groups = Vec::new();
        let mut input = events.into_iter().peekable();
        while let Some(first) = input.next() {
            let current = stamp(&first);
            let mut group = vec![first];
            while input.peek().is_some_and(|event| !valid || stamp(event) == current) {
                group.push(input.next().unwrap());
            }
            groups.push(group);
        }
        // Empty batches retain the notification semantics of the former encoder.
        if groups.is_empty() { groups.push(Vec::new()); }
        let mut payloads = Vec::with_capacity(groups.len());
        for group in groups {
            let payload = Value::tuple([Value::Int(1), Value::tuple([Value::List(group), Value::Bool(false)])]);
            payloads.push((marshal::dumps(&payload).into(), OnceLock::new()));
        }
        Self { payloads: payloads.into() }
    }

    pub(crate) fn payloads(&self, wait_for_bubble: bool) -> impl Iterator<Item = Value> + '_ {
        self.payloads.iter().map(move |(no_wait, wait)| {
            let bytes = if wait_for_bubble {
                wait.get_or_init(|| {
                    let Ok(Value::Tuple(mut outer)) = marshal::loads(no_wait) else { unreachable!("encoded Destiny envelope") };
                    let Value::Tuple(args) = &mut outer[1] else { unreachable!("encoded Destiny arguments") };
                    args[1] = Value::Bool(true);
                    marshal::dumps(&Value::Tuple(outer)).into()
                })
            } else { no_wait };
            Value::SharedBytes(bytes.clone())
        })
    }
}

#[cfg(test)] mod tests;
