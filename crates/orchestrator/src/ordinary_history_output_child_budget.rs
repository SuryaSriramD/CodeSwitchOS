//! Preflight traversal allocates no Value tree. Conservative node/string/copy
//! capacity is charged before serde materializes a complete provider frame.
use super::*;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
struct Seed<'a>(&'a mut usize);
struct Count<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        // Covers the Value node, container growth, map node and the temporary
        // normalized/raw copies made by the existing evidence reducer.
        *self.0 = self
            .0
            .checked_add(256)
            .filter(|n| *n <= RESERVE - 64 * 1024)
            .ok_or_else(|| de::Error::custom("native output node budget exceeded"))?;
        deserializer.deserialize_any(Count(self.0))
    }
}
impl<'de> Visitor<'de> for Count<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("bounded JSON")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_str<E: de::Error>(self, _: &str) -> std::result::Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> std::result::Result<(), A::Error> {
        while sequence.next_element_seed(Seed(&mut *self.0))?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        while map.next_key_seed(Seed(&mut *self.0))?.is_some() {
            map.next_value_seed(Seed(&mut *self.0))?;
        }
        Ok(())
    }
}
pub(super) fn parse(bytes: &[u8], held: usize) -> ParseResult<Value> {
    // Includes escaped-string scratch, raw/normalized text copies and serialized
    // descriptor scratch; the node scan accounts the independent container cost.
    let mut charged = bytes
        .len()
        .checked_mul(8)
        .and_then(|n| n.checked_add(held))
        .filter(|n| *n <= RESERVE - 64 * 1024)
        .ok_or("Original frame exceeds retained decoding budget")?;
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    Seed(&mut charged)
        .deserialize(&mut decoder)
        .map_err(|_| "Original frame is malformed or exceeds its decoded node budget")?;
    decoder
        .end()
        .map_err(|_| "Original frame has trailing data")?;
    serde_json::from_slice(bytes).map_err(|_| "Original provider frame is malformed".into())
}
