// SPDX-License-Identifier: MIT OR Apache-2.0
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use sha2::{Digest, Sha256};
type RawResult<T> = std::result::Result<T, &'static str>;
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
const SPACE: [char; 4] = [' ', '\n', '\r', '\t'];
const INPUT: &str = "WFT-INPUT";

struct Reader<'a> {
    rest: &'a str,
    remaining: usize,
    refusal: Option<&'static str>,
    build: bool,
}

impl<'a> Reader<'a> {
    fn eat(&mut self, c: char) -> bool {
        self.rest = self.rest.trim_start_matches(SPACE);
        let Some(rest) = self.rest.strip_prefix(c) else {
            return false;
        };
        self.rest = rest;
        true
    }

    // Delegate string escapes and exact number spelling to serde_json. Only
    // scalars go through Value's visitor, which reserves some object keys.
    fn token<T: Deserialize<'a>>(&mut self) -> RawResult<T> {
        let mut stream = serde_json::Deserializer::from_str(self.rest).into_iter();
        let value = stream.next().ok_or(INPUT)?.map_err(|_| INPUT)?;
        self.rest = &self.rest[stream.byte_offset()..];
        Ok(value)
    }

    fn visit(&mut self, depth: usize) -> RawResult<Value> {
        if depth == 0 || self.remaining == 0 {
            self.refusal.get_or_insert("WFT-LIMIT");
        }
        // Syntax and keys of open containers outrank a pending refusal.
        // Skip subsequent subtrees without decoding their keys or strings.
        if self.refusal.is_some() {
            self.token::<&RawValue>()?;
            return Ok(Value::Null);
        }
        self.remaining -= 1;
        let object = self.eat('{');
        if !object && !self.eat('[') {
            return self.token();
        }
        let end = if object { '}' } else { ']' };
        let mut map = serde_json::Map::new();
        let mut items = Vec::new();
        if !self.eat(end) {
            loop {
                if object {
                    let key: String = self.token()?;
                    self.eat(':').then_some(()).ok_or(INPUT)?;
                    if map.contains_key(&key) {
                        self.refusal.get_or_insert("WFT-JSON-DUPLICATE");
                    }
                    let value = self.visit(depth - 1)?;
                    if self.refusal.is_none() {
                        map.insert(key, if self.build { value } else { Value::Null });
                    }
                } else {
                    let item = self.visit(depth - 1)?;
                    if self.build && self.refusal.is_none() {
                        items.push(item);
                    }
                }
                if self.eat(end) {
                    break;
                }
                self.eat(',').then_some(()).ok_or(INPUT)?;
            }
        }
        Ok(if object {
            Value::Object(map)
        } else {
            Value::Array(items)
        })
    }
}

fn read(raw: &str, bytes: usize, depth: usize, work: &mut usize, build: bool) -> RawResult<Value> {
    if raw.len() > bytes || depth == 0 || *work == 0 {
        return Err("WFT-LIMIT");
    }
    let mut reader = Reader {
        rest: raw,
        remaining: *work,
        refusal: None,
        build,
    };
    let value = reader.visit(depth)?;
    if !reader.rest.trim_matches(SPACE).is_empty() {
        return Err(INPUT);
    }
    reader.refusal.map_or(Ok(()), Err)?;
    *work = reader.remaining;
    Ok(value)
}

pub fn checked_json(raw: &str) -> RawResult<Value> {
    checked_json_bounded(raw, raw.len(), 129, 100_000)
}
/// The selected Truss runtime catalog has a four-MiB byte envelope. A thousand
/// records with twelve fields exceeds the general 100,000-value limit even
/// though both original model and binding fit that existing byte envelope.
/// Keep generic transport admission unchanged; this reader grants no authority.
pub fn checked_truss_runtime_catalog_json(raw: &str) -> RawResult<Value> {
    checked_json_bounded(raw, 4 * 1024 * 1024, 129, 1_000_000)
}

#[cfg(test)]
mod truss_runtime_catalog_tests {
    use super::*;

    #[test]
    fn larger_catalog_budget_does_not_change_generic_admission() {
        let raw = format!("[{}]", vec!["0"; 100_000].join(","));
        assert_eq!(checked_json(&raw), Err("WFT-LIMIT"));
        assert_eq!(checked_truss_runtime_catalog_json(&raw).unwrap().as_array().unwrap().len(), 100_000);
    }

    #[test]
    fn runtime_catalog_keeps_byte_depth_value_and_duplicate_limits() {
        let at_limit = format!("[{}]", vec!["0"; 999_999].join(","));
        assert!(checked_truss_runtime_catalog_json(&at_limit).is_ok());
        let over_limit = format!("[{}]", vec!["0"; 1_000_000].join(","));
        assert_eq!(checked_truss_runtime_catalog_json(&over_limit), Err("WFT-LIMIT"));
        assert_eq!(checked_truss_runtime_catalog_json(&" ".repeat(4 * 1024 * 1024 + 1)), Err("WFT-LIMIT"));
        assert_eq!(checked_truss_runtime_catalog_json(&format!("{}0{}", "[".repeat(129), "]".repeat(129))), Err("WFT-LIMIT"));
        assert_eq!(checked_truss_runtime_catalog_json(r#"{"a":1,"\u0061":2}"#), Err("WFT-JSON-DUPLICATE"));
    }
}

/// Bounded transport reader; root depth is one and each value counts once.
/// Parsing is custody only and grants no result release authority.
pub fn checked_json_bounded(
    raw: &str,
    max_bytes: usize,
    max_depth: usize,
    mut max_nodes: usize,
) -> RawResult<Value> {
    checked_json_bounded_charged(raw, max_bytes, max_depth, &mut max_nodes)
}

/// Validate JSON transport bounds and duplicate members without building a
/// `Value` tree. Use when the caller will parse selected raw members itself.
pub fn validate_json_bounded(
    raw: &str,
    max_bytes: usize,
    max_depth: usize,
    mut max_nodes: usize,
) -> RawResult<()> {
    read(raw, max_bytes, max_depth, &mut max_nodes, false).map(drop)
}
/// Same bounded reader with parse visits consumed from the caller's work ledger.
pub fn checked_json_bounded_charged(
    raw: &str,
    max_bytes: usize,
    max_depth: usize,
    remaining_work: &mut usize,
) -> RawResult<Value> {
    read(raw, max_bytes, max_depth, remaining_work, true)
}
#[cfg(test)]
mod bounded_transport_tests {
    use super::{checked_json_bounded_charged, validate_json_bounded};
    #[test]
    fn validate_only_reader_keeps_bounds_and_duplicate_checks() {
        assert!(validate_json_bounded(r#"{"ok":[1,true]}"#, 32, 4, 8).is_ok());
        assert_eq!(
            validate_json_bounded(r#"{"a":1,"\u0061":2}"#, 64, 4, 8),
            Err("WFT-JSON-DUPLICATE")
        );
        assert_eq!(validate_json_bounded("[]", 1, 4, 8), Err("WFT-LIMIT"));
    }
    #[test]
    fn charged_reader_uses_the_callers_actual_remaining_work() {
        let raw = "{\"a\":[1,2]}";
        let mut work = 4;
        assert!(checked_json_bounded_charged(raw, raw.len(), 3, &mut work).is_ok());
        assert_eq!(work, 0);
        let mut work = 3;
        assert!(checked_json_bounded_charged(raw, raw.len(), 3, &mut work).is_err());
        assert_eq!(work, 3);
    }
    use super::*;
    #[test]
    fn ordinary_reserved_looking_objects_survive_every_reader() {
        for key in [
            "$serde_json::private::Number",
            "$serde_json::private::RawValue",
        ] {
            let raw = format!("{{\"{key}\":\"not JSON\",\"sibling\":[1.00e0,true]}}");
            let mut map = serde_json::Map::new();
            map.insert(key.into(), Value::String("not JSON".into()));
            map.insert(
                "sibling".into(),
                Value::Array(vec![
                    serde_json::from_str("1.00e0").unwrap(),
                    Value::Bool(true),
                ]),
            );
            let expected = Value::Object(map);
            assert_eq!(checked_json(&raw).unwrap(), expected);
            assert_eq!(
                checked_json_bounded(&raw, raw.len(), 3, 5).unwrap(),
                expected
            );
            let mut work = 5;
            assert_eq!(
                checked_json_bounded_charged(&raw, raw.len(), 3, &mut work).unwrap(),
                expected
            );
            assert_eq!(work, 0);
        }
    }
    #[test]
    fn byte_limits_count_utf8_and_whitespace() {
        let raw = " \"é\" ";
        assert!(checked_json_bounded(raw, raw.len(), 1, 1).is_ok());
        assert_eq!(
            checked_json_bounded(raw, raw.len() - 1, 1, 1),
            Err("WFT-LIMIT")
        );
    }
    #[test]
    fn depth_counts_root_and_nodes_count_values_not_names() {
        let raw = r#"{"rows":[[null,true]]}"#;
        assert!(checked_json_bounded(raw, raw.len(), 4, 5).is_ok());
        assert_eq!(checked_json_bounded(raw, raw.len(), 3, 5), Err("WFT-LIMIT"));
        assert_eq!(checked_json_bounded(raw, raw.len(), 4, 4), Err("WFT-LIMIT"));
        assert_eq!(checked_json_bounded("null", 4, 0, 1), Err("WFT-LIMIT"));
        assert_eq!(checked_json_bounded("null", 4, 1, 0), Err("WFT-LIMIT"));
    }
    #[test]
    fn first_refusal_survives_only_while_container_syntax_and_keys_are_valid() {
        for (raw, nodes, error) in [
            (r#"{"x":1,"x":2}"#, 2, "WFT-JSON-DUPLICATE"),
            (r#"[{"x":1,"\u0078":2}]"#, 4, "WFT-JSON-DUPLICATE"),
            (r#"{"x":1,"x":2}"#, 1, "WFT-LIMIT"),
            (r#"{"x":1,"x":2,"\ud800":3}"#, 2, "WFT-INPUT"),
            (r#"{"x":1,"x":{"\ud800":3}}"#, 2, "WFT-JSON-DUPLICATE"),
            ("[null,]", 1, "WFT-INPUT"),
            ("[null,]", 0, "WFT-LIMIT"),
        ] {
            let mut work = nodes;
            assert_eq!(checked_json_bounded_charged(raw, raw.len(), 64, &mut work), Err(error));
            assert_eq!(work, nodes);
        }
    }
}
