use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};
use std::fmt;

// Reject duplicate keys before converting to Value; otherwise last-key-wins can
// change evidence identities without the caller noticing.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(Value::Number(v.into())))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(Value::Number(v.into())))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Unique, E> {
                Number::from_f64(v)
                    .map(|n| Unique(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(Value::String(v.into())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Unique, E> {
                Ok(Unique(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = a.next_element::<Unique>()? {
                    out.push(v.0);
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Unique, A::Error> {
                let mut out = Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if out.contains_key(&k) {
                        return Err(de::Error::custom("duplicate key"));
                    }
                    out.insert(k, a.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        deserializer.deserialize_any(V)
    }
}

pub fn object(text: &str) -> Result<Value, &'static str> {
    if text.len() > 1024 * 1024 {
        return Err("response_too_large");
    }
    let text = text.trim().trim_start_matches('\u{feff}').trim();
    fn parse(s: &str) -> Result<Value, &'static str> {
        let v = serde_json::from_str::<Unique>(s)
            .map_err(|_| "invalid_json")?
            .0;
        if !v.is_object() {
            return Err("expected_object");
        }
        Ok(v)
    }
    if text.starts_with('{') {
        if let Ok(v) = parse(text) {
            return Ok(v);
        }
    }
    // Scan a single complete object, respecting escaped quotes and nested arrays.
    let mut start = None;
    let mut end = None;
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    for (i, c) in text.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        if start.is_some() && end.is_none() && c == '"' {
            quoted = true;
            continue;
        }
        if c == '{' {
            if end.is_some() {
                return Err("multiple_objects");
            }
            if depth == 0 {
                start = Some(i);
            }
            depth += 1;
            if depth > 64 {
                return Err("too_deep");
            }
        } else if c == '}' && depth > 0 {
            depth -= 1;
            if depth == 0 {
                end = Some(i + 1);
            }
        }
    }
    match (start, end, depth) {
        (Some(a), Some(b), 0) => parse(&text[a..b]),
        _ => Err("incomplete_object"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_wrapping_without_guessing_content() {
        for prefix in ["", "\u{feff}", "```json\n", "以下是资料：\n"] {
            let s = format!("{prefix}{{\"items\":[{{\"title\":\"a }} \\\" b\"}}]}}");
            assert_eq!(object(&s).unwrap()["items"][0]["title"], "a } \" b");
        }
    }
    #[test]
    fn rejects_ambiguous_and_truncated_objects() {
        for s in [
            "{\"a\":1,\"a\":2}",
            "说明 {} {}",
            "{\"items\":[{}",
            "[]",
            "{a:1}",
            "{\"x\":{\"a\":1,\"a\":2}}",
        ] {
            assert!(object(s).is_err(), "{s}");
        }
    }
}
