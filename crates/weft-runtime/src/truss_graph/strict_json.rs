// SPDX-License-Identifier: MIT OR Apache-2.0
//! Numeric-free strict JSON decoder (port of Truss `_acceptance_json.py`
//! and the group-result decoder of `_group_runtime.py`).
//!
//! Admits only objects, arrays, strings, booleans and null: a number token is
//! refused, duplicate object members are refused, and lone surrogate escapes
//! are refused. Two limit profiles exist because the Python reference uses two
//! decoders.

use serde_json::{Map, Value};

/// Why a document was refused. Informational; callers treat all as failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Grammar,
    Resource,
    Unicode,
    DuplicateMember,
    NumericNode,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_bytes: usize,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_members: usize,
}

impl Limits {
    /// `decode_acceptance_json`: 16 MiB, 128 open containers, 100,000 values,
    /// 4,096 array items or object members each.
    pub const ACCEPTANCE: Limits = Limits {
        max_bytes: 16_777_216,
        max_depth: 128,
        max_nodes: 100_000,
        max_members: 4096,
    };
    /// `_decode_group_result`: no count limits beyond the 18.5 MB result bound;
    /// depth is bounded only to keep recursion safe.
    pub const GROUP_RESULT: Limits = Limits {
        max_bytes: 18_500_000,
        max_depth: 512,
        max_nodes: usize::MAX,
        max_members: usize::MAX,
    };
}

/// Decode `original` with the given limits.
pub fn decode(original: &[u8], limits: Limits) -> Result<Value, Refusal> {
    if original.len() > limits.max_bytes {
        return Err(Refusal::Resource);
    }
    let mut decoder = Decoder {
        bytes: original,
        index: 0,
        nodes: 0,
        limits,
    };
    let root = decoder.value(0)?;
    decoder.whitespace();
    if decoder.index != original.len() {
        return Err(Refusal::Grammar);
    }
    Ok(root)
}

/// `decode_acceptance_json`.
pub fn decode_acceptance(original: &[u8]) -> Result<Value, Refusal> {
    decode(original, Limits::ACCEPTANCE)
}

struct Decoder<'a> {
    bytes: &'a [u8],
    index: usize,
    nodes: usize,
    limits: Limits,
}

impl Decoder<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn take(&mut self) -> Option<u8> {
        let byte = self.peek();
        self.index += 1;
        byte
    }

    fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.index += 1;
        }
    }

    fn hex_code(&mut self, reason: Refusal) -> Result<u32, Refusal> {
        let mut value = 0u32;
        for _ in 0..4 {
            let digit = self
                .take()
                .and_then(|b| (b as char).to_digit(16))
                .ok_or(reason)?;
            value = value * 16 + digit;
        }
        Ok(value)
    }

    fn string(&mut self) -> Result<String, Refusal> {
        let start = self.index;
        if self.take() != Some(b'"') {
            return Err(Refusal::Grammar);
        }
        let mut closed = false;
        while self.index < self.bytes.len() {
            let byte = self.take().unwrap_or(0);
            if byte == b'"' {
                closed = true;
                break;
            }
            if byte < 32 {
                return Err(Refusal::Grammar);
            }
            if byte == b'\\' {
                match self.take() {
                    Some(b'u') => {
                        let code = self.hex_code(Refusal::Grammar)?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.take() != Some(b'\\') || self.take() != Some(b'u') {
                                return Err(Refusal::Unicode);
                            }
                            if !(0xDC00..=0xDFFF).contains(&self.hex_code(Refusal::Unicode)?) {
                                return Err(Refusal::Unicode);
                            }
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(Refusal::Unicode);
                        }
                    }
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {}
                    _ => return Err(Refusal::Grammar),
                }
            }
        }
        if !closed {
            return Err(Refusal::Grammar);
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| Refusal::Unicode)?;
        serde_json::from_str::<String>(text).map_err(|_| Refusal::Grammar)
    }

    /// `depth` is the number of containers open around this value.
    fn value(&mut self, depth: usize) -> Result<Value, Refusal> {
        self.whitespace();
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > self.limits.max_nodes || depth > self.limits.max_depth {
            return Err(Refusal::Resource);
        }
        match self.peek() {
            Some(b'"') => self.string().map(Value::String),
            Some(b'{') => {
                self.take();
                self.object(depth + 1)
            }
            Some(b'[') => {
                self.take();
                self.array(depth + 1)
            }
            Some(first @ (b'n' | b't' | b'f')) => {
                let (token, value): (&[u8], Value) = match first {
                    b'n' => (b"null", Value::Null),
                    b't' => (b"true", Value::Bool(true)),
                    _ => (b"false", Value::Bool(false)),
                };
                for expected in token {
                    if self.take() != Some(*expected) {
                        return Err(Refusal::Grammar);
                    }
                }
                Ok(value)
            }
            Some(b'-' | b'0'..=b'9') => Err(Refusal::NumericNode),
            _ => Err(Refusal::Grammar),
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, Refusal> {
        let mut items = Vec::new();
        self.whitespace();
        if self.peek() == Some(b']') {
            self.take();
            return Ok(Value::Array(items));
        }
        loop {
            if items.len() >= self.limits.max_members {
                return Err(Refusal::Resource);
            }
            items.push(self.value(depth)?);
            self.whitespace();
            match self.take() {
                Some(b']') => return Ok(Value::Array(items)),
                Some(b',') => {}
                _ => return Err(Refusal::Grammar),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, Refusal> {
        let mut members = Map::new();
        self.whitespace();
        if self.peek() == Some(b'}') {
            self.take();
            return Ok(Value::Object(members));
        }
        loop {
            self.whitespace();
            if self.peek() != Some(b'"') {
                return Err(Refusal::Grammar);
            }
            if members.len() >= self.limits.max_members {
                return Err(Refusal::Resource);
            }
            let key = self.string()?;
            if members.contains_key(&key) {
                return Err(Refusal::DuplicateMember);
            }
            self.whitespace();
            if self.take() != Some(b':') {
                return Err(Refusal::Grammar);
            }
            let value = self.value(depth)?;
            members.insert(key, value);
            self.whitespace();
            match self.take() {
                Some(b'}') => return Ok(Value::Object(members)),
                Some(b',') => {}
                _ => return Err(Refusal::Grammar),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> Value {
        decode_acceptance(text.as_bytes()).unwrap()
    }

    fn refused(text: &str) -> Refusal {
        decode_acceptance(text.as_bytes()).unwrap_err()
    }

    #[test]
    fn accepts_the_numeric_free_subset() {
        assert_eq!(
            ok(r#" {"a":[true,false,null,"x\u00e9\ud83d\ude00\n"], "b":{}} "#)["a"][3],
            "x\u{e9}\u{1f600}\n"
        );
        assert_eq!(ok("[]"), Value::Array(vec![]));
        assert_eq!(ok("\"\\u0000\""), "\u{0}");
    }

    #[test]
    fn refuses_numbers_in_every_position() {
        for text in ["1", "-1", "[0]", r#"{"a":1.5}"#, r#"{"a":[1e5]}"#, "[-0]"] {
            assert_eq!(refused(text), Refusal::NumericNode, "{text}");
        }
    }

    #[test]
    fn refuses_duplicates_grammar_and_unicode() {
        assert_eq!(refused(r#"{"a":null,"a":null}"#), Refusal::DuplicateMember);
        assert_eq!(
            refused(r#"{"a":null,"\u0061":null}"#),
            Refusal::DuplicateMember
        );
        for text in [
            "",
            "{",
            "[1",
            "[null,]",
            r#"{"a":null,}"#,
            r#"{"a" null}"#,
            "nul",
            "nulll",
            "[] []",
            "{'a':1}",
            "\"a\nb\"",
            "\"\\x\"",
            "\"\\u12\"",
            "tru",
            "[null null]",
        ] {
            assert!(decode_acceptance(text.as_bytes()).is_err(), "{text}");
        }
        for text in [
            r#""\ud800""#,
            r#""\udc00""#,
            r#""\ud800\u0041""#,
            r#""\ud800x""#,
        ] {
            assert_eq!(refused(text), Refusal::Unicode, "{text}");
        }
        assert_eq!(
            decode_acceptance(&[b'"', 0xff, b'"']).unwrap_err(),
            Refusal::Unicode
        );
    }

    #[test]
    fn resource_limits_match_the_reference() {
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(decode_acceptance(deep(129).as_bytes()).is_ok());
        assert_eq!(refused(&deep(130)), Refusal::Resource);
        let leaf = |n: usize| format!("{}null{}", "[".repeat(n), "]".repeat(n));
        assert!(decode_acceptance(leaf(128).as_bytes()).is_ok());
        assert_eq!(refused(&leaf(129)), Refusal::Resource);
        let items = |n: usize| format!("[{}]", vec!["null"; n].join(","));
        assert!(decode_acceptance(items(4096).as_bytes()).is_ok());
        assert_eq!(refused(&items(4097)), Refusal::Resource);
        let members = |n: usize| {
            format!(
                "{{{}}}",
                (0..n)
                    .map(|i| format!("\"k{i}\":null"))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        assert!(decode_acceptance(members(4096).as_bytes()).is_ok());
        assert_eq!(refused(&members(4097)), Refusal::Resource);
        assert_eq!(
            decode(&vec![b' '; 17_000_000], Limits::ACCEPTANCE).unwrap_err(),
            Refusal::Resource
        );
        // The group-result profile has no count limits.
        assert!(decode(items(5000).as_bytes(), Limits::GROUP_RESULT).is_ok());
    }
}
