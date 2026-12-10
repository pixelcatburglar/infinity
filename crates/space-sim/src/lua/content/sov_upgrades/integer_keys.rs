//! JSON object keys remain decimal strings through internally tagged enum buffers.
//! Parse them directly into the final runtime map without an intermediate collection.
use std::{collections::BTreeMap, fmt, marker::PhantomData};
use serde::{Deserialize, Deserializer, de::{Error, MapAccess, Visitor}};

struct Key(i64);
impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = Key;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a decimal i64 JSON object key")
            }
            fn visit_str<E: Error>(self, value: &str) -> Result<Key, E> {
                value.parse().map(Key).map_err(E::custom)
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

pub(super) fn deserialize<'de, D, V>(deserializer: D) -> Result<BTreeMap<i64, V>, D::Error>
where D: Deserializer<'de>, V: Deserialize<'de> {
    struct MapVisitor<V>(PhantomData<V>);
    impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
        type Value = BTreeMap<i64, V>;
        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a JSON object with decimal i64 keys")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut values = BTreeMap::new();
            while let Some((Key(key), value)) = access.next_entry::<Key, V>()? {
                if values.insert(key, value).is_some() {
                    return Err(A::Error::custom("duplicate integer object key"));
                }
            }
            Ok(values)
        }
    }
    deserializer.deserialize_map(MapVisitor(PhantomData))
}
