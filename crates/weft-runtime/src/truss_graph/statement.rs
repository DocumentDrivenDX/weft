// SPDX-License-Identifier: MIT OR Apache-2.0
//! Statement builder (CONTRACT-020 section 2.4).
//!
//! Every statement is `SELECT <cast>(truss.<routine>(<arguments>))`: one
//! schema-qualified installed routine, positional `$n` text parameters cast in
//! the SQL text, SQL `NULL` written inline, bytea as base64 text, one row, one
//! column.

use serde_json::{json, Map, Value};

/// One statement of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<String>,
}

impl Statement {
    pub fn to_json(&self) -> Value {
        self.clone().into_json()
    }

    pub(super) fn into_json(self) -> Value {
        let params = self.params.into_iter().map(|value| {
            Value::Object(Map::from_iter([
                ("family".into(), "text".into()), ("value".into(), Value::String(value)),
            ]))
        }).collect();
        Value::Object(Map::from_iter([
            ("sql".into(), Value::String(self.sql)),
            ("params".into(), Value::Array(params)),
            ("columns".into(), json!(1)),
        ]))
    }
}

/// How a routine's result becomes the single text cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cast {
    /// `pg_catalog.encode(<call>,'base64')` for a bytea result.
    Base64,
    /// `<call>::pg_catalog.text` for a bigint or text result.
    Text,
}

/// Argument list under construction; parameters are numbered densely in
/// argument order.
#[derive(Debug, Default)]
pub struct Args {
    params: Vec<String>,
    parts: Vec<String>,
}

impl Args {
    pub fn new() -> Self {
        Self::default()
    }

    fn param(&mut self, value: &str, cast: &str) -> &mut Self {
        self.params.push(value.to_string());
        self.parts
            .push(format!("${}::pg_catalog.{cast}", self.params.len()));
        self
    }

    pub fn text(&mut self, value: &str) -> &mut Self {
        self.param(value, "text")
    }

    pub fn int4(&mut self, canonical_decimal: &str) -> &mut Self {
        self.param(canonical_decimal, "int4")
    }

    pub fn int8(&mut self, canonical_decimal: &str) -> &mut Self {
        self.param(canonical_decimal, "int8")
    }

    pub fn jsonb(&mut self, canonical_json: &str) -> &mut Self {
        self.param(canonical_json, "jsonb")
    }

    /// A bytea argument sent as standard base64 text and decoded in SQL.
    pub fn bytea_base64(&mut self, base64_text: &str) -> &mut Self {
        self.params.push(base64_text.to_string());
        self.parts.push(format!(
            "pg_catalog.decode(${}::pg_catalog.text,'base64')",
            self.params.len()
        ));
        self
    }

    /// A SQL NULL, never a parameter.
    pub fn null(&mut self, pg_type: &str) -> &mut Self {
        debug_assert!(pg_type.bytes().all(|b| b.is_ascii_alphanumeric()));
        self.parts.push(format!("NULL::pg_catalog.{pg_type}"));
        self
    }

    /// A fixed numeric limit written as a literal.
    pub fn literal(&mut self, digits: u64) -> &mut Self {
        self.parts.push(digits.to_string());
        self
    }

    fn routine(&self, name: &str) -> String {
        debug_assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        format!("truss.{name}({})", self.parts.join(","))
    }

    pub fn ordered_rows(&self, routine: &str) -> Statement {
        let call = self.routine(routine);
        Statement {
            sql: format!("SELECT c.answer FROM {call} WITH ORDINALITY AS c(answer,n) ORDER BY c.n"),
            params: self.params.clone(),
        }
    }

    pub fn call(&self, routine: &str, cast: Cast) -> Statement {
        let call = self.routine(routine);
        let sql = match cast {
            Cast::Base64 => format!("SELECT pg_catalog.encode({call},'base64')"),
            Cast::Text => format!("SELECT {call}::pg_catalog.text"),
        };
        Statement {
            sql,
            params: self.params.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_numbering_null_inlining_and_literals() {
        let mut a = Args::new();
        a.int8("7")
            .int4("3")
            .text("both")
            .null("int4")
            .null("jsonb")
            .int4("1000")
            .literal(8388608)
            .text("rel")
            .text("dig");
        let s = a.call("person_graph_incident_edges", Cast::Base64);
        assert_eq!(
            s.sql,
            "SELECT pg_catalog.encode(truss.person_graph_incident_edges($1::pg_catalog.int8,$2::pg_catalog.int4,$3::pg_catalog.text,NULL::pg_catalog.int4,NULL::pg_catalog.jsonb,$4::pg_catalog.int4,8388608,$5::pg_catalog.text,$6::pg_catalog.text),'base64')"
        );
        assert_eq!(s.params, ["7", "3", "both", "1000", "rel", "dig"]);
    }

    #[test]
    fn bytea_and_text_cast() {
        let mut a = Args::new();
        a.bytea_base64("AAE=").text("x");
        let s = a.call("person_graph_association_partner", Cast::Text);
        assert_eq!(s.sql, "SELECT truss.person_graph_association_partner(pg_catalog.decode($1::pg_catalog.text,'base64'),$2::pg_catalog.text)::pg_catalog.text");
        assert_eq!(s.to_json()["columns"], 1);
        assert_eq!(
            s.to_json()["params"][1],
            json!({"family": "text", "value": "x"})
        );
    }
}
