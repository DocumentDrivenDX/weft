// SPDX-License-Identifier: MIT OR Apache-2.0
//! Stored-record checks over `records.read` output (CONTRACT-020 section 14.7).
//!
//! This module is a pure checker: it consumes the checked-value envelope emitted by
//! `record_read` — exact text plus typed identity — and re-proves every stored
//! record against the UMF metamodel that produced it. Nothing here performs I/O, drives
//! a database or renders Truss loader SQL; the PostgreSQL adapter stays behind
//! `records.read`.
//!
//! A [`RecordAudit`] is prepared once per accepted source catalog, mirroring the Truss
//! bulk loader: the host supplies a qualified catalog context (type mappings,
//! relationship mappings and the UMF source document texts), and the audit prepares a
//! [`PreparedCoreRecordValues`] and a [`PreparedCoreKeyTuples`] per source document
//! against exactly the UMF revision the loader was qualified against
//! ([`PINNED_UMF_REV`]). Each record is then evaluated through the same evaluator and
//! its key re-derived through the same encoder; the derived bytes must equal the stored
//! `itemKey`, and the transport bucket spelling must equal the stored `bucketKey`.
//!
//! Every disagreement fails closed with a bounded [`RecordAuditError`: first diagnostic
//! wins, details are truncated to [`DIAGNOSTIC_LIMIT`] characters, and unknown or
//! unsupported semantics are refused rather than approximated.
//!
//! | Refusal code | Meaning |
//! |---|---|
//! | `RECORD_AUDIT_CONTEXT_INVALID` | the host-built catalog context is malformed or self-inconsistent |
//! | `RECORD_AUDIT_UMF_RESOURCE_MISMATCH` | an engine resource differs from the pinned revision digest |
//! | `RECORD_AUDIT_SOURCE_REFUSED` | a supplied UMF source document was refused while preparing |
//! | `RECORD_AUDIT_PAGE_INVALID` | the page envelope is not the shape `records.read` emits |
//! | `RECORD_AUDIT_UNKNOWN_TYPE` | a record carries a type id the context does not map |
//! | `RECORD_AUDIT_RECORD_INVALID` | a stored item, its props or its carriers disagree with the model |
//! | `RECORD_AUDIT_EVALUATION_REFUSED` | the UMF evaluator rejected the reconstructed field states |
//! | `RECORD_AUDIT_KEY_DERIVED` | re-derived key or bucket bytes disagree with the stored hex |
//! | `RECORD_AUDIT_LINK_END_INVALID` | a link endpoint's typed key disagrees with the stored endpoint key |
//! | `RECORD_AUDIT_OPTION_INVALID` | a scan option object is not the admitted policy shape |
//! | `RECORD_AUDIT_SCAN_POISONED` | the scan already refused operationally and can no longer be used |
//! | `RECORD_AUDIT_RENDER_REFUSED` | the aggregate report could not be rendered as JSON text |
//! | `STORAGE_FACT_INPUT_INVALID` | a normalized storage-facts document is not the closed `weft-storage-facts/0.1` shape |
//!
//! ## Findings and sampling (W3, CONTRACT-020 section 14.8)
//!
//! [`RecordAuditScan`] turns the fail-closed page checker into a bounded audit
//! report. Its policy is either `full` (the default, every row proved) or a
//! deterministic 1-in-`N` sample. Selection hashes the qualified stored identity
//! — kind, decimal type id and item key — through SHA-256 and takes the first
//! eight bytes as a big-endian integer modulo `N`, so the same input yields the
//! same checked identities across page and byte boundaries and page position
//! never decides. Every row is counted; a records.read failure propagates as a
//! refusal and poisons the session instead of being sampled around. Per-record
//! disagreements become bounded data findings that quote no stored value; the
//! report carries the policy, scanned, checked and skipped counts, the total and
//! omitted finding counts and at most [`MAX_REPORTED_FINDINGS`] findings. A clean
//! sample reports itself as a sample only (`"verifiedFully": false`).
//!
//! ## Normalized storage facts (W3s, CONTRACT-020 section 14.9)
//!
//! [`check_storage_facts_text`] is the structural half of the audit. A backend
//! adapter projects its physical store into one closed `weft-storage-facts/0.1`
//! document — row counts, the ten companion-relation groups, duplicate key groups,
//! guard-hash mismatches, loader-written metadata counters and the load receipt —
//! and the pure checker enforces the invariants `records.read` cannot surface:
//! orphaned or extra companions, duplicate keys, guard hashes, metadata columns,
//! count closures and the whole-load receipt cross-check. Structural checks always
//! run in full regardless of any item sample, issue no statements of their own on
//! any path and never quote stored payloads; findings carry codes, adapter-chosen
//! identity digests and bounded count details. Malformed input refuses as
//! `STORAGE_FACT_INPUT_INVALID`.
//!
//! ## Context schema
//!
//! The context is a host-built JSON object with exactly three members:
//!
//! - `types`: `[{type_id, document_id, module, element,
//!    key: {key_id, key_num, prop_ids},
//!    props: [{prop_id, element, name}]}]`
//! - `rels`: `[{rel_type_id, document_id, module, element,
//!    assoc: {module, element},
//!    endpoints: [{source: {module, element}, target: {module, element}}]}]`
//! - `sources`: `{document_id: umf document text}`; every supplied source must be
//!   referenced by some catalog type.
//!
//! every `prop_ids` entry in the key definition must name a property the type
//! declares; property ids become the `truss.object.props` keys a stored record
//! carries, one cell per present field and none per absent field.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value as J};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use umf_core::{
    core_key_tuple::{prepare_core_key_tuples, PreparedCoreKeyTuples},
    engine::{Capabilities, Engine, ResourceSet, SemanticContext},
    error::Diagnostic,
    record_values::PreparedCoreRecordValues,
    registry::Registry,
    serialization::{read_json_value, Format},
    Context, Utf16, Value,
};

/// The UMF commit for the `umf-v0.10.22` release this audit is qualified against.
pub const PINNED_UMF_REV: &str = "554679eb508367c4449ff989718ee335322b27f4";

/// The five engine resources in [`ResourceSet::new`] order.
pub const ENGINE_RESOURCES: [&str; 5] = [
    "spec/core/schema.json",
    "spec/core/semantic-type-reference.schema.json",
    "spec/core/extension-package.schema.json",
    "spec/metamodel/generated/core-constraints.json",
    "spec/metamodel/generated/domain-policy.json",
];

/// SHA-256 digests of [`ENGINE_RESOURCES`] at [`PINNED_UMF_REV`]. A resource whose
/// text does not hash to these values refuses instead of evaluating records against
/// other resources.
const PINNED_RESOURCE_DIGESTS: [&str; 5] = [
    "1bf29368c989485a1f36e723755c4c4114d8212344ca398f6d4acfb69df3d0b2",
    "6ca58a1eedef6d178cd7927d386821ace5db14b297373f9a9af02173cae14d1f",
    "27d354f712afe51238e99b004b25bef53d34b310a7dc9e05271031c82528a3c7",
    "e8d4b4e9a4c053d36cfaec365c3daceff70a7539fb04c13014dd643a5e297d64",
    "21cb8724b6e051a0ba0277486332a4bf03b7af7a07db08845b5dd066b26cda99",
];

/// The largest page `records.read` can emit (`max_rounds` bound on one scan).
pub const MAX_PAGE_RECORDS: usize = 1_024;

/// Diagnostic details are truncated to this many characters.
pub const DIAGNOSTIC_LIMIT: usize = 256;

/// The versioned token the scan report carries in its `audit` member.
pub const AUDIT_RESULT_SPEC: &str = "weft-record-audit/0.1";

/// The largest number of findings one scan report lists; the rest are counted in
/// `findingsOmitted` so the report payload stays bounded.
pub const MAX_REPORTED_FINDINGS: usize = 32;

/// The largest admitted sample denominator. One-in-one would pass for full without
/// saying so, so `sample` demands `every` from 2 through this bound.
pub const SAMPLE_EVERY_MAX: u64 = 1_000_000;

/// The byte budget `records.read` gives one SQL cell including its envelope; a page
/// text larger than this cannot have come from the read and refuses.
pub const PAGE_TEXT_BUDGET: usize = 8 * 1024 * 1024;

const CODE_CONTEXT_INVALID: &str = "RECORD_AUDIT_CONTEXT_INVALID";
const CODE_RESOURCE_MISMATCH: &str = "RECORD_AUDIT_UMF_RESOURCE_MISMATCH";
const CODE_SOURCE_REFUSED: &str = "RECORD_AUDIT_SOURCE_REFUSED";
const CODE_PAGE_INVALID: &str = "RECORD_AUDIT_PAGE_INVALID";
const CODE_UNKNOWN_TYPE: &str = "RECORD_AUDIT_UNKNOWN_TYPE";
const CODE_RECORD_INVALID: &str = "RECORD_AUDIT_RECORD_INVALID";
const CODE_EVALUATION_REFUSED: &str = "RECORD_AUDIT_EVALUATION_REFUSED";
const CODE_KEY_DERIVED: &str = "RECORD_AUDIT_KEY_DERIVED";
const CODE_LINK_END_INVALID: &str = "RECORD_AUDIT_LINK_END_INVALID";
const CODE_OPTION_INVALID: &str = "RECORD_AUDIT_OPTION_INVALID";
const CODE_SCAN_POISONED: &str = "RECORD_AUDIT_SCAN_POISONED";
const CODE_RENDER_REFUSED: &str = "RECORD_AUDIT_RENDER_REFUSED";

/// One named refusal: the code is a stable token, the detail explains it and is
/// bounded to [`DIAGNOSTIC_LIMIT`] characters.
#[derive(Debug)]
pub struct RecordAuditError {
    /// A `RECORD_AUDIT_*` token from the table above.
    pub code: &'static str,
    /// Bounded human-readable reason.
    pub detail: String,
}

fn refuse(code: &'static str, detail: impl Into<String>) -> RecordAuditError {
    let detail = detail.into();
    let count = detail.chars().count();
    let detail = if count > DIAGNOSTIC_LIMIT {
        format!("{}...", detail.chars().take(DIAGNOSTIC_LIMIT - 3).collect::<String>())
    } else {
        detail
    };
    RecordAuditError { code, detail }
}

impl std::fmt::Display for RecordAuditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.code, self.detail)
    }
}

impl std::error::Error for RecordAuditError {}

/// No extension packages are loaded, so no extension validation is owed.
struct NoCaps;

impl Capabilities for NoCaps {
    fn validate_extension(&mut self, _: u64, _: &Value, _: &SemanticContext) -> Result<Vec<Diagnostic>, Utf16> {
        Ok(vec![])
    }
}

/// The qualified key definition of one catalog type.
#[derive(Clone)]
struct KeyDef {
    key_id: String,
    /// The host catalog's key row ordinal. Without a database connection the checker
    /// cannot re-derive it, so it rides along in key diagnostics rather than being
    /// re-proved here.
    key_num: i64,
    prop_ids: Vec<i64>,
}

/// One qualified record type from the catalog context.
#[derive(Clone)]
struct TypeDef {
    type_id: i64,
    document_id: String,
    module: String,
    element: String,
    key: KeyDef,
    /// Catalog-order `(prop_id, field element, property name)` triples.
    prop_order: Vec<(i64, String, String)>,
    by_name: HashMap<String, i64>,
}

/// One relationship mapping from the catalog context.
#[derive(Clone)]
struct RelDef {
    rel_type_id: i64,
    document_id: String,
    module: String,
    element: String,
    pairs: Vec<((String, String), (String, String))>,
}

/// Per-source-document prepared evaluator and key encoder, prepared once.
struct DocPrep {
    values: PreparedCoreRecordValues,
    keys: PreparedCoreKeyTuples,
}

/// What one checked page proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageReport {
    /// Records in the page.
    pub records: usize,
    /// Node records among them.
    pub nodes: usize,
    /// Link records among them.
    pub links: usize,
}

/// A prepared audit: one engine, one registry, the catalog mappings and one
/// [`DocPrep`] per source document. Preparation happens once per accepted source;
/// [`Self::check_page`] then proves whole pages without re-preparing anything.
pub struct RecordAudit {
    engine: Engine,
    registry: Registry,
    types_by_type: HashMap<(String, String), TypeDef>,
    types_by_id: HashMap<i64, TypeDef>,
    rels_by_type_id: HashMap<i64, RelDef>,
    rels_by_assoc: HashMap<(String, String), RelDef>,
    docs: HashMap<String, DocPrep>,
}

/// Parse UMF JSON text; a malformed payload is a named refusal, never a panic.
fn parse_umf(code: &'static str, text: &str) -> Result<Value, RecordAuditError> {
    read_json_value(&text.encode_utf16().collect::<Vec<_>>(), Format::Json, &mut Context::ordinary())
        .map_err(|e| refuse(code, format!("{} {}", e.code, e.message.to_utf8().unwrap_or_default())))
}

/// Lowercase hex rendering, as PostgreSQL `encode(..., 'hex')` emits.
fn canonical_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}

/// Parse even-length lowercase hex; odd length or any non-hex digit refuses.
fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// Whether `s` is a non-empty even-length lowercase hex string.
fn is_hex(s: &str) -> bool {
    !s.is_empty() && unhex(s).is_some()
}

/// PostgreSQL jsonb::text: object keys ordered by (length, bytes), `, ` and `: `.
/// Item and props text must round-trip through this rendering unchanged, which is
/// what makes the stored text an exact carrier rather than a lossy projection.
fn jb(v: &J) -> String {
    match v {
        J::Object(m) => {
            let mut k: Vec<_> = m.iter().collect();
            k.sort_by(|a, b| (a.0.len(), a.0.as_bytes()).cmp(&(b.0.len(), b.0.as_bytes())));
            format!(
                "{{{}}}",
                k.iter()
                    .map(|(k, v)| format!("{}: {}", serde_json::to_string(k).unwrap(), jb(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        J::Array(a) => format!("[{}]", a.iter().map(jb).collect::<Vec<_>>().join(", ")),
        o => serde_json::to_string(o).unwrap(),
    }
}

/// Refuse any string carrying U+0000 before doing work with it; recurses through
/// arrays and objects.
fn ensure_no_nul(value: &J, at: &str, code: &'static str) -> Result<(), RecordAuditError> {
    match value {
        J::String(s) => {
            if s.contains('\u{0}') {
                return Err(refuse(code, format!("{at}: string contains U+0000")));
            }
        }
        J::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                ensure_no_nul(item, &format!("{at}[{i}]"), code)?;
            }
        }
        J::Object(m) => {
            for (k, v) in m {
                ensure_no_nul(v, &format!("{at}.{}", k.escape_default()), code)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Read one named member of an evaluation result as UTF-8 text when it is a string.
fn umf_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => s.to_utf8().ok(),
        _ => None,
    }
}

/// Read one named member of an evaluation result object.
fn umf_member<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Object(members) => members.iter().find(|(k, _)| k == &Utf16::from(name)).map(|(_, v)| v),
        _ => None,
    }
}

impl RecordAudit {
    /// Prepare one audit from a host-built catalog context and the five engine
    /// resource texts, in [`ENGINE_RESOURCES`] order. Every resource is digest-checked
    /// against [`PINNED_RESOURCE_DIGESTS`] first, so a tree that drifted from
    /// [`PINNED_UMF_REV`] refuses instead of evaluating records against other
    /// resources. Each referenced source document is prepared exactly once here.
    pub fn prepare(context: &J, resources: [&str; 5]) -> Result<Self, RecordAuditError> {
        ensure_no_nul(context, "audit context", CODE_CONTEXT_INVALID)?;
        let mut parsed = Vec::with_capacity(ENGINE_RESOURCES.len());
        for (i, text) in resources.iter().enumerate() {
            let actual = canonical_hex(&Sha256::digest(text.as_bytes()));
            if actual != PINNED_RESOURCE_DIGESTS[i] {
                return Err(refuse(
                    CODE_RESOURCE_MISMATCH,
                    format!("{} digest {} differs from pinned rev {}", ENGINE_RESOURCES[i], actual, PINNED_RESOURCE_DIGESTS[i]),
                ));
            }
            parsed.push(parse_umf(CODE_RESOURCE_MISMATCH, text)?);
        }
        let mut owned = parsed.into_iter();
        let engine = Engine::new(
            ResourceSet::new(owned.next().unwrap(), owned.next().unwrap(), owned.next().unwrap(), owned.next().unwrap(), owned.next().unwrap()),
            &mut Context::ordinary(),
        )
        .map_err(|e| refuse(CODE_RESOURCE_MISMATCH, format!("engine construction refused: {} {}", e.code, e.message.to_utf8().unwrap_or_default())))?;
        let registry = Registry::new();
        let parts = parse_context(context)?;
        let mut types_by_type: HashMap<(String, String), TypeDef> = HashMap::new();
        let mut types_by_id: HashMap<i64, TypeDef> = HashMap::new();
        for ty in parts.types {
            if types_by_id.insert(ty.type_id, ty.clone()).is_some() {
                return Err(refuse(CODE_CONTEXT_INVALID, format!("duplicate type_id {}", ty.type_id)));
            }
            if types_by_type.insert((ty.module.clone(), ty.element.clone()), ty.clone()).is_some() {
                return Err(refuse(CODE_CONTEXT_INVALID, format!("duplicate type {}.{}", ty.module, ty.element)));
            }
        }
        let mut rels_by_type_id: HashMap<i64, RelDef> = HashMap::new();
        let mut rels_by_assoc: HashMap<(String, String), RelDef> = HashMap::new();
        for rel in parts.rels {
            let assoc_ty = types_by_type
                .get(&(rel.module.clone(), rel.element.clone()))
                .ok_or_else(|| refuse(CODE_CONTEXT_INVALID, format!("association {}.{} is not a catalog type", rel.module, rel.element)))?;
            if assoc_ty.document_id != rel.document_id {
                return Err(refuse(
                    CODE_CONTEXT_INVALID,
                    format!("relationship {}.{} lives in another document than its association record", rel.module, rel.element),
                ));
            }
            if rel.rel_type_id != assoc_ty.type_id {
                return Err(refuse(
                    CODE_CONTEXT_INVALID,
                    format!("relationship id {} differs from its association type id {}", rel.rel_type_id, assoc_ty.type_id),
                ));
            }
            for (src, tgt) in &rel.pairs {
                for end in [src, tgt] {
                    if !types_by_type.contains_key(end) {
                        return Err(refuse(CODE_CONTEXT_INVALID, format!("endpoint {}.{} is not a catalog type", end.0, end.1)));
                    }
                }
            }
            if rels_by_type_id.insert(rel.rel_type_id, rel.clone()).is_some() {
                return Err(refuse(CODE_CONTEXT_INVALID, format!("duplicate rel_type_id {}", rel.rel_type_id)));
            }
            if rels_by_assoc.insert((rel.module.clone(), rel.element.clone()), rel.clone()).is_some() {
                return Err(refuse(CODE_CONTEXT_INVALID, format!("duplicate relationship {}.{}", rel.module, rel.element)));
            }
        }
        // Prepare each referenced source document exactly once, in a deterministic
        // order so refusals do not depend on hash iteration.
        let referenced: HashSet<String> = types_by_type.values().map(|ty| ty.document_id.clone()).collect();
        for doc_id in parts.sources.keys() {
            if !referenced.contains(doc_id) {
                return Err(refuse(CODE_CONTEXT_INVALID, format!("source document {} is referenced by no catalog type", doc_id)));
            }
        }
        let mut docs: HashMap<String, DocPrep> = HashMap::new();
        let mut sorted: Vec<&String> = referenced.iter().collect();
        sorted.sort();
        for doc_id in sorted {
            let text = parts.sources.get(doc_id).ok_or_else(|| {
                refuse(CODE_CONTEXT_INVALID, format!("no source document supplied for {}", doc_id))
            })?;
            let source = parse_umf(CODE_SOURCE_REFUSED, text)?;
            let mut caps = NoCaps;
            let values = PreparedCoreRecordValues::prepare(&engine, source.clone(), &mut Context::ordinary()).map_err(|e| {
                refuse(CODE_SOURCE_REFUSED, format!("{doc_id}: {} {}", e.code, e.message.to_utf8().unwrap_or_default()))
            })?;
            let keys = prepare_core_key_tuples(&source, &engine, &registry, &mut caps, &mut Context::ordinary()).map_err(|e| {
                refuse(CODE_SOURCE_REFUSED, format!("{doc_id}: {} {}", e.code, e.message.to_utf8().unwrap_or_default()))
            })?;
            docs.insert(doc_id.clone(), DocPrep { values, keys });
        }
        Ok(Self { engine, registry, types_by_type, types_by_id, rels_by_type_id, rels_by_assoc, docs })
    }

    /// Check one `records.read` success page: exactly `{"records": [...],
    /// "continuation": ...}`. The continuation token is passed through untouched;
    /// only its shape is proved. The first disagreement aborts the whole page.
    pub fn check_page(&self, page: &J) -> Result<PageReport, RecordAuditError> {
        let m = obj_of(page, CODE_PAGE_INVALID, "page")?;
        if !exact_members(m, &["records", "continuation"]) {
            return Err(refuse(CODE_PAGE_INVALID, "the page envelope must carry exactly records and continuation"));
        }
        let records = m.get("records").and_then(J::as_array).ok_or_else(|| {
            refuse(CODE_PAGE_INVALID, "records must be an array")
        })?;
        if records.len() > MAX_PAGE_RECORDS {
            return Err(refuse(CODE_PAGE_INVALID, format!("page holds {} records; the read bound is {}", records.len(), MAX_PAGE_RECORDS)));
        }
        match m.get("continuation") {
            Some(J::Null) | Some(J::String(_)) | None => {}
            _ => return Err(refuse(CODE_PAGE_INVALID, "continuation must be null or a token string")),
        }
        let mut nodes = 0;
        let mut links = 0;
        for (position, record) in records.iter().enumerate() {
            match self.check_record(record, position)? {
                "node" => nodes += 1,
                _ => links += 1,
            }
        }
        Ok(PageReport { records: records.len(), nodes, links })
    }

    /// Check one page given as the text `records.read` returned.
    pub fn check_page_text(&self, page: &str) -> Result<PageReport, RecordAuditError> {
        let parsed: J = serde_json::from_str(page)
            .map_err(|e| refuse(CODE_PAGE_INVALID, format!("page text does not parse: {e}")))?;
        self.check_page(&parsed)
    }

    /// Share one prepared audit so sessions can outlive the preparing scope and be
    /// handed to hosts that carry the audit by reference.
    pub fn into_shared(self) -> Arc<RecordAudit> {
        Arc::new(self)
    }

    /// Prepare one shared audit from the text forms a host carries: one catalog
    /// context document and the five engine resource texts in [`ENGINE_RESOURCES`] order.
    pub fn prepare_text(context: &str, resources: [&str; 5]) -> Result<Arc<RecordAudit>, RecordAuditError> {
        let context: J = serde_json::from_str(context)
            .map_err(|e| refuse(CODE_CONTEXT_INVALID, format!("the context text does not parse: {e}")))?;
        Ok(Self::prepare(&context, resources)?.into_shared())
    }

    /// Start one bounded scan session over this shared audit's prepared proof with
    /// the admitted option object, or no options for the default full policy.
    pub fn scan(this: Arc<Self>, options: Option<&J>) -> Result<RecordAuditScan, RecordAuditError> {
        RecordAuditScan::new(this, options)
    }

    /// Derive the native key-tuple hex of one type's key carriers through exactly the
    /// encoder that wrote the stored rows' key bytes, so a host preflight can compare
    /// its own derivation against what the loader would store. Renders nothing.
    pub fn canary_key_hex(&self, module: &str, element: &str, carriers: &[J]) -> Result<String, RecordAuditError> {
        let ty = self
            .types_by_type
            .get(&(module.to_string(), element.to_string()))
            .ok_or_else(|| refuse(CODE_UNKNOWN_TYPE, format!("{module}.{element}")))?;
        if carriers.len() != ty.key.prop_ids.len() {
            return Err(refuse(
                CODE_RECORD_INVALID,
                format!("key arity {} for {}.{}; the type declares {}", carriers.len(), module, element, ty.key.prop_ids.len()),
            ));
        }
        ensure_no_nul(&J::Array(carriers.to_vec()), "canary key values", CODE_RECORD_INVALID)?;
        self.derive_key_hex(ty, carriers, CODE_KEY_DERIVED)
    }

    /// Re-derive one type's key hex through its document's prepared encoder.
    fn derive_key_hex(&self, ty: &TypeDef, carriers: &[J], code: &'static str) -> Result<String, RecordAuditError> {
        let doc = self.docs.get(&ty.document_id).ok_or_else(|| {
            refuse(CODE_CONTEXT_INVALID, format!("no prepared document for {}", ty.document_id))
        })?;
        let key_id = parse_umf(code, &json!({"module": ty.module, "element": ty.element, "key": ty.key.key_id}).to_string())?;
        let tree = parse_umf(code, &J::Array(carriers.to_vec()).to_string())?;
        let mut caps = NoCaps;
        let encoded = doc.keys.encode_hex(&key_id, &tree, &self.engine, &self.registry, &mut caps, &mut Context::ordinary()).map_err(|e| {
            refuse(code, format!("key encoding refused: {} {}", e.code, e.message.to_utf8().unwrap_or_default()))
        })?;
        let Value::String(key_hex) = encoded else {
            return Err(refuse(code, "the encoder returned no hex"));
        };
        let key_hex = key_hex.to_utf8().map_err(|_| refuse(code, "the encoder returned non-text bytes"))?;
        if unhex(&key_hex).is_none() {
            return Err(refuse(code, "the encoder returned non-hex bytes"));
        }
        Ok(key_hex)
    }
}

/// The audit's check policy: prove every row, or prove a deterministic 1-in-`N`
/// sample selected by the stable digest of each row's qualified stored identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplePolicy {
    /// Prove every row; the default.
    Full,
    /// Prove one row in `every`, chosen by [`identity_digest`] modulo `every`.
    Every(u64),
}

impl SamplePolicy {
    /// The report rendering of this policy: `{"mode":"full"}` or
    /// `{"mode":"sample","every":n}`.
    pub fn to_json(&self) -> J {
        match self {
            SamplePolicy::Full => json!({"mode": "full"}),
            SamplePolicy::Every(n) => json!({"mode": "sample", "every": n}),
        }
    }
}

/// Parse one scan option object. Admitted shapes are exactly `{"mode":"full"}`
/// and `{"mode":"sample","every":n}` with `n` an integer from 2 through
/// [`SAMPLE_EVERY_MAX`]; `None` or JSON null selects [`SamplePolicy::Full`].
/// Anything else refuses as `RECORD_AUDIT_OPTION_INVALID`.
pub fn parse_sample_policy(options: Option<&J>) -> Result<SamplePolicy, RecordAuditError> {
    const CODE: &str = CODE_OPTION_INVALID;
    let Some(options) = options else { return Ok(SamplePolicy::Full) };
    if options.is_null() {
        return Ok(SamplePolicy::Full);
    }
    let m = obj_of(options, CODE, "options")?;
    let mode = text_of(member_of(m, "mode", CODE, "options")?, CODE, "options.mode")?;
    match mode {
        "full" => {
            if m.len() != 1 {
                return Err(refuse(CODE, "options must carry exactly mode when the policy is full"));
            }
            Ok(SamplePolicy::Full)
        }
        "sample" => {
            if !exact_members(m, &["mode", "every"]) {
                return Err(refuse(CODE, "a sample policy must carry exactly mode and every"));
            }
            let every = m.get("every").and_then(J::as_u64).ok_or_else(|| {
                refuse(CODE, "options.every must be an integer")
            })?;
            if !(2..=SAMPLE_EVERY_MAX).contains(&every) {
                return Err(refuse(
                    CODE,
                    format!("options.every must be from 2 through {SAMPLE_EVERY_MAX}; one-in-one would pass for full without saying so"),
                ));
            }
            Ok(SamplePolicy::Every(every))
        }
        other => Err(refuse(CODE, format!("unsupported options.mode {other}"))),
    }
}

/// The stable digest of one qualified stored identity: SHA-256 over the UTF-8 bytes
/// of `kind|typeId|itemKey`, rendered lowercase hex. Kind and item key admit no
/// pipe characters and the type id is a canonical decimal string, so the joining is
/// unambiguous. Page position and byte boundaries never enter the digest.
pub fn identity_digest(kind: &str, type_id: &str, item_key: &str) -> String {
    canonical_hex(&Sha256::digest(format!("{kind}|{type_id}|{item_key}").as_bytes()))
}

/// Whether one identity falls inside the sample: full proves everything; a sample
/// takes the first eight digest bytes as a big-endian integer and keeps the row
/// when that integer modulo `every` is zero. The decision depends on the identity
/// alone, so the same input yields the same checked identities wherever the rows
/// arrive.
pub fn sample_selected(digest_hex: &str, policy: SamplePolicy) -> bool {
    match policy {
        SamplePolicy::Full => true,
        SamplePolicy::Every(every) => {
            let Some(bytes) = unhex(digest_hex) else { return false };
            if bytes.len() < 8 {
                return false;
            }
            let mut value = 0u64;
            for byte in &bytes[..8] {
                value = (value << 8) | u64::from(*byte);
            }
            value % every == 0
        }
    }
}

/// One bounded data finding: a stable refusal code, the stable digest of the
/// affected qualified stored identity when that identity was proved (`None` when
/// the record could not even name one), and a detail bounded to
/// [`DIAGNOSTIC_LIMIT`] characters that quotes no stored item or props value.
#[derive(Debug, Clone)]
pub struct AuditFinding {
    /// A per-record `RECORD_AUDIT_*` token, never an operational one.
    pub code: &'static str,
    /// Lowercase-hex [`identity_digest`] of the affected row, or null when the row
    /// could not name a qualified identity.
    pub identity: Option<String>,
    /// Bounded reason; no stored value rides along.
    pub detail: String,
}

impl AuditFinding {
    fn to_json(&self) -> J {
        json!({"code": self.code, "identity": self.identity, "detail": self.detail})
    }
}

/// The qualified stored identity one record names, proved at the sampling gate:
/// kind node or link, canonical decimal type id, non-empty lowercase-hex item key.
struct GateIdentity {
    kind: String,
    type_id: String,
    item_key: String,
}

fn gate_identity(record: &J) -> Result<GateIdentity, RecordAuditError> {
    const CODE: &str = CODE_RECORD_INVALID;
    let m = obj_of(record, CODE, "record")?;
    if !exact_members(
        m,
        &["kind", "typeId", "itemKey", "item", "props", "bucketKey", "sourceKey", "targetKey"],
    ) {
        return Err(refuse(CODE, "the envelope must carry exactly the eight record members"));
    }
    let member = |name: &str| text_of(m.get(name).unwrap(), CODE, &format!("record.{name}"));
    let kind = member("kind")?.to_string();
    if kind != "node" && kind != "link" {
        return Err(refuse(CODE, "kind must be node or link"));
    }
    // The gate and check_record apply one typeId rule: a canonical i32 decimal
    // string. Parsing the same bound here keeps an overflow id from slipping past
    // sampling as "skipped" while the full checker would refuse it.
    let type_id = member("typeId")?.to_string();
    let type_id_num: i32 = type_id.parse().map_err(|_| refuse(CODE, "typeId must be an integer string"))?;
    if type_id != type_id_num.to_string() {
        return Err(refuse(CODE, "typeId is not its canonical rendering"));
    }
    let item_key = member("itemKey")?.to_string();
    if !is_hex(&item_key) {
        return Err(refuse(CODE, "itemKey must be non-empty lowercase hex"));
    }
    Ok(GateIdentity { kind, type_id, item_key })
}

/// One bounded audit session over prepared pages. [`Self::feed_page`] counts every
/// row, propagates every operational failure as a named refusal that poisons the
/// session, and collects per-record disagreements as bounded data findings under
/// the [`SamplePolicy`] chosen once at construction. [`Self::finish`] renders the
/// aggregate report; a poisoned session refuses instead of reporting.
pub struct RecordAuditScan {
    audit: Arc<RecordAudit>,
    policy: SamplePolicy,
    scanned: usize,
    checked: usize,
    skipped: usize,
    findings_total: usize,
    kept: Vec<AuditFinding>,
    poisoned: bool,
    /// True once the last accepted page carried a null continuation, proving the
    /// session consumed a terminal page. A scan that stopped on a continuation
    /// token, or never took any page, cannot claim full coverage.
    last_page_terminal: bool,
}

impl RecordAuditScan {
    /// Construct one session: prepare nothing (the audit is prepared once by the
    /// host), parse the option object, and start counting at zero.
    pub fn new(audit: Arc<RecordAudit>, options: Option<&J>) -> Result<Self, RecordAuditError> {
        Ok(Self {
            audit,
            policy: parse_sample_policy(options)?,
            scanned: 0,
            checked: 0,
            skipped: 0,
            findings_total: 0,
            kept: Vec::new(),
            poisoned: false,
            last_page_terminal: false,
        })
    }

    /// Construct one session from the option text a host carries: absent or null
    /// selects the documented default full policy.
    pub fn from_options_text(audit: Arc<RecordAudit>, options: Option<&str>) -> Result<Self, RecordAuditError> {
        let parsed = match options {
            None => None,
            Some(text) => Some(
                serde_json::from_str(text)
                    .map_err(|e| refuse(CODE_OPTION_INVALID, format!("the options text does not parse: {e}")))?,
            ),
        };
        Self::new(audit, parsed.as_ref())
    }

    /// The policy this session reports.
    pub fn policy(&self) -> SamplePolicy {
        self.policy
    }

    /// Feed one checked `records.read` success page. Operational failures (an
    /// unparseable text, a malformed envelope, an over-bound page) refuse with a
    /// `RECORD_AUDIT_PAGE_INVALID` code and poison the session; data disagreements
    /// become findings and never stop the page.
    pub fn feed_page(&mut self, page: &J) -> Result<(), RecordAuditError> {
        if self.poisoned {
            return Err(refuse(CODE_SCAN_POISONED, "the scan already refused operationally; start a new scan"));
        }
        let m = match obj_of(page, CODE_PAGE_INVALID, "page") {
            Ok(m) => m,
            Err(e) => return self.fail(e),
        };
        if !exact_members(m, &["records", "continuation"]) {
            return self.fail(refuse(CODE_PAGE_INVALID, "the page envelope must carry exactly records and continuation"));
        }
        let records = match m.get("records").and_then(J::as_array) {
            Some(records) => records,
            None => return self.fail(refuse(CODE_PAGE_INVALID, "records must be an array")),
        };
        if records.len() > MAX_PAGE_RECORDS {
            return self.fail(refuse(
                CODE_PAGE_INVALID,
                format!("page holds {} records; the read bound is {}", records.len(), MAX_PAGE_RECORDS),
            ));
        }
        match m.get("continuation") {
            Some(J::Null) | Some(J::String(_)) | None => {}
            _ => return self.fail(refuse(CODE_PAGE_INVALID, "continuation must be null or a token string")),
        }
        for record in records {
            self.scan_record(record);
        }
        // The page is accepted whole; its continuation now proves whether the scan
        // reached a terminal page or stopped mid-read.
        self.last_page_terminal = matches!(m.get("continuation"), Some(J::Null) | None);
        Ok(())
    }

    /// Feed one page given as the text `records.read` returned. Text beyond the
    /// read's 8 MiB cell budget cannot have come from the read and refuses.
    pub fn feed_page_text(&mut self, page: &str) -> Result<(), RecordAuditError> {
        if self.poisoned {
            return Err(refuse(CODE_SCAN_POISONED, "the scan already refused operationally; start a new scan"));
        }
        if page.len() > PAGE_TEXT_BUDGET {
            return self.fail(refuse(
                CODE_PAGE_INVALID,
                format!("page text is {} bytes; the read budget is {}", page.len(), PAGE_TEXT_BUDGET),
            ));
        }
        match serde_json::from_str(page) {
            Ok(parsed) => self.feed_page(&parsed),
            Err(e) => self.fail(refuse(CODE_PAGE_INVALID, format!("page text does not parse: {e}"))),
        }
    }

    /// Render the bounded aggregate report. A poisoned session refuses instead of
    /// reporting partial numbers.
    pub fn finish(&self) -> Result<J, RecordAuditError> {
        if self.poisoned {
            return Err(refuse(CODE_SCAN_POISONED, "the scan already refused operationally; start a new scan"));
        }
        Ok(json!({
            "audit": AUDIT_RESULT_SPEC,
            "policy": self.policy.to_json(),
            // A full scan claims full verification only when nothing remains and the
            // last accepted page was terminal: any finding keeps this false, and a
            // scan that stopped on a continuation token or never took a page did not
            // prove coverage of the store (contract 14.8).
            "verifiedFully": self.policy == SamplePolicy::Full && self.findings_total == 0 && self.last_page_terminal,
            "scanned": self.scanned,
            "checked": self.checked,
            "skipped": self.skipped,
            "findingsTotal": self.findings_total,
            "findingsOmitted": self.findings_total.saturating_sub(self.kept.len()),
            "findings": self.kept.iter().map(AuditFinding::to_json).collect::<Vec<_>>(),
        }))
    }

    /// Render the bounded aggregate report as JSON text.
    pub fn finish_text(&self) -> Result<String, RecordAuditError> {
        let report = self.finish()?;
        serde_json::to_string(&report)
            .map_err(|e| refuse(CODE_RENDER_REFUSED, format!("the report does not render: {e}")))
    }

    /// Record one operational refusal: poison the session so neither further feeds
    /// nor the report can paper over it, then hand the refusal to the host.
    fn fail(&mut self, error: RecordAuditError) -> Result<(), RecordAuditError> {
        self.poisoned = true;
        Err(error)
    }

    /// Count and classify one record row. The identity gate runs before the sample
    /// decision because sampling needs a proved identity; a gate failure is a data
    /// finding counted as checked, since the row was examined and found invalid
    /// rather than skipped. Only rows with a proved identity that the sample passed
    /// over count as skipped.
    fn scan_record(&mut self, record: &J) {
        self.scanned += 1;
        let gated = match gate_identity(record) {
            Ok(identity) => identity,
            Err(error) => {
                self.checked += 1;
                self.record_finding(error.code, None, error.detail);
                return;
            }
        };
        let digest = identity_digest(&gated.kind, &gated.type_id, &gated.item_key);
        if !sample_selected(&digest, self.policy) {
            self.skipped += 1;
            return;
        }
        self.checked += 1;
        // Position plays no part in what gets proved nor in what a finding says: the
        // report stays identical across page groupings and byte renderings, so the
        // positional prefix the checker writes is stripped and the finding rides the
        // identity digest alone.
        let position = self.scanned - 1;
        if let Err(error) = self.audit.check_record(record, position) {
            let prefix = format!("record {position}");
            let detail = error
                .detail
                .strip_prefix(&prefix)
                .map(|rest| rest.trim_start_matches([':', '.', ' ']).to_owned())
                .unwrap_or_else(|| error.detail.clone());
            self.record_finding(error.code, Some(digest), detail);
        }
    }

    /// Append one bounded data finding, keeping at most [`MAX_REPORTED_FINDINGS`]
    /// in encounter order and counting every finding toward the total.
    fn record_finding(&mut self, code: &'static str, identity: Option<String>, detail: String) {
        self.findings_total += 1;
        if self.kept.len() < MAX_REPORTED_FINDINGS {
            self.kept.push(AuditFinding { code, identity, detail });
        }
    }
}

/// The catalog context split into its three admitted parts.
struct CatalogParts {
    types: Vec<TypeDef>,
    rels: Vec<RelDef>,
    sources: HashMap<String, String>,
}

fn obj_of<'a>(v: &'a J, code: &'static str, what: &str) -> Result<&'a Map<String, J>, RecordAuditError> {
    v.as_object().ok_or_else(|| refuse(code, format!("{what} must be a JSON object")))
}

fn exact_members(m: &Map<String, J>, names: &[&str]) -> bool {
    m.len() == names.len() && names.iter().all(|n| m.contains_key(*n))
}

fn member_of<'a>(m: &'a Map<String, J>, name: &str, code: &'static str, what: &str) -> Result<&'a J, RecordAuditError> {
    m.get(name).ok_or_else(|| refuse(code, format!("{what} lacks member {name}")))
}

fn text_of<'a>(v: &'a J, code: &'static str, what: &str) -> Result<&'a str, RecordAuditError> {
    v.as_str().ok_or_else(|| refuse(code, format!("{what} must be a string")))
}

fn integer_of(v: &J, code: &'static str, what: &str) -> Result<i64, RecordAuditError> {
    v.as_i64().ok_or_else(|| refuse(code, format!("{what} must be an integer")))
}

fn pair_of(v: &J, code: &'static str, what: &str) -> Result<(String, String), RecordAuditError> {
    let m = obj_of(v, code, what)?;
    if !exact_members(m, &["module", "element"]) {
        return Err(refuse(code, format!("{what} must carry exactly module and element")));
    }
    Ok((
        text_of(m.get("module").unwrap(), code, what)?.to_string(),
        text_of(m.get("element").unwrap(), code, what)?.to_string(),
    ))
}

/// Parse and prove the host-built catalog context. Everything not admitted here is
/// refused; nothing is approximated downstream.
fn parse_context(context: &J) -> Result<CatalogParts, RecordAuditError> {
    const CODE: &str = CODE_CONTEXT_INVALID;
    let m = obj_of(context, CODE, "context")?;
    if !exact_members(m, &["types", "rels", "sources"]) {
        return Err(refuse(CODE, "context must carry exactly types, rels and sources"));
    }
    let types_json = m.get("types").and_then(J::as_array).ok_or_else(|| refuse(CODE, "types must be an array"))?;
    let mut types = Vec::with_capacity(types_json.len());
    for (i, entry) in types_json.iter().enumerate() {
        let what = format!("types[{i}]");
        let em = obj_of(entry, CODE, &what)?;
        if !exact_members(em, &["type_id", "document_id", "module", "element", "key", "props"]) {
            return Err(refuse(CODE, format!("{what} must carry exactly type_id, document_id, module, element, key and props")));
        }
        let type_id = integer_of(member_of(em, "type_id", CODE, &what)?, CODE, &what)?;
        if type_id < 1 {
            return Err(refuse(CODE, format!("{what} type_id must be positive")));
        }
        let document_id = text_of(member_of(em, "document_id", CODE, &what)?, CODE, &what)?.to_string();
        if document_id.is_empty() {
            return Err(refuse(CODE, format!("{what} document_id must be non-empty")));
        }
        let module = text_of(member_of(em, "module", CODE, &what)?, CODE, &what)?.to_string();
        let element = text_of(member_of(em, "element", CODE, &what)?, CODE, &what)?.to_string();
        if module.is_empty() || element.is_empty() {
            return Err(refuse(CODE, format!("{what} module and element must be non-empty")));
        }
        let key_json = member_of(em, "key", CODE, &what)?;
        let km = obj_of(key_json, CODE, &format!("{what}.key"))?;
        if !exact_members(km, &["key_id", "key_num", "prop_ids"]) {
            return Err(refuse(CODE, format!("{what}.key must carry exactly key_id, key_num and prop_ids")));
        }
        let key_id = text_of(km.get("key_id").unwrap(), CODE, &format!("{what}.key"))?.to_string();
        if key_id.is_empty() {
            return Err(refuse(CODE, format!("{what}.key key_id must be non-empty")));
        }
        let key_num = integer_of(km.get("key_num").unwrap(), CODE, &format!("{what}.key"))?;
        if key_num < 0 {
            return Err(refuse(CODE, format!("{what}.key key_num must be non-negative")));
        }
        let prop_ids_json = km.get("prop_ids").and_then(J::as_array).ok_or_else(|| refuse(CODE, format!("{what}.key prop_ids must be an array")))?;
        if prop_ids_json.is_empty() {
            return Err(refuse(CODE, format!("{what}.key declares no prop_ids")));
        }
        let mut prop_ids = Vec::with_capacity(prop_ids_json.len());
        for (j, pid) in prop_ids_json.iter().enumerate() {
            let pid = integer_of(pid, CODE, &format!("{what}.key prop_ids[{j}]"))?;
            if pid < 1 || prop_ids.contains(&pid) {
                return Err(refuse(CODE, format!("{what}.key prop_ids[{j}] must be a positive distinct integer")));
            }
            prop_ids.push(pid);
        }
        let props_json = member_of(em, "props", CODE, &what)?.as_array().ok_or_else(|| refuse(CODE, format!("{what}.props must be an array")))?;
        if props_json.is_empty() {
            return Err(refuse(CODE, format!("{what}.props must not be empty")));
        }
        let mut prop_order: Vec<(i64, String, String)> = Vec::with_capacity(props_json.len());
        let mut by_element: HashMap<String, i64> = HashMap::new();
        let mut by_name: HashMap<String, i64> = HashMap::new();
        let mut seen_pids: HashSet<i64> = HashSet::new();
        for (j, prop) in props_json.iter().enumerate() {
            let pwhat = format!("{what}.props[{j}]");
            let pm = obj_of(prop, CODE, &pwhat)?;
            if !exact_members(pm, &["prop_id", "element", "name"]) {
                return Err(refuse(CODE, format!("{pwhat} must carry exactly prop_id, element and name")));
            }
            let pid = integer_of(pm.get("prop_id").unwrap(), CODE, &pwhat)?;
            if pid < 1 || !seen_pids.insert(pid) {
                return Err(refuse(CODE, format!("{pwhat} prop_id must be a positive distinct integer")));
            }
            let pelement = text_of(pm.get("element").unwrap(), CODE, &pwhat)?.to_string();
            let pname = text_of(pm.get("name").unwrap(), CODE, &pwhat)?.to_string();
            if pelement.is_empty() || pname.is_empty() {
                return Err(refuse(CODE, format!("{pwhat} element and name must be non-empty")));
            }
            if by_element.insert(pelement.clone(), pid).is_some() || by_name.insert(pname.clone(), pid).is_some() {
                return Err(refuse(CODE, format!("{pwhat} element or name repeats within the type")));
            }
            prop_order.push((pid, pelement, pname));
        }
        let declared: HashSet<i64> = prop_order.iter().map(|(pid, _, _)| *pid).collect();
        if prop_ids.iter().any(|pid| !declared.contains(pid)) {
            return Err(refuse(CODE, format!("{what} key prop_ids must name declared properties")));
        }
        types.push(TypeDef { type_id, document_id, module, element, key: KeyDef { key_id, key_num, prop_ids }, prop_order, by_name });
    }
    let rels_json = m.get("rels").and_then(J::as_array).ok_or_else(|| refuse(CODE, "rels must be an array"))?;
    let mut rels = Vec::with_capacity(rels_json.len());
    for (i, entry) in rels_json.iter().enumerate() {
        let what = format!("rels[{i}]");
        let em = obj_of(entry, CODE, &what)?;
        if !exact_members(em, &["rel_type_id", "document_id", "module", "element", "assoc", "endpoints"]) {
            return Err(refuse(CODE, format!("{what} must carry exactly rel_type_id, document_id, module, element, assoc and endpoints")));
        }
        let rel_type_id = integer_of(member_of(em, "rel_type_id", CODE, &what)?, CODE, &what)?;
        if rel_type_id < 1 {
            return Err(refuse(CODE, format!("{what} rel_type_id must be positive")));
        }
        let document_id = text_of(member_of(em, "document_id", CODE, &what)?, CODE, &what)?.to_string();
        let module = text_of(member_of(em, "module", CODE, &what)?, CODE, &what)?.to_string();
        let element = text_of(member_of(em, "element", CODE, &what)?, CODE, &what)?.to_string();
        let assoc = pair_of(member_of(em, "assoc", CODE, &what)?, CODE, &format!("{what}.assoc"))?;
        if assoc != (module.clone(), element.clone()) {
            return Err(refuse(CODE, format!("{what} assoc must equal the relationship's own module and element")));
        }
        let endpoints_json = member_of(em, "endpoints", CODE, &what)?.as_array().ok_or_else(|| refuse(CODE, format!("{what}.endpoints must be an array")))?;
        if endpoints_json.is_empty() {
            return Err(refuse(CODE, format!("{what}.endpoints must not be empty")));
        }
        let mut pairs = Vec::with_capacity(endpoints_json.len());
        for (j, endpoint) in endpoints_json.iter().enumerate() {
            let ewhat = format!("{what}.endpoints[{j}]");
            let em2 = obj_of(endpoint, CODE, &ewhat)?;
            if !exact_members(em2, &["source", "target"]) {
                return Err(refuse(CODE, format!("{ewhat} must carry exactly source and target")));
            }
            let src = pair_of(em2.get("source").unwrap(), CODE, &format!("{ewhat}.source"))?;
            let tgt = pair_of(em2.get("target").unwrap(), CODE, &format!("{ewhat}.target"))?;
            pairs.push((src, tgt));
        }
        rels.push(RelDef { rel_type_id, document_id, module, element, pairs });
    }
    let sources_json = member_of(m, "sources", CODE, "context")?;
    let sm = obj_of(sources_json, CODE, "context.sources")?;
    let mut sources: HashMap<String, String> = HashMap::with_capacity(sm.len());
    for (doc_id, text) in sm {
        if doc_id.is_empty() {
            return Err(refuse(CODE, "a source document id must be non-empty"));
        }
        sources.insert(doc_id.clone(), text_of(text, CODE, &format!("context.sources[{doc_id}]"))?.to_string());
    }
    Ok(CatalogParts { types, rels, sources })
}

/// One parsed item's proved shape: key cells' carriers in key order, and the named
/// (non-key) cells by property name.
struct BodyProof {
    carriers: Vec<J>,
    named: Map<String, J>,
    /// For links: the proved `(module, element)` pair of each endpoint, source first.
    endpoints: Option<((String, String), (String, String))>,
}

/// The transport spelling `truss.object_key_bucket.key_bytes` carries as its UTF-8
/// bytes: the key hex prefixed by the tuple profile name. `bucketKey` is the hex of
/// those very bytes; the SHA-256 of them is a different thing entirely — it only ever
/// reaches the guard column (`key_bucket_guard` / `key_sha256`), never `bucketKey`.
fn transport_spelling(item_key_hex: &str) -> String {
    format!("umf-key-tuple-v1:hex:{item_key_hex}")
}

impl RecordAudit {
    /// Route one record by kind and type id, then prove it. Returns `"node"` or
    /// `"link"`. Node records must map to a plain catalog type; link records must
    /// map to a relationship; anything else refuses rather than guessing.
    fn check_record(&self, record: &J, position: usize) -> Result<&'static str, RecordAuditError> {
        const CODE: &str = CODE_RECORD_INVALID;
        let at = format!("record {position}");
        let m = obj_of(record, CODE, &at)?;
        if !exact_members(m, &["kind", "typeId", "itemKey", "item", "props", "bucketKey", "sourceKey", "targetKey"]) {
            return Err(refuse(CODE, format!("{at}: the envelope must carry exactly kind, typeId, itemKey, item, props, bucketKey, sourceKey and targetKey")));
        }
        let kind = text_of(m.get("kind").unwrap(), CODE, &at)?;
        if kind != "node" && kind != "link" {
            return Err(refuse(CODE, format!("{at}: kind must be node or link")));
        }
        let type_id_text = text_of(m.get("typeId").unwrap(), CODE, &format!("{at}.typeId"))?;
        let type_id: i32 = type_id_text.parse().map_err(|_| refuse(CODE, format!("{at}.typeId must be an integer string")))?;
        if type_id.to_string() != type_id_text {
            return Err(refuse(CODE, format!("{at}.typeId is not its canonical rendering")));
        }
        let type_id = type_id as i64;
        let item_key = text_of(m.get("itemKey").unwrap(), CODE, &format!("{at}.itemKey"))?;
        let bucket_key = text_of(m.get("bucketKey").unwrap(), CODE, &format!("{at}.bucketKey"))?;
        let source_key = text_of(m.get("sourceKey").unwrap(), CODE, &format!("{at}.sourceKey"))?;
        let target_key = text_of(m.get("targetKey").unwrap(), CODE, &format!("{at}.targetKey"))?;
        let item_text = text_of(m.get("item").unwrap(), CODE, &format!("{at}.item"))?;
        let props_text = text_of(m.get("props").unwrap(), CODE, &format!("{at}.props"))?;
        if !is_hex(item_key) {
            return Err(refuse(CODE, format!("{at}.itemKey must be non-empty lowercase hex")));
        }
        if !is_hex(bucket_key) {
            return Err(refuse(CODE, format!("{at}.bucketKey must be non-empty lowercase hex")));
        }
        for (name, key) in [("sourceKey", source_key), ("targetKey", target_key)] {
            if !key.is_empty() && !is_hex(key) {
                return Err(refuse(CODE, format!("{at}.{name} must be empty or lowercase hex")));
            }
        }
        if kind == "node" && (!source_key.is_empty() || !target_key.is_empty()) {
            return Err(refuse(CODE, format!("{at}: a node record carries no endpoint keys")));
        }
        if kind == "link" && (source_key.is_empty() || target_key.is_empty()) {
            return Err(refuse(CODE, format!("{at}: a link record carries both endpoint keys")));
        }
        let routed: &'static str = if kind == "node" {
            if self.rels_by_type_id.contains_key(&type_id) {
                return Err(refuse(CODE, format!("{at}: relationship id {type_id} cannot be stored as a node")));
            }
            let ty = self.types_by_id.get(&type_id).ok_or_else(|| {
                refuse(CODE_UNKNOWN_TYPE, format!("{at}: type id {type_id} is not mapped by the context"))
            })?;
            if self.rels_by_assoc.contains_key(&(ty.module.clone(), ty.element.clone())) {
                return Err(refuse(CODE, format!("{at}: {}.{} is relationship-bearing and cannot be stored as a node", ty.module, ty.element)));
            }
            self.check_node(ty, item_text, props_text, item_key, bucket_key, &at)?;
            "node"
        } else {
            let rel = self.rels_by_type_id.get(&type_id).ok_or_else(|| {
                refuse(CODE_UNKNOWN_TYPE, format!("{at}: relationship id {type_id} is not mapped by the context"))
            })?;
            let assoc = self.types_by_type.get(&(rel.module.clone(), rel.element.clone())).ok_or_else(|| {
                refuse(CODE_CONTEXT_INVALID, format!("{}.{} has no catalog type mapping", rel.module, rel.element))
            })?;
            self.check_link(rel, assoc, item_text, props_text, item_key, bucket_key, source_key, target_key, &at)?;
            "link"
        };
        Ok(routed)
    }

    /// Prove one node item: exact-text carriers, qualified triple, key cells, named
    /// values, props agreement, evaluation, derived key bytes and bucket bytes.
    fn check_node(&self, ty: &TypeDef, item_text: &str, props_text: &str, item_key: &str, bucket_key: &str, at: &str) -> Result<(), RecordAuditError> {
        let body = self.prove_item_body("node", ty.document_id.as_str(), ty.module.as_str(), ty.element.as_str(), item_text, at, None)?;
        self.prove_props_and_evaluate(ty, &body, props_text, at)?;
        self.prove_key_bytes(ty, &body.carriers, item_key, bucket_key, CODE_KEY_DERIVED, at)?;
        Ok(())
    }

    /// Prove one link item: the association body plus both typed endpoints proved
    /// against their own types' prepared key encoders and the stored endpoint keys.
    #[allow(clippy::too_many_arguments)]
    fn check_link(&self, rel: &RelDef, assoc: &TypeDef, item_text: &str, props_text: &str, item_key: &str, bucket_key: &str, source_key: &str, target_key: &str, at: &str) -> Result<(), RecordAuditError> {
        let body = self.prove_item_body("link", rel.document_id.as_str(), rel.module.as_str(), rel.element.as_str(), item_text, at, Some((source_key, target_key)))?;
        let Some(ends) = body.endpoints.as_ref() else {
            return Err(refuse(CODE_LINK_END_INVALID, format!("{at}: a link proves no endpoint pair")));
        };
        if !rel.pairs.contains(&ends) {
            return Err(refuse(CODE_LINK_END_INVALID, format!("{at}: endpoints {}.{} -> {}.{} are not mates within one declared endpoint pair", ends.0.0, ends.0.1, ends.1.0, ends.1.1)));
        }
        self.prove_props_and_evaluate(assoc, &body, props_text, at)?;
        self.prove_key_bytes(assoc, &body.carriers, item_key, bucket_key, CODE_KEY_DERIVED, at)?;
        Ok(())
    }

    /// Parse one stored item text, prove its jsonb::text round-trip, its single
    /// member body, the qualified type triple, version, key cells and named values.
    /// Link bodies additionally carry resolved `source`/`target` endpoint objects,
    /// each proved against its own declared type and the stored endpoint key hex;
    /// whether the two resolved sides are mates is decided by the caller, which owns
    /// the relationship's declared endpoint pairs.
    fn prove_item_body(&self, kind: &str, document_id: &str, module: &str, element: &str, item_text: &str, at: &str, endpoints: Option<(&str, &str)>) -> Result<BodyProof, RecordAuditError> {
        const CODE: &str = CODE_RECORD_INVALID;
        let item: J = serde_json::from_str(item_text).map_err(|e| refuse(CODE, format!("{at}.item does not parse: {e}")))?;
        ensure_no_nul(&item, &format!("{at}.item"), CODE)?;
        if jb(&item) != item_text {
            return Err(refuse(CODE, format!("{at}.item text is not its jsonb rendering")));
        }
        let wrapper = obj_of(&item, CODE, &format!("{at}.item"))?;
        if !exact_members(wrapper, &[kind]) {
            return Err(refuse(CODE, format!("{at}.item must be a single-member {} object", kind)));
        }
        let body = obj_of(wrapper.get(kind).unwrap(), CODE, &format!("{at}.item.{kind}"))?;
        let mut members = vec!["type", "key", "values", "version"];
        if endpoints.is_some() {
            members.push("source");
            members.push("target");
        }
        if !exact_members(body, &members) {
            return Err(refuse(CODE, format!("{at}.item.{kind} members do not match the {} shape", kind)));
        }
        let triple = body.get("type").and_then(J::as_array).ok_or_else(|| refuse(CODE, format!("{at}.item.{kind}.type must be an array")))?;
        if triple.len() != 3 {
            return Err(refuse(CODE, format!("{at}.item.{kind}.type must hold three strings")));
        }
        for (i, slot) in triple.iter().enumerate() {
            let expected = [document_id, module, element][i];
            if slot.as_str() != Some(expected) {
                return Err(refuse(CODE, format!("{at}.item.{kind}.type[{i}] disagrees with the qualified mapping")));
            }
        }
        if body.get("version").and_then(J::as_str) != Some("1") {
            return Err(refuse(CODE, format!("{at}.item.{kind}.version must be \"1\"")));
        }
        let key_cells = body.get("key").and_then(J::as_array).ok_or_else(|| refuse(CODE, format!("{at}.item.{kind}.key must be an array")))?;
        let ty = self.types_by_type.get(&(module.to_string(), element.to_string())).ok_or_else(|| {
            refuse(CODE_UNKNOWN_TYPE, format!("{at}: {}.{} is not mapped by the context", module, element))
        })?;
        if key_cells.len() != ty.key.prop_ids.len() {
            return Err(refuse(CODE, format!("{at}.item.{kind}.key arity {} disagrees with the type's {}", key_cells.len(), ty.key.prop_ids.len())));
        }
        for (i, cell) in key_cells.iter().enumerate() {
            prove_cell(cell, CODE, &format!("{at}.item.{kind}.key[{i}]"))?;
        }
        let key_pids: HashSet<i64> = ty.key.prop_ids.iter().copied().collect();
        let named = body.get("values").and_then(J::as_object).ok_or_else(|| refuse(CODE, format!("{at}.item.{kind}.values must be an object")))?;
        let mut named_cells: Map<String, J> = Map::new();
        for (name, cell) in named {
            let pid = *ty.by_name.get(name).ok_or_else(|| refuse(CODE, format!("{at}.item.{kind}.values name {name} is not a property of the type")))?;
            if key_pids.contains(&pid) {
                return Err(refuse(CODE, format!("{at}.item.{kind}.values must not repeat key property {name}")));
            }
            prove_cell(cell, CODE, &format!("{at}.item.{kind}.values.{name}"))?;
            named_cells.insert(name.clone(), cell.clone());
        }
        let carriers = key_cells.iter().map(reverse_cell).collect::<Result<Vec<_>, _>>()?;
        let mut ends: Option<((String, String), (String, String))> = None;
        if let Some((source_key, target_key)) = endpoints {
            let src = self.prove_endpoint(body.get("source").unwrap(), source_key, "source", at)?;
            let tgt = self.prove_endpoint(body.get("target").unwrap(), target_key, "target", at)?;
            ends = Some((src, tgt));
        }
        Ok(BodyProof { carriers, named: named_cells, endpoints: ends })
    }

    /// Prove one resolved endpoint object: its qualified triple must resolve to a
    /// catalog type, and re-deriving its key carriers through that type's encoder
    /// must equal the stored endpoint key hex. Returns the proved `(module, element)`
    /// so the caller can check the two sides are mates in one declared pair.
    fn prove_endpoint(&self, end: &J, stored_key: &str, side: &str, at: &str) -> Result<(String, String), RecordAuditError> {
        const CODE: &str = CODE_LINK_END_INVALID;
        let em = obj_of(end, CODE, &format!("{at}.endpoint {side}"))?;
        if !exact_members(em, &["type", "key"]) {
            return Err(refuse(CODE, format!("{at}.endpoint {side} must carry exactly type and key")));
        }
        let triple = em.get("type").and_then(J::as_array).ok_or_else(|| refuse(CODE, format!("{at}.endpoint {side}.type must be an array")))?;
        if triple.len() != 3 {
            return Err(refuse(CODE, format!("{at}.endpoint {side}.type must hold three strings")));
        }
        let texts = [
            triple[0].as_str().unwrap_or_default().to_string(),
            triple[1].as_str().unwrap_or_default().to_string(),
            triple[2].as_str().unwrap_or_default().to_string(),
        ];
        let st = self.types_by_type.get(&(texts[1].clone(), texts[2].clone())).ok_or_else(|| {
            refuse(CODE_UNKNOWN_TYPE, format!("{at}.endpoint {side} names unmapped type {}.{}", texts[1], texts[2]))
        })?;
        if [st.document_id.as_str(), st.module.as_str(), st.element.as_str()] != [texts[0].as_str(), texts[1].as_str(), texts[2].as_str()] {
            return Err(refuse(CODE, format!("{at}.endpoint {side}.type disagrees with the qualified mapping of {}.{}", texts[1], texts[2])));
        }
        let cells = em.get("key").and_then(J::as_array).ok_or_else(|| refuse(CODE, format!("{at}.endpoint {side}.key must be an array")))?;
        if cells.len() != st.key.prop_ids.len() {
            return Err(refuse(CODE, format!("{at}.endpoint {side}.key arity {} disagrees with the type's {}", cells.len(), st.key.prop_ids.len())));
        }
        for (i, cell) in cells.iter().enumerate() {
            prove_cell(cell, CODE_RECORD_INVALID, &format!("{at}.endpoint {side}.key[{i}]"))?;
        }
        let carriers = cells.iter().map(reverse_cell).collect::<Result<Vec<_>, _>>()?;
        let derived = self.derive_key_hex(st, &carriers, CODE)?;
        if derived != stored_key {
            return Err(refuse(CODE, format!("{at}.endpoint {side} derives {derived}, stored {stored_key}")));
        }
        Ok((st.module.clone(), st.element.clone()))
    }

    /// Prove the stored props agree with the item's present cells exactly — same
    /// property ids, same cells, nothing extra, nothing missing — then reconstruct
    /// the field-state array in catalog order and run it through the prepared
    /// evaluator. Absent fields stay absent; an explicit null cell is a present
    /// field whose value is null, and only nullability admits it.
    fn prove_props_and_evaluate(&self, ty: &TypeDef, body: &BodyProof, props_text: &str, at: &str) -> Result<(), RecordAuditError> {
        const CODE: &str = CODE_RECORD_INVALID;
        let props: J = serde_json::from_str(props_text).map_err(|e| refuse(CODE, format!("{at}.props does not parse: {e}")))?;
        ensure_no_nul(&props, &format!("{at}.props"), CODE)?;
        if jb(&props) != props_text {
            return Err(refuse(CODE, format!("{at}.props text is not its jsonb rendering")));
        }
        let pm = obj_of(&props, CODE, &format!("{at}.props"))?;
        let mut expected: HashMap<i64, J> = HashMap::new();
        for (i, pid) in ty.key.prop_ids.iter().enumerate() {
            expected.insert(*pid, body.carriers[i].clone());
        }
        for (name, cell) in &body.named {
            let pid = *ty.by_name.get(name).ok_or_else(|| refuse(CODE, format!("{at}: values name {name} is not a property of the type")))?;
            expected.insert(pid, reverse_cell(cell)?);
        }
        let mut seen: HashSet<i64> = HashSet::new();
        for (key, cell) in pm {
            let pid: i64 = key.parse().map_err(|_| refuse(CODE, format!("{at}.props key {key} is not a property id")))?;
            if *key != pid.to_string() {
                return Err(refuse(CODE, format!("{at}.props key {key} is not its canonical rendering")));
            }
            if !seen.insert(pid) {
                return Err(refuse(CODE, format!("{at}.props repeats property {pid}")));
            }
            let want = expected.get(&pid).ok_or_else(|| refuse(CODE, format!("{at}.props carries property {pid} which the item does not present")))?;
            let got_carrier = cell_to_carrier(cell, CODE, &format!("{at}.props.{key}"))?;
            if &got_carrier != want {
                return Err(refuse(CODE, format!("{at}.props property {pid} disagrees with the item's cell")));
            }
        }
        if seen.len() != expected.len() {
            return Err(refuse(CODE, format!("{at}.props presents {} properties, the item presents {}", seen.len(), expected.len())));
        }
        // Reconstruct the field-state array in catalog order and evaluate.
        let doc = self.docs.get(&ty.document_id).ok_or_else(|| {
            refuse(CODE_CONTEXT_INVALID, format!("no prepared document for {}", ty.document_id))
        })?;
        let mut entries: Vec<J> = Vec::with_capacity(ty.prop_order.len());
        for (pid, felement, _name) in &ty.prop_order {
            match expected.get(pid) {
                Some(carrier) => entries.push(json!({"field": {"module": ty.module, "element": felement}, "state": "present", "value": carrier})),
                None => entries.push(json!({"field": {"module": ty.module, "element": felement}, "state": "absent"})),
            }
        }
        let identity = parse_umf(CODE_EVALUATION_REFUSED, &json!({"module": ty.module, "element": ty.element}).to_string())?;
        let tree = parse_umf(CODE_EVALUATION_REFUSED, &J::Array(entries).to_string())?;
        let result = doc.values.evaluate(&self.engine, &identity, &tree, &mut Context::ordinary()).map_err(|e| {
            refuse(CODE_EVALUATION_REFUSED, format!("{} {}", e.code, e.message.to_utf8().unwrap_or_default()))
        })?;
        let valid = umf_member(&result, "validation").and_then(|v| umf_member(v, "valid")) == Some(&Value::Bool(true));
        if !valid {
            // The evaluator's own error diagnostics are what tell a required field
            // left absent apart from one carrying an explicit null, so the first
            // error diagnostic names the failure inside the bounded detail.
            let mut detail = "the UMF evaluator rejected the reconstructed field states".to_string();
            if let Some(Value::Array(diags)) = umf_member(&result, "validation").and_then(|v| umf_member(v, "diagnostics")) {
                if let Some(first) = diags.iter().find(|d| umf_member(d, "severity").and_then(umf_text).as_deref() == Some("error")) {
                    let code = umf_member(first, "code").and_then(umf_text).unwrap_or_default();
                    let path = umf_member(first, "path").and_then(umf_text).unwrap_or_default();
                    let message = umf_member(first, "message").and_then(umf_text).unwrap_or_default();
                    detail = format!("the UMF evaluator rejected the reconstructed field states: {code} at {path}: {message}");
                }
            }
            return Err(refuse(CODE_EVALUATION_REFUSED, detail));
        }
        Ok(())
    }

    /// Re-derive the item key and the transport bucket spelling; both must equal the
    /// stored hex exactly.
    fn prove_key_bytes(&self, ty: &TypeDef, carriers: &[J], item_key: &str, bucket_key: &str, code: &'static str, at: &str) -> Result<(), RecordAuditError> {
        let derived = self.derive_key_hex(ty, carriers, code)?;
        if derived != item_key {
            return Err(refuse(code, format!("{at}: re-derived key {derived}, stored {item_key} (catalog key {}#{})", ty.key.key_id, ty.key.key_num)));
        }
        let expected_bucket = canonical_hex(transport_spelling(&derived).as_bytes());
        if expected_bucket != bucket_key {
            return Err(refuse(code, format!("{at}: bucket bytes disagree with the transport spelling of the stored key")));
        }
        Ok(())
    }
}

/// Prove one scalar cell of the shape `truss.valid_scalar_cell` admits: kind-tagged
/// with exactly the members its family carries. Binary text is standard base64 and
/// must round-trip canonically.
fn prove_cell(cell: &J, code: &'static str, at: &str) -> Result<(), RecordAuditError> {
    let cm = obj_of(cell, code, at)?;
    let kind = cm.get("kind").and_then(J::as_str).ok_or_else(|| refuse(code, format!("{at}.kind must be a string")))?;
    match kind {
        "null" => {
            if cm.len() != 1 {
                return Err(refuse(code, format!("{at}: the null cell carries no other member")));
            }
        }
        "string" | "integer" | "decimal" => {
            if !exact_members(cm, &["kind", "text"]) {
                return Err(refuse(code, format!("{at}: a {kind} cell carries exactly kind and text")));
            }
            text_of(cm.get("text").unwrap(), code, at)?;
        }
        "boolean" => {
            if !exact_members(cm, &["kind", "value"]) {
                return Err(refuse(code, format!("{at}: a boolean cell carries exactly kind and value")));
            }
            if !cm.get("value").unwrap().is_boolean() {
                return Err(refuse(code, format!("{at}: a boolean cell value must be a boolean")));
            }
        }
        "binary" => {
            if !exact_members(cm, &["kind", "text"]) {
                return Err(refuse(code, format!("{at}: a binary cell carries exactly kind and text")));
            }
            let text = text_of(cm.get("text").unwrap(), code, at)?;
            let bytes = STANDARD.decode(text).map_err(|_| refuse(code, format!("{at}: binary text is not base64")))?;
            if STANDARD.encode(&bytes) != text {
                return Err(refuse(code, format!("{at}: binary text is not its canonical base64 rendering")));
            }
        }
        other => return Err(refuse(code, format!("{at}: unsupported cell family {other}"))),
    }
    Ok(())
}

/// One admitted cell rendered back as its UMF carrier: JSON null for the null cell,
/// otherwise exactly one typed wrapper the loader's `cell_of` came from.
fn reverse_cell(cell: &J) -> Result<J, RecordAuditError> {
    const CODE: &str = CODE_RECORD_INVALID;
    let cm = obj_of(cell, CODE, "cell")?;
    let kind = cm.get("kind").and_then(J::as_str).ok_or_else(|| refuse(CODE, "cell kind must be a string"))?;
    let text = |name: &str| -> Result<J, RecordAuditError> {
        cm.get(name)
            .and_then(J::as_str)
            .map(|s| J::String(s.to_string()))
            .ok_or_else(|| refuse(CODE, format!("{kind} cell lacks its {name} text")))
    };
    match kind {
        "null" => Ok(J::Null),
        "string" => Ok(json!({"string": text("text")?})),
        "integer" => Ok(json!({"integerToken": text("text")?})),
        "decimal" => Ok(json!({"decimalToken": text("text")?})),
        "boolean" => Ok(json!({"boolean": cm.get("value").and_then(J::as_bool).map(J::Bool).ok_or_else(|| refuse(CODE, "boolean cell lacks its value"))?})),
        "binary" => {
            let raw = text("text")?.as_str().ok_or_else(|| refuse(CODE, "binary cell text must be a string"))?.to_string();
            let bytes = STANDARD.decode(raw).map_err(|_| refuse(CODE, "binary cell text is not base64"))?;
            Ok(json!({"binaryHex": canonical_hex(&bytes)}))
        }
        other => Err(refuse(CODE, format!("unsupported cell family {other}"))),
    }
}

/// A stored props cell rendered back as its UMF carrier, with the same family rules.
fn cell_to_carrier(cell: &J, code: &'static str, at: &str) -> Result<J, RecordAuditError> {
    prove_cell(cell, code, at)?;
    reverse_cell(cell)
}

// ---------------------------------------------------------------------------
// Normalized storage facts (W3s, CONTRACT-020 section 14.9)
// ---------------------------------------------------------------------------

/// The wire-spec token of a normalized storage-facts document. A backend adapter
/// projects its physical store into this closed shape; the pure checker below owns
/// only the fact schema and the structural invariants on top of it, so it runs on
/// any conforming backend without knowing the physical projection.
pub const STORAGE_FACTS_SPEC: &str = "weft-storage-facts/0.1";

const CODE_STORAGE_FACT_INVALID: &str = "STORAGE_FACT_INPUT_INVALID";

const FINDING_ORPHAN: &str = "STORAGE_FACT_ORPHAN";
const FINDING_DUPLICATE: &str = "STORAGE_FACT_DUPLICATE";
const FINDING_GUARD_HASH: &str = "STORAGE_FACT_GUARD_HASH";
const FINDING_METADATA: &str = "STORAGE_FACT_METADATA";
const FINDING_COUNT_MISMATCH: &str = "STORAGE_FACT_COUNT_MISMATCH";
const FINDING_RECEIPT_MISMATCH: &str = "STORAGE_FACT_RECEIPT_MISMATCH";

/// The closed set of companion relations, in canonical finding order. Every
/// document enumerates each relation exactly once; `rows` counts stored rows on
/// the left whose counterpart on the right is missing.
const COMPANION_RELATIONS: [&str; 10] = [
    "item_without_object",
    "object_without_item",
    "object_without_bucket",
    "bucket_without_object",
    "bucket_without_guard",
    "guard_without_bucket",
    "edge_source_missing",
    "edge_target_missing",
    "link_item_without_edge",
    "edge_without_link_item",
];

const COUNT_MEMBERS: [&str; 7] = ["objects", "items", "nodes", "links", "buckets", "guards", "edges"];
const DUPLICATE_MEMBERS: [&str; 2] = ["bucketKeys", "itemKeys"];
const GUARD_MEMBERS: [&str; 1] = ["hashMismatched"];
const METADATA_MEMBERS: [&str; 4] = ["objectColumns", "itemColumns", "keySpellings", "edgeEndTypes"];

/// The bound on how many identity digests one companion group may name.
const MAX_COMPANION_EXAMPLES: usize = 8;

/// One parsed companion group: the discrepancy count plus the adapter's bounded
/// sample of affected identity digests (never stored payloads).
struct CompanionGroup {
    rows: u64,
    examples: Vec<String>,
}

/// The seven row-count carriers, each an exact canonical decimal string.
struct ParsedCounts {
    objects: u64,
    items: u64,
    nodes: u64,
    links: u64,
    buckets: u64,
    guards: u64,
    edges: u64,
}

/// One fully proved storage-facts document, ready for evaluation.
struct ParsedFacts {
    /// `(recordCount, exact text carrier)` when a load receipt exists.
    receipt: Option<(u64, String)>,
    counts: ParsedCounts,
    /// One group per [`COMPANION_RELATIONS`] entry, in canonical order.
    companions: Vec<CompanionGroup>,
    /// `[bucketKeys, itemKeys]` duplicate-key group counts.
    duplicates: [u64; 2],
    guard_mismatch: u64,
    /// `[objectColumns, itemColumns, keySpellings, edgeEndTypes]`.
    metadata: [u64; 4],
}

/// One canonical decimal carrier: `"0"` or digits without a leading zero, within
/// `u64`. Anything else refuses rather than passing as a silent rewrite.
fn facts_decimal(v: &J, what: &str) -> Result<u64, RecordAuditError> {
    const CODE: &str = CODE_STORAGE_FACT_INVALID;
    let s = text_of(v, CODE, what)?;
    let bytes = s.as_bytes();
    let canonical = s == "0"
        || (!bytes.is_empty() && bytes[0].is_ascii_digit() && bytes[0] != b'0' && bytes.iter().all(u8::is_ascii_digit));
    if !canonical {
        return Err(refuse(CODE, format!("{what} must be a canonical decimal string")));
    }
    s.parse::<u64>().map_err(|_| refuse(CODE, format!("{what} exceeds the u64 bound")))
}

/// A companion example is a lowercase-hex digest the adapter chose for the affected
/// row identity: nonempty, even length, at most 64 characters.
fn prove_digest(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.len() % 2 == 0
        && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Parse and prove one normalized storage-facts document. Everything not admitted
/// here is refused; nothing is approximated downstream.
fn parse_storage_facts(root: &J) -> Result<ParsedFacts, RecordAuditError> {
    const CODE: &str = CODE_STORAGE_FACT_INVALID;
    let m = obj_of(root, CODE, "storage facts")?;
    if !exact_members(m, &["facts", "receipt", "counts", "companions", "duplicates", "guards", "metadata"]) {
        return Err(refuse(CODE, "storage facts must carry exactly facts, receipt, counts, companions, duplicates, guards and metadata"));
    }
    if text_of(member_of(m, "facts", CODE, "storage facts")?, CODE, "facts token")? != STORAGE_FACTS_SPEC {
        return Err(refuse(CODE, format!("facts token must be {STORAGE_FACTS_SPEC}")));
    }

    // The receipt is either explicitly absent or present with an exact count; the
    // two states are different claims and never collapse into one another.
    let receipt_m = obj_of(member_of(m, "receipt", CODE, "receipt")?, CODE, "receipt")?;
    let state = text_of(member_of(receipt_m, "state", CODE, "receipt")?, CODE, "receipt state")?;
    let receipt = match state {
        "absent" => {
            if !exact_members(receipt_m, &["state"]) {
                return Err(refuse(CODE, "an absent receipt carries exactly state"));
            }
            None
        }
        "present" => {
            if !exact_members(receipt_m, &["state", "recordCount"]) {
                return Err(refuse(CODE, "a present receipt carries exactly state and recordCount"));
            }
            let count = facts_decimal(member_of(receipt_m, "recordCount", CODE, "receipt")?, "receipt recordCount")?;
            let text = text_of(member_of(receipt_m, "recordCount", CODE, "receipt")?, CODE, "receipt recordCount")?.to_string();
            Some((count, text))
        }
        _ => return Err(refuse(CODE, "receipt state must be absent or present")),
    };

    let counts_m = obj_of(member_of(m, "counts", CODE, "counts")?, CODE, "counts")?;
    if !exact_members(counts_m, &COUNT_MEMBERS) {
        return Err(refuse(CODE, "counts must carry exactly objects, items, nodes, links, buckets, guards and edges"));
    }
    let mut get_count = |name: &str| facts_decimal(member_of(counts_m, name, CODE, "counts")?, &format!("counts.{name}"));
    let counts = ParsedCounts {
        objects: get_count("objects")?,
        items: get_count("items")?,
        nodes: get_count("nodes")?,
        links: get_count("links")?,
        buckets: get_count("buckets")?,
        guards: get_count("guards")?,
        edges: get_count("edges")?,
    };

    // Companions: exactly one group per closed relation, in any order; every
    // relation must be enumerated so coverage is explicit, zero rows included.
    let list = member_of(m, "companions", CODE, "companions")?
        .as_array()
        .ok_or_else(|| refuse(CODE, "companions must be an array"))?;
    let mut slots: Vec<Option<CompanionGroup>> = (0..COMPANION_RELATIONS.len()).map(|_| None).collect();
    for entry in list {
        let em = obj_of(entry, CODE, "companion group")?;
        if !exact_members(em, &["relation", "rows"]) && !exact_members(em, &["relation", "rows", "examples"]) {
            return Err(refuse(CODE, "a companion group carries exactly relation and rows, optionally plus examples"));
        }
        let relation = text_of(member_of(em, "relation", CODE, "companion group")?, CODE, "companion relation")?;
        let Some(slot) = COMPANION_RELATIONS.iter().position(|r| *r == relation) else {
            return Err(refuse(CODE, "companion relation is outside the closed set"));
        };
        if slots[slot].is_some() {
            return Err(refuse(CODE, "each companion relation appears exactly once"));
        }
        let rows = facts_decimal(member_of(em, "rows", CODE, "companion group")?, "companion rows")?;
        let examples = match em.get("examples") {
            None => Vec::new(),
            Some(v) => {
                let arr = v.as_array().ok_or_else(|| refuse(CODE, "companion examples must be an array"))?;
                if arr.len() > MAX_COMPANION_EXAMPLES {
                    return Err(refuse(CODE, "companion examples exceed the bounded group size"));
                }
                let mut out = Vec::with_capacity(arr.len());
                for digest in arr {
                    let d = text_of(digest, CODE, "companion example")?;
                    if !prove_digest(d) {
                        return Err(refuse(CODE, "companion examples must be lowercase-hex digests of even length at most 64 characters"));
                    }
                    out.push(d.to_string());
                }
                out
            }
        };
        slots[slot] = Some(CompanionGroup { rows, examples });
    }
    let companions = slots
        .into_iter()
        .enumerate()
        .map(|(slot, group)| group.ok_or_else(|| refuse(CODE, format!("companions must enumerate {}", COMPANION_RELATIONS[slot]))))
        .collect::<Result<Vec<_>, _>>()?;

    let dup_m = obj_of(member_of(m, "duplicates", CODE, "duplicates")?, CODE, "duplicates")?;
    if !exact_members(dup_m, &DUPLICATE_MEMBERS) {
        return Err(refuse(CODE, "duplicates must carry exactly bucketKeys and itemKeys"));
    }
    let duplicates = [
        facts_decimal(member_of(dup_m, "bucketKeys", CODE, "duplicates")?, "duplicates.bucketKeys")?,
        facts_decimal(member_of(dup_m, "itemKeys", CODE, "duplicates")?, "duplicates.itemKeys")?,
    ];

    let guard_m = obj_of(member_of(m, "guards", CODE, "guards")?, CODE, "guards")?;
    if !exact_members(guard_m, &GUARD_MEMBERS) {
        return Err(refuse(CODE, "guards must carry exactly hashMismatched"));
    }
    let guard_mismatch = facts_decimal(member_of(guard_m, "hashMismatched", CODE, "guards")?, "guards.hashMismatched")?;

    let meta_m = obj_of(member_of(m, "metadata", CODE, "metadata")?, CODE, "metadata")?;
    if !exact_members(meta_m, &METADATA_MEMBERS) {
        return Err(refuse(CODE, "metadata must carry exactly objectColumns, itemColumns, keySpellings and edgeEndTypes"));
    }
    let metadata = [
        facts_decimal(member_of(meta_m, "objectColumns", CODE, "metadata")?, "metadata.objectColumns")?,
        facts_decimal(member_of(meta_m, "itemColumns", CODE, "metadata")?, "metadata.itemColumns")?,
        facts_decimal(member_of(meta_m, "keySpellings", CODE, "metadata")?, "metadata.keySpellings")?,
        facts_decimal(member_of(meta_m, "edgeEndTypes", CODE, "metadata")?, "metadata.edgeEndTypes")?,
    ];

    Ok(ParsedFacts { receipt, counts, companions, duplicates, guard_mismatch, metadata })
}

/// Evaluate one proved document into the bounded report. Findings come in a fixed
/// canonical order — companion groups, duplicate groups, guard hashes, metadata
/// counters, count bounds, closure identities, receipt cross-check — so hosts can
/// compare reports across runs and backends deterministically.
fn evaluate_storage_facts(p: &ParsedFacts) -> J {
    let mut total = 0usize;
    let mut kept: Vec<AuditFinding> = Vec::new();
    let mut emit = |code: &'static str, identity: Option<String>, detail: String| {
        total += 1;
        if kept.len() < MAX_REPORTED_FINDINGS {
            kept.push(AuditFinding { code, identity, detail });
        }
    };
    let c = &p.counts;

    // 1. Companion groups in canonical relation order. A group with named examples
    // reports one identity-carrying finding per example; a group without them
    // reports once at group level. Neither ever quotes a stored payload. Examples
    // can only describe rows the group actually counted: naming more identities
    // than rows — any example over a zero-row group included — contradicts itself
    // and reports as one clear finding rather than one per example.
    for (relation, group) in COMPANION_RELATIONS.iter().zip(&p.companions) {
        if group.examples.is_empty() {
            if group.rows > 0 {
                emit(FINDING_ORPHAN, None, format!("companion {relation}: {} rows lack their counterpart", group.rows));
            }
            continue;
        }
        if group.examples.len() as u64 > group.rows {
            emit(
                FINDING_ORPHAN,
                None,
                format!("companion {relation}: {} identity examples above {} affected rows", group.examples.len(), group.rows),
            );
        } else {
            for digest in &group.examples {
                emit(FINDING_ORPHAN, Some(digest.clone()), format!("companion {relation}: stored row {digest}"));
            }
        }
    }

    // 2. Duplicate key groups.
    if p.duplicates[0] > 0 {
        emit(FINDING_DUPLICATE, None, format!("duplicate bucket-key groups: {}", p.duplicates[0]));
    }
    if p.duplicates[1] > 0 {
        emit(FINDING_DUPLICATE, None, format!("duplicate item-key groups: {}", p.duplicates[1]));
    }

    // 3. Guard hashes: guard rows whose stored digest disagrees with their bucket.
    if p.guard_mismatch > 0 {
        emit(FINDING_GUARD_HASH, None, format!("guard rows whose stored hash disagrees with the bucket digest: {}", p.guard_mismatch));
    }

    // 4. Loader-written metadata columns and spellings records.read never surfaces.
    let metadata_findings = [
        ("object rows with unexpected loader-written columns", p.metadata[0]),
        ("item rows with unexpected loader-written columns", p.metadata[1]),
        ("items whose bucket key spelling disagrees with the item key", p.metadata[2]),
        ("edges whose endpoint type disagrees with the object row", p.metadata[3]),
    ];
    for (detail, count) in metadata_findings {
        if count > 0 {
            emit(FINDING_METADATA, None, format!("{detail}: {count}"));
        }
    }

    // 5. Bounds: every counter stays within the host relation it counts against.
    let bounds: [(&str, u64, u64); 18] = [
        (COMPANION_RELATIONS[0], p.companions[0].rows, c.items),
        (COMPANION_RELATIONS[1], p.companions[1].rows, c.objects),
        (COMPANION_RELATIONS[2], p.companions[2].rows, c.objects),
        (COMPANION_RELATIONS[3], p.companions[3].rows, c.buckets),
        (COMPANION_RELATIONS[4], p.companions[4].rows, c.buckets),
        (COMPANION_RELATIONS[5], p.companions[5].rows, c.guards),
        (COMPANION_RELATIONS[6], p.companions[6].rows, c.edges),
        (COMPANION_RELATIONS[7], p.companions[7].rows, c.edges),
        (COMPANION_RELATIONS[8], p.companions[8].rows, c.links),
        (COMPANION_RELATIONS[9], p.companions[9].rows, c.edges),
        ("bucketKeys", p.duplicates[0], c.buckets),
        ("itemKeys", p.duplicates[1], c.items),
        ("hashMismatched", p.guard_mismatch, c.guards),
        ("hashMismatched", p.guard_mismatch, c.buckets),
        ("objectColumns", p.metadata[0], c.objects),
        ("itemColumns", p.metadata[1], c.items),
        ("keySpellings", p.metadata[2], c.items),
        ("edgeEndTypes", p.metadata[3], c.edges),
    ];
    for (name, value, limit) in bounds {
        if value > limit {
            emit(FINDING_COUNT_MISMATCH, None, format!("{name} counts {value} rows above its bound {limit}"));
        }
    }

    // 6. Closure identities under the copy-store bijection contract: the matched
    // sides of each pairing must agree, and items split exactly into nodes and
    // links. An underflow means the facts contradict themselves, reported the same
    // way as a mismatch rather than papered over.
    let pair = |name: &str, left: Option<u64>, right: Option<u64>| match (left, right) {
        (Some(l), Some(r)) if l != r => Some(format!("{name}: {} matched rows vs {} matched counterparts", l, r)),
        (Some(_), None) | (None, Some(_)) | (None, None) => Some(format!("{name}: pairing counts underflow")),
        _ => None,
    };
    match c.nodes.checked_add(c.links) {
        Some(sum) if sum != c.items => emit(
            FINDING_COUNT_MISMATCH,
            None,
            format!("partition: nodes + links ({} + {}) must equal items ({})", c.nodes, c.links, c.items),
        ),
        None => emit(FINDING_COUNT_MISMATCH, None, "partition: nodes + links overflows the u64 bound".to_string()),
        _ => {}
    }
    if let Some(detail) = pair("object/item", c.objects.checked_sub(p.companions[1].rows), c.items.checked_sub(p.companions[0].rows)) {
        emit(FINDING_COUNT_MISMATCH, None, detail);
    }
    if let Some(detail) = pair("object/bucket", c.objects.checked_sub(p.companions[2].rows), c.buckets.checked_sub(p.companions[3].rows)) {
        emit(FINDING_COUNT_MISMATCH, None, detail);
    }
    if let Some(detail) = pair("bucket/guard", c.buckets.checked_sub(p.companions[4].rows), c.guards.checked_sub(p.companions[5].rows)) {
        emit(FINDING_COUNT_MISMATCH, None, detail);
    }
    if let Some(detail) = pair("edge/link-item", c.links.checked_sub(p.companions[8].rows), c.edges.checked_sub(p.companions[9].rows)) {
        emit(FINDING_COUNT_MISMATCH, None, detail);
    }

    // 7. The whole-load cross-check: a present receipt must agree with the stored
    // item count. An absent receipt is a coverage statement, not a failure.
    if let Some((count, text)) = &p.receipt {
        if *count != c.items {
            emit(FINDING_RECEIPT_MISMATCH, None, format!("load receipt records {text} items but the store holds {} items", c.items));
        }
    }

    // Coverage is complete only when a present receipt proved the whole-load count:
    // a receipt whose count disagrees proves nothing and reads as absent, matching
    // the contract's closed vocabulary.
    let receipt_proved = matches!(&p.receipt, Some((count, _)) if *count == c.items);

    json!({
        "audit": STORAGE_FACTS_SPEC,
        // Full verification claims both halves: no finding anywhere and a receipt
        // that proved the whole-load count. Without a proving receipt the coverage
        // is explicitly absent and verified stays false.
        "verified": total == 0 && receipt_proved,
        "receiptCoverage": if receipt_proved { "complete" } else { "absent" },
        "findingsTotal": total,
        "findingsOmitted": total.saturating_sub(kept.len()),
        "findings": kept.iter().map(AuditFinding::to_json).collect::<Vec<_>>(),
    })
}

/// Pure structural check of one normalized storage-facts document (CONTRACT-020
/// section 14.9). The backend adapter owns the physical projection; this function
/// owns only the closed fact schema and the invariants above it, so it runs on any
/// conforming backend. No I/O, no SQL and no sampling: structural checks always run
/// in full, independently of any item sample, and never quote stored payloads.
/// Malformed input refuses as `STORAGE_FACT_INPUT_INVALID`; otherwise the bounded
/// report renders as JSON text.
pub fn check_storage_facts_text(facts: &str) -> Result<String, RecordAuditError> {
    const CODE: &str = CODE_STORAGE_FACT_INVALID;
    if facts.len() > PAGE_TEXT_BUDGET {
        return Err(refuse(CODE, "storage facts text is above the 8 MiB budget"));
    }
    let root: J = serde_json::from_str(facts)
        .map_err(|e| refuse(CODE, format!("storage facts are not valid JSON: {e}")))?;
    let parsed = parse_storage_facts(&root)?;
    let report = evaluate_storage_facts(&parsed);
    serde_json::to_string(&report)
        .map_err(|e| refuse(CODE, format!("the report does not render: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// Invented source document: one audit module with a note record (string key plus
    /// absent-allowed body, blob, flag, count and ratio fields), a tag record, a mark
    /// record (required key plus required non-key field) and a relationship whose
    /// association record is `Relates` and which declares two endpoint pairs.
    const SOURCE_TEXT: &str = r#"{"umf":"0.10.0","id":"audit-fixtures","vocabularies":{},"extensions":{},
"modules":[{"id":"audit","namespace":"audit","extensions":{},"elements":[
{"id":"Note","name":"Note","kind":"record","members":[{"module":"audit","element":"Note-title"},{"module":"audit","element":"Note-body"},{"module":"audit","element":"Note-blob"},{"module":"audit","element":"Note-flag"},{"module":"audit","element":"Note-count"},{"module":"audit","element":"Note-ratio"}],"keys":[{"id":"note-key","name":"key","primary":true,"fields":[{"module":"audit","element":"Note-title"}]}],"extensions":{}},
{"id":"Note-title","name":"title","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},
{"id":"Note-body","name":"body","kind":"field","scalarType":"string","nullability":"absent-allowed","cardinality":"one","extensions":{}},
{"id":"Note-blob","name":"blob","kind":"field","scalarType":"binary","nullability":"absent-allowed","cardinality":"one","extensions":{}},
{"id":"Note-flag","name":"flag","kind":"field","scalarType":"boolean","nullability":"absent-allowed","cardinality":"one","extensions":{}},
{"id":"Note-count","name":"count","kind":"field","scalarType":"integer","nullability":"absent-allowed","cardinality":"one","extensions":{}},
{"id":"Note-ratio","name":"ratio","kind":"field","scalarType":"decimal","nullability":"absent-allowed","cardinality":"one","facets":{"precision":12,"scale":2},"extensions":{}},
{"id":"Tag","name":"Tag","kind":"record","members":[{"module":"audit","element":"Tag-label"}],"keys":[{"id":"tag-key","name":"key","primary":true,"fields":[{"module":"audit","element":"Tag-label"}]}],"extensions":{}},
{"id":"Tag-label","name":"label","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},
{"id":"Relates","name":"Relates","kind":"record","members":[{"module":"audit","element":"Relates-id"}],"keys":[{"id":"relates-key","name":"key","primary":true,"fields":[{"module":"audit","element":"Relates-id"}]}],"extensions":{}},
{"id":"Relates-id","name":"id","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},
{"id":"Mark","name":"Mark","kind":"record","members":[{"module":"audit","element":"Mark-id"},{"module":"audit","element":"Mark-note"}],"keys":[{"id":"mark-key","name":"key","primary":true,"fields":[{"module":"audit","element":"Mark-id"}]}],"extensions":{}},
{"id":"Mark-id","name":"id","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},
{"id":"Mark-note","name":"note","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}}
],
"relationships":[{"id":"note-tags","name":"note-tags","source":[{"module":"audit","element":"Note"}],"target":[{"module":"audit","element":"Tag","key":"tag-key"}],"sourceMultiplicity":{"min":0,"max":"*"},"targetMultiplicity":{"min":0,"max":"*"},"targetLifecycle":"independent","directed":true,"associationRecord":{"module":"audit","element":"Relates"}}]}]}"#;

    fn catalog_context() -> J {
        json!({
            "types": [
                {"type_id": 1, "document_id": "docs", "module": "audit", "element": "Note",
                 "key": {"key_id": "note-key", "key_num": 1, "prop_ids": [11]},
                 "props": [
                     {"prop_id": 11, "element": "Note-title", "name": "title"},
                     {"prop_id": 12, "element": "Note-body", "name": "body"},
                     {"prop_id": 13, "element": "Note-blob", "name": "blob"},
                     {"prop_id": 14, "element": "Note-flag", "name": "flag"},
                     {"prop_id": 15, "element": "Note-count", "name": "count"},
                     {"prop_id": 16, "element": "Note-ratio", "name": "ratio"}
                 ]},
                {"type_id": 2, "document_id": "docs", "module": "audit", "element": "Tag",
                 "key": {"key_id": "tag-key", "key_num": 1, "prop_ids": [21]},
                 "props": [{"prop_id": 21, "element": "Tag-label", "name": "label"}]},
                {"type_id": 3, "document_id": "docs", "module": "audit", "element": "Relates",
                 "key": {"key_id": "relates-key", "key_num": 1, "prop_ids": [31]},
                 "props": [{"prop_id": 31, "element": "Relates-id", "name": "id"}]},
                {"type_id": 4, "document_id": "docs", "module": "audit", "element": "Mark",
                 "key": {"key_id": "mark-key", "key_num": 1, "prop_ids": [41]},
                 "props": [
                     {"prop_id": 41, "element": "Mark-id", "name": "id"},
                     {"prop_id": 42, "element": "Mark-note", "name": "note"}
                 ]}
            ],
            "rels": [
                {"rel_type_id": 3, "document_id": "docs", "module": "audit", "element": "Relates",
                 "assoc": {"module": "audit", "element": "Relates"},
                 "endpoints": [{"source": {"module": "audit", "element": "Note"}, "target": {"module": "audit", "element": "Tag"}}, {"source": {"module": "audit", "element": "Mark"}, "target": {"module": "audit", "element": "Note"}}]}
            ],
            "sources": {"docs": SOURCE_TEXT}
        })
    }

    /// Cargo's own git checkout of [`PINNED_UMF_REV`], so tests qualify against exactly
    /// the dependency revision compiled into this crate rather than any sibling tree.
    fn cargo_umf_root() -> PathBuf {
        let cargo_home = std::env::var("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|_| {
            let home = std::env::var("HOME").expect("HOME must locate cargo's git checkouts when CARGO_HOME is unset");
            Path::new(&home).join(".cargo")
        });
        let base = cargo_home.join("git/checkouts");
        let mut hits: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.flatten() {
                let candidate = entry.path().join(&PINNED_UMF_REV[..7]);
                if candidate.is_dir() {
                    hits.push(candidate);
                }
            }
        }
        assert_eq!(hits.len(), 1, "expected exactly one cargo git checkout of umf rev {} under {}", &PINNED_UMF_REV[..7], base.display());
        let root = hits.remove(0);
        // A stale checkout sharing the directory name must not pass: the located tree
        // has to be exactly the pinned revision, not merely an old sibling of it.
        let head = std::process::Command::new("git")
            .args(["-C", root.to_str().expect("the checkout path must be utf8"), "rev-parse", "HEAD"])
            .output()
            .unwrap_or_else(|e| panic!("git rev-parse inside {}: {e}", root.display()));
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        assert_eq!(head, PINNED_UMF_REV, "the checkout under {} is not the pinned revision", base.display());
        root
    }

    fn engine_resources() -> Vec<String> {
        let root = cargo_umf_root();
        ENGINE_RESOURCES
            .iter()
            .map(|path| {
                let full = root.join(path);
                std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("read {}: {e}", full.display()))
            })
            .collect()
    }

    fn prepared(context: &J, resources: [&str; 5]) -> RecordAudit {
        match RecordAudit::prepare(context, resources) {
            Ok(audit) => audit,
            Err(e) => panic!("the context must prepare: {e}"),
        }
    }

    fn prepare_default() -> RecordAudit {
        let resources = engine_resources();
        prepared(&catalog_context(), [&resources[0], &resources[1], &resources[2], &resources[3], &resources[4]])
    }

    fn str_cell(text: &str) -> J {
        json!({"kind": "string", "text": text})
    }

    /// The bucket key the storage layer stores: the hex encoding of the transport
    /// spelling's UTF-8 bytes. Deliberately not a hash — the SHA-256 of those bytes
    /// belongs to the guard column, which must never be offered as `bucketKey`.
    fn bucket_hex(item_key_hex: &str) -> String {
        canonical_hex(transport_spelling(item_key_hex).as_bytes())
    }

    fn page_of(records: Vec<J>) -> J {
        json!({"records": records, "continuation": null})
    }

    /// One clean node record: derived item and bucket keys, exact-text carriers and
    /// props agreeing with the item's present cells. Named cells are `(name, cell)`
    /// pairs; a name left out stays absent from both the item and props.
    fn note_record(audit: &RecordAudit, title: &str, named: &[(&str, J)]) -> J {
        let ty = &audit.types_by_id[&1];
        let key_carrier = json!({"string": title});
        let item_key = audit.derive_key_hex(ty, &[key_carrier.clone()], CODE_KEY_DERIVED).expect("note key derives");
        let mut values = Map::new();
        let mut props = Map::new();
        props.insert("11".to_string(), str_cell(title));
        for (name, cell) in named {
            let pid = ty.by_name[*name].clone();
            values.insert((*name).to_string(), cell.clone());
            props.insert(pid.to_string(), cell.clone());
        }
        let item = json!({"node": {"type": ["docs", "audit", "Note"], "key": [str_cell(title)], "values": J::Object(values), "version": "1"}});
        let bucket_key = bucket_hex(&item_key);
        json!({"kind": "node", "typeId": "1", "itemKey": item_key, "item": jb(&item), "props": jb(&J::Object(props)), "bucketKey": bucket_key, "sourceKey": "", "targetKey": ""})
    }

    /// One clean link record: association body plus both endpoints proved through
    /// their own types' encoders.
    fn link_record(audit: &RecordAudit, rel_id: &str, src_title: &str, tgt_label: &str) -> J {
        let rel_ty = audit.types_by_id.get(&3).expect("relates mapped");
        let note_ty = audit.types_by_type.get(&("audit".to_string(), "Note".to_string())).expect("note mapped");
        let tag_ty = audit.types_by_type.get(&("audit".to_string(), "Tag".to_string())).expect("tag mapped");
        let rel_key = audit.derive_key_hex(rel_ty, &[json!({"string": rel_id})], CODE_KEY_DERIVED).expect("relates key derives");
        let src_key = audit.derive_key_hex(note_ty, &[json!({"string": src_title})], CODE_KEY_DERIVED).expect("note key derives");
        let tgt_key = audit.derive_key_hex(tag_ty, &[json!({"string": tgt_label})], CODE_KEY_DERIVED).expect("tag key derives");
        let item = json!({"link": {"type": ["docs", "audit", "Relates"], "key": [str_cell(rel_id)], "values": {},
            "source": {"type": ["docs", "audit", "Note"], "key": [str_cell(src_title)]},
            "target": {"type": ["docs", "audit", "Tag"], "key": [str_cell(tgt_label)]}, "version": "1"}});
        let props = json!({"31": str_cell(rel_id)});
        let bucket_key = bucket_hex(&rel_key);
        json!({"kind": "link", "typeId": "3", "itemKey": rel_key, "item": jb(&item), "props": jb(&props), "bucketKey": bucket_key, "sourceKey": src_key, "targetKey": tgt_key})
    }

    /// One link record whose endpoints are given as `(type id, key carrier, key cell)`
    /// triples, so a test can build any direction against the declared pairs.
    fn link_between(audit: &RecordAudit, rel_id: &str, src: (i64, J, J), tgt: (i64, J, J)) -> J {
        let rel_ty = audit.types_by_id.get(&3).expect("relates mapped");
        let src_ty = audit.types_by_id.get(&src.0).expect("source type mapped");
        let tgt_ty = audit.types_by_id.get(&tgt.0).expect("target type mapped");
        let rel_key = audit.derive_key_hex(rel_ty, &[json!({"string": rel_id})], CODE_KEY_DERIVED).expect("relates key derives");
        let src_key = audit.derive_key_hex(src_ty, &[src.1.clone()], CODE_KEY_DERIVED).expect("source key derives");
        let tgt_key = audit.derive_key_hex(tgt_ty, &[tgt.1.clone()], CODE_KEY_DERIVED).expect("target key derives");
        let item = json!({"link": {"type": ["docs", "audit", "Relates"], "key": [str_cell(rel_id)], "values": {},
            "source": {"type": ["docs", src_ty.module, src_ty.element], "key": [src.2]},
            "target": {"type": ["docs", tgt_ty.module, tgt_ty.element], "key": [tgt.2]}, "version": "1"}});
        let props = json!({"31": str_cell(rel_id)});
        let bucket_key = bucket_hex(&rel_key);
        json!({"kind": "link", "typeId": "3", "itemKey": rel_key, "item": jb(&item), "props": jb(&props), "bucketKey": bucket_key, "sourceKey": src_key, "targetKey": tgt_key})
    }

    /// One Mark node record: required key `id` plus a required non-key `note`. With
    /// `omit_note` the required field stays out of item and props; with `null_note` it
    /// carries an explicit null cell instead.
    fn mark_record(audit: &RecordAudit, id: &str, omit_note: bool, null_note: bool) -> J {
        let ty = &audit.types_by_id[&4];
        let key_carrier = json!({"string": id});
        let item_key = audit.derive_key_hex(ty, &[key_carrier.clone()], CODE_KEY_DERIVED).expect("mark key derives");
        let mut values = Map::new();
        let mut props = Map::new();
        props.insert("41".to_string(), str_cell(id));
        if !omit_note {
            let cell = if null_note { json!({"kind": "null"}) } else { str_cell("kept") };
            values.insert("note".to_string(), cell.clone());
            props.insert("42".to_string(), cell);
        }
        let item = json!({"node": {"type": ["docs", "audit", "Mark"], "key": [str_cell(id)], "values": J::Object(values), "version": "1"}});
        let bucket_key = bucket_hex(&item_key);
        json!({"kind": "node", "typeId": "4", "itemKey": item_key, "item": jb(&item), "props": jb(&J::Object(props)), "bucketKey": bucket_key, "sourceKey": "", "targetKey": ""})
    }

    fn code_of(result: Result<PageReport, RecordAuditError>) -> &'static str {
        result.expect_err("the checker must refuse").code
    }

    #[test]
    fn record_check_clean_node_link() {
        let audit = prepare_default();
        let page = page_of(vec![
            note_record(&audit, "n-1", &[("body", json!({"kind": "string", "text": "hello"}))]),
            note_record(&audit, "n-2", &[]),
            link_record(&audit, "r-1", "n-1", "t-1"),
        ]);
        let report = audit.check_page(&page).expect("a clean page proves");
        assert_eq!(report, PageReport { records: 3, nodes: 2, links: 1 });
        let text = serde_json::to_string(&page).unwrap();
        assert_eq!(audit.check_page_text(&text).expect("the text page proves"), report);
    }

    #[test]
    fn record_check_exact_carriers() {
        let audit = prepare_default();
        let blob = STANDARD.encode([0u8, 255u8, 165u8]);
        let clean = page_of(vec![note_record(&audit, "n-1", &[
            ("body", json!({"kind": "null"})),
            ("blob", json!({"kind": "binary", "text": blob.clone()})),
            ("flag", json!({"kind": "boolean", "value": true})),
            ("count", json!({"kind": "integer", "text": "7"})),
            ("ratio", json!({"kind": "decimal", "text": "1.5"})),
        ])]);
        assert_eq!(audit.check_page(&clean).expect("canonical carriers prove").nodes, 1);

        // A binary cell whose text is not base64 at all refuses at the carrier gate.
        let mutated = page_of(vec![note_record(&audit, "n-1", &[("blob", json!({"kind": "binary", "text": "not/base64!"}))])]);
        assert_eq!(code_of(audit.check_page(&mutated)), CODE_RECORD_INVALID);

        // Item text that is not its jsonb rendering refuses: the carrier is the text.
        let mut spaced = clean.clone();
        let item_text = spaced["records"][0]["item"].as_str().unwrap().to_string();
        spaced["records"][0]["item"] = json!(format!("{item_text} "));
        assert_eq!(code_of(audit.check_page(&spaced)), CODE_RECORD_INVALID);

        // Absence and explicit null are different claims: an absent-allowed field may
        // carry a null cell (the clean page above proves that), but a required key
        // property refused by its own nullability refuses at evaluation.
        let mut forced = page_of(vec![note_record(&audit, "n-1", &[])]);
        forced["records"][0]["item"] = json!(jb(&json!({"node": {"type": ["docs", "audit", "Note"], "key": [{"kind": "null"}], "values": {}, "version": "1"}})));
        forced["records"][0]["props"] = json!(jb(&json!({"11": {"kind": "null"}})));
        assert_eq!(code_of(audit.check_page(&forced)), CODE_EVALUATION_REFUSED);

        // Numeric spellings the evaluator does not admit refuse rather than pass as
        // silent rewrites: a leading-zero integer token is not an exact JSON numeric
        // token, while decimal tokens ride their exact text through evaluation.
        let padded = page_of(vec![note_record(&audit, "n-1", &[("count", json!({"kind": "integer", "text": "007"}))])]);
        assert_eq!(code_of(audit.check_page(&padded)), CODE_EVALUATION_REFUSED);
        let trailing = page_of(vec![note_record(&audit, "n-1", &[("ratio", json!({"kind": "decimal", "text": "1.50"}))])]);
        assert_eq!(audit.check_page(&trailing).expect("a trailing-zero decimal preserves its exact text").nodes, 1);
        assert!(trailing["records"][0]["props"].as_str().unwrap().contains("\"1.50\""));
        let exponent = page_of(vec![note_record(&audit, "n-1", &[("ratio", json!({"kind": "decimal", "text": "1.5e0"}))])]);
        assert_eq!(audit.check_page(&exponent).expect("an exponent decimal preserves its exact text").nodes, 1);
        assert!(exponent["records"][0]["props"].as_str().unwrap().contains("\"1.5e0\""));
    }

    #[test]
    fn record_check_absent_vs_null() {
        let audit = prepare_default();
        // A required non-key field left absent refuses at evaluation, and the refusal
        // names it as such through the evaluator's own error diagnostic.
        let missing_required = page_of(vec![mark_record(&audit, "m-1", true, false)]);
        let e1 = audit.check_page(&missing_required).expect_err("a required field left absent refuses");
        assert_eq!(e1.code, CODE_EVALUATION_REFUSED);
        assert!(e1.detail.contains("REQUIRED_RECORD_VALUE"), "absent refusal should name the missing-value diagnostic: {}", e1.detail);
        // A required non-key field carrying an explicit null also refuses, with a
        // different diagnostic: the checker distinguishes absent from explicit null
        // rather than collapsing one into the other.
        let null_required = page_of(vec![mark_record(&audit, "m-1", false, true)]);
        let e2 = audit.check_page(&null_required).expect_err("a required field carrying null refuses");
        assert_eq!(e2.code, CODE_EVALUATION_REFUSED);
        assert!(e2.detail.contains("CORE_SCHEMA_PROPERTIES"), "null refusal should name the schema diagnostic: {}", e2.detail);
        assert_ne!(e1.detail, e2.detail, "absent and explicit null must refuse with distinct details");
        // An absent-allowed field proves clean both absent and explicitly null.
        let absent = page_of(vec![note_record(&audit, "n-1", &[])]);
        assert_eq!(audit.check_page(&absent).expect("an absent-allowed field may stay absent").nodes, 1);
        let null = page_of(vec![note_record(&audit, "n-1", &[("body", json!({"kind": "null"}))])]);
        assert_eq!(audit.check_page(&null).expect("an absent-allowed field may carry null").nodes, 1);
    }

    #[test]
    fn record_check_known_answer_key() {
        let audit = prepare_default();
        // Invented known answer: Note keyed by the string "hello". Key tuple UMFK1
        // 0x01 0x04 0x05 'hello'; these literals were cross-checked with a one-off
        // snippet outside the checker — nothing here re-derives them first.
        const KNOWN_KEY_HEX: &str = "554d464b3101040568656c6c6f";
        const KNOWN_BUCKET_HEX: &str = "756d662d6b65792d7475706c652d76313a6865783a3535346434363462333130313034303536383635366336633666";
        // The SHA-256 of the transport spelling belongs to the guard column only;
        // offering it as bucketKey must refuse even though it hashes the right bytes.
        const GUARD_SHA256_HEX: &str = "01e1dcefcf9dfb1e7320406573e46ae0a0b77b9717003b55aaf5b44a109fef50";
        let item = json!({"node": {"type": ["docs", "audit", "Note"], "key": [str_cell("hello")], "values": {}, "version": "1"}});
        let props = json!({"11": str_cell("hello")});
        let record = json!({"kind": "node", "typeId": "1", "itemKey": KNOWN_KEY_HEX, "item": jb(&item), "props": jb(&props), "bucketKey": KNOWN_BUCKET_HEX, "sourceKey": "", "targetKey": ""});
        assert_eq!(audit.check_page(&page_of(vec![record.clone()])).expect("the known answer proves").nodes, 1);
        // One flipped character of the known key must refuse.
        let flipped = format!("{}{}", &KNOWN_KEY_HEX[..KNOWN_KEY_HEX.len() - 1], if KNOWN_KEY_HEX.ends_with('0') { '1' } else { '0' });
        let mut bad = record.clone();
        bad["itemKey"] = json!(flipped);
        assert_eq!(code_of(audit.check_page(&page_of(vec![bad]))), CODE_KEY_DERIVED);
        // The guard's sha256 is not the bucket key: offering it refuses too.
        let mut guarded = record;
        guarded["bucketKey"] = json!(GUARD_SHA256_HEX);
        assert_eq!(code_of(audit.check_page(&page_of(vec![guarded]))), CODE_KEY_DERIVED);
    }

    #[test]
    fn record_check_endpoint_pair_direction() {
        let audit = prepare_default();
        let note = |t: &str| (1i64, json!({"string": t}), str_cell(t));
        let tag = |l: &str| (2i64, json!({"string": l}), str_cell(l));
        let mark = |m: &str| (4i64, json!({"string": m}), str_cell(m));
        // The declared second pair (Mark -> Note) proves clean.
        let second_pair = link_between(&audit, "r-2", mark("m-1"), note("n-1"));
        assert_eq!(audit.check_page(&page_of(vec![second_pair])).expect("the second declared pair proves").links, 1);
        // Reversing a declared pair refuses even though both sides are admitted types.
        let reversed = link_between(&audit, "r-1", tag("t-1"), note("n-1"));
        assert_eq!(code_of(audit.check_page(&page_of(vec![reversed]))), CODE_LINK_END_INVALID);
        // Crossing pairs: the target side of one pair paired with the source side of
        // another refuses although every single endpoint name is admitted somewhere.
        let crossed = link_between(&audit, "r-1", mark("m-1"), tag("t-1"));
        assert_eq!(code_of(audit.check_page(&page_of(vec![crossed]))), CODE_LINK_END_INVALID);
    }

    #[test]
    fn record_check_pin_matches_manifest_and_lockfile() {
        let tag = "umf-v0.10.22";
        let manifest = include_str!("../../Cargo.toml");
        let dependency = manifest.lines().find(|line| line.starts_with("umf-core="))
            .expect("the umf-core dependency is declared");
        assert!(dependency.contains(&format!("tag=\"{tag}\"")), "the manifest must select {tag}");

        let lockfile = include_str!("../../../../Cargo.lock");
        let expected_source = format!(
            "source = \"git+https://github.com/DocumentDrivenDX/umf.git?tag={tag}#{PINNED_UMF_REV}\""
        );
        let mut locked_core = lockfile.split("[[package]]")
            .filter(|package| package.lines().any(|line| line == "name = \"umf-core\""));
        let package = locked_core.next().expect("umf-core is in the lockfile");
        assert!(locked_core.next().is_none(), "only one umf-core may be locked");
        assert!(package.lines().any(|line| line == expected_source), "umf-core must lock {tag} to {PINNED_UMF_REV}");
    }

    #[test]
    fn record_check_key_and_props() {
        let audit = prepare_default();
        let clean = page_of(vec![note_record(&audit, "n-1", &[("body", str_cell("kept"))])]);
        assert!(audit.check_page(&clean).is_ok());

        let mut flipped_key = clean.clone();
        let last = flipped_key["records"][0]["itemKey"].as_str().unwrap().chars().last().unwrap();
        let replacement = if last == '0' { '1' } else { '0' };
        let tampered: String = flipped_key["records"][0]["itemKey"].as_str().unwrap()[..flipped_key["records"][0]["itemKey"].as_str().unwrap().len() - 1].to_owned() + &replacement.to_string();
        flipped_key["records"][0]["itemKey"] = json!(tampered);
        assert_eq!(code_of(audit.check_page(&flipped_key)), CODE_KEY_DERIVED);

        let mut flipped_bucket = clean.clone();
        flipped_bucket["records"][0]["bucketKey"] = json!("00");
        assert_eq!(code_of(audit.check_page(&flipped_bucket)), CODE_KEY_DERIVED);

        let mut dropped = clean.clone();
        dropped["records"][0]["props"] = json!(jb(&json!({"11": str_cell("n-1")})));
        assert_eq!(code_of(audit.check_page(&dropped)), CODE_RECORD_INVALID);

        let mut extra = clean.clone();
        let mut props_map = serde_json::from_str::<Map<String, J>>(extra["records"][0]["props"].as_str().unwrap()).unwrap();
        props_map.insert("99".to_string(), str_cell("unknown"));
        extra["records"][0]["props"] = json!(jb(&J::Object(props_map)));
        assert_eq!(code_of(audit.check_page(&extra)), CODE_RECORD_INVALID);

        let mut disagreed = clean.clone();
        disagreed["records"][0]["props"] = json!(jb(&json!({"11": str_cell("other"), "12": str_cell("kept")})));
        assert_eq!(code_of(audit.check_page(&disagreed)), CODE_RECORD_INVALID);

        let mut unmapped = clean.clone();
        unmapped["records"][0]["typeId"] = json!("9");
        assert_eq!(code_of(audit.check_page(&unmapped)), CODE_UNKNOWN_TYPE);

        let rel_as_node = page_of(vec![link_record(&audit, "r-1", "n-1", "t-1")]);
        let mut node_typed = rel_as_node.clone();
        node_typed["records"][0]["kind"] = json!("node");
        node_typed["records"][0]["sourceKey"] = json!("");
        node_typed["records"][0]["targetKey"] = json!("");
        assert_eq!(code_of(audit.check_page(&node_typed)), CODE_RECORD_INVALID);
    }

    #[test]
    fn record_check_wrong_typed_endpoint() {
        let audit = prepare_default();
        let clean = page_of(vec![link_record(&audit, "r-1", "n-1", "t-1")]);
        assert_eq!(audit.check_page(&clean).expect("clean link proves").links, 1);

        // The target endpoint carrying the source's key hex: right bytes, wrong type.
        let mut swapped = clean.clone();
        swapped["records"][0]["targetKey"] = swapped["records"][0]["sourceKey"].clone();
        assert_eq!(code_of(audit.check_page(&swapped)), CODE_LINK_END_INVALID);

        // An endpoint naming a mapped type the relationship does not admit refuses.
        let mut ghost = clean.clone();
        let ghost_item: String = ghost["records"][0]["item"].as_str().unwrap().replace("\"Tag\"", "\"Relates\"");
        ghost["records"][0]["item"] = json!(ghost_item);
        assert_eq!(code_of(audit.check_page(&ghost)), CODE_LINK_END_INVALID);

        // An endpoint whose key cells do not re-derive to the stored hex refuses.
        let mut bad_cells = clean.clone();
        let bad_item: String = bad_cells["records"][0]["item"].as_str().unwrap().replace("\"t-1\"", "\"t-2\"");
        bad_cells["records"][0]["item"] = json!(bad_item);
        assert_eq!(code_of(audit.check_page(&bad_cells)), CODE_LINK_END_INVALID);
    }

    #[test]
    fn record_check_unsupported_context() {
        let resources = engine_resources();
        let refs: [&str; 5] = [&resources[0], &resources[1], &resources[2], &resources[3], &resources[4]];

        let mut extra_member = catalog_context();
        extra_member.as_object_mut().unwrap().insert("profile".to_string(), json!("truss-graph-copy-key/0.1"));
        assert_eq!(code_of_context(extra_member, refs), CODE_CONTEXT_INVALID);

        let mut missing_source = catalog_context();
        missing_source.as_object_mut().unwrap()["sources"] = json!({});
        assert_eq!(code_of_context(missing_source, refs), CODE_CONTEXT_INVALID);

        let mut unknown_endpoint = catalog_context();
        unknown_endpoint["rels"][0]["endpoints"][0]["target"] = json!({"module": "audit", "element": "Ghost"});
        assert_eq!(code_of_context(unknown_endpoint, refs), CODE_CONTEXT_INVALID);

        let mut refused_source = catalog_context();
        refused_source["sources"]["docs"] = json!("{}");
        assert_eq!(code_of_context(refused_source, refs), CODE_SOURCE_REFUSED);

        let mut drifted = resources.clone();
        drifted[0].push('\n');
        let err = RecordAudit::prepare(&catalog_context(), [&drifted[0], &drifted[1], &drifted[2], &drifted[3], &drifted[4]]).err().expect("a drifted resource refuses");
        assert_eq!(err.code, CODE_RESOURCE_MISMATCH);
        assert!(err.detail.len() <= DIAGNOSTIC_LIMIT);
    }

    fn code_of_context(context: J, resources: [&str; 5]) -> &'static str {
        RecordAudit::prepare(&context, resources).err().expect("the context must refuse").code
    }

    fn scan_options(mode: &str) -> J {
        match mode {
            "full" => json!({"mode": "full"}),
            _ => json!({"mode": "sample", "every": 7}),
        }
    }

    fn sorted_findings(report: &J) -> Vec<(String, String, String)> {
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (
                f["code"].as_str().unwrap().to_string(),
                f["identity"].as_str().unwrap_or("null").to_string(),
                f["detail"].as_str().unwrap().to_string(),
            ))
            .collect()
    }

    #[test]
    fn audit_sampling_page_invariant() {
        let audit = prepare_default();
        // One sampled row carries a props cell that disagrees with the item's own
        // cell, so exactly one data finding exists whenever its identity falls inside
        // the sample. The qualified identity (kind, typeId, itemKey) is untouched, so
        // selection never depends on what the tampering did.
        let titles: Vec<String> = (0..40).map(|i| format!("n-{i:02}")).collect();
        let mut records: Vec<J> = titles.iter().map(|t| note_record(&audit, t, &[])).collect();
        // Pick a row whose identity the 1-in-7 sample selects.
        let selected_of = |title: &str| {
            let carrier = json!({"string": title});
            let ty = &audit.types_by_id[&1];
            let key = audit.derive_key_hex(ty, &[carrier], CODE_KEY_DERIVED).expect("key derives");
            identity_digest("node", "1", &key)
        };
        let bad_index = titles
            .iter()
            .position(|t| sample_selected(&selected_of(t), SamplePolicy::Every(7)))
            .expect("some row falls inside a 1-in-7 sample");
        let bad_identity = selected_of(&titles[bad_index]);
        // Rewrite the title cell inside props only: the item still presents one
        // value, props presents another, and the row refuses as a data disagreement.
        let mut bad_props: Map<String, J> = serde_json::from_str(records[bad_index]["props"].as_str().unwrap()).unwrap();
        bad_props.insert("11".to_string(), str_cell("tampered"));
        records[bad_index]["props"] = json!(jb(&J::Object(bad_props)));

        // One scan over every grouping and byte rendering of the same identities.
        let mut groupings: Vec<Vec<Vec<J>>> = vec![
            vec![records.clone()],                                // one page
            vec![records[..20].to_vec(), records[20..].to_vec()], // two pages
        ];
        let mut per_row = Vec::new();
        for record in &records {
            per_row.push(vec![record.clone()]);
        }
        groupings.push(per_row);
        // Reversed encounter order: selection rides identity, never position.
        let mut reversed = records.clone();
        reversed.reverse();
        groupings.push(vec![reversed.clone()]);

        let expected_selected = titles
            .iter()
            .filter(|t| {
                let carrier = json!({"string": *t});
                let ty = &audit.types_by_id[&1];
                let key = audit.derive_key_hex(ty, &[carrier], CODE_KEY_DERIVED).expect("key derives");
                sample_selected(&identity_digest("node", "1", &key), SamplePolicy::Every(7))
            })
            .count();
        let shared = audit.into_shared();
        let mut baseline: Option<(J, Vec<(String, String, String)>)> = None;
        for (g, grouping) in groupings.iter().enumerate() {
            let mut scan = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
            for (p, page_records) in grouping.iter().enumerate() {
                let page = page_of(page_records.clone());
                // Alternate value and text feeds across byte boundaries.
                let result = if (g + p) % 2 == 0 {
                    scan.feed_page(&page)
                } else {
                    scan.feed_page_text(&serde_json::to_string(&page).unwrap())
                };
                if result.is_err() {
                    panic!("a clean-text page must feed");
                }
            }
            let report = scan.finish().expect("an unpoisoned scan reports");
            assert_eq!(report["scanned"], 40, "every row counts under any grouping");
            assert_eq!(report["checked"], expected_selected, "only sampled identities are checked");
            assert_eq!(report["skipped"], 40 - expected_selected);
            assert_eq!(report["findingsTotal"], 1, "the tampered row refuses exactly when sampled");
            assert_eq!(report["findingsOmitted"], 0);
            let findings = sorted_findings(&report);
            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0].1, bad_identity, "the finding names the stable identity digest, not a position");
            assert_eq!(findings[0].0, CODE_RECORD_INVALID);
            match &baseline {
                None => baseline = Some((report.clone(), findings)),
                Some((base_report, base_findings)) => {
                    assert_eq!(&report, base_report, "the same input yields the same report across groupings and bytes");
                    assert_eq!(&findings, base_findings);
                }
            }
        }
        // A full-policy scan proves all forty rows and skips none.
        let mut full = RecordAudit::scan(Arc::clone(&shared), None).expect("default options parse");
        full.feed_page(&page_of(records.clone())).expect("the page feeds");
        let report = full.finish().expect("the scan reports");
        assert_eq!(report["policy"], json!({"mode": "full"}));
        // Full policy, but one finding remains: verifiedFully stays false.
        assert_eq!(report["verifiedFully"], false, "a dirty full scan does not claim full verification");
        assert_eq!(report["scanned"], 40);
        assert_eq!(report["checked"], 40);
        assert_eq!(report["skipped"], 0);
        assert_eq!(report["findingsTotal"], 1);
    }

    #[test]
    fn audit_sampling_known_answers() {
        // Literals computed outside the checker (printf | sha256sum) and copied in:
        // SHA-256 of the ASCII preimage node|1|554d464b3101040568656c6c6f is
        // 1c2234fbae967cf3fe67ef919e9ac7f96f270956e6f341efc05d559d9871b714. Its
        // first eight bytes as a big-endian integer are 2027241037840678131,
        // which modulo 7 is 3, so this identity is skipped at every=7.
        const KNOWN_KEY_HEX: &str = "554d464b3101040568656c6c6f";
        const KNOWN_BUCKET_HEX: &str = "756d662d6b65792d7475706c652d76313a6865783a3535346434363462333130313034303536383635366336633666";
        const KNOWN_DIGEST: &str = "1c2234fbae967cf3fe67ef919e9ac7f96f270956e6f341efc05d559d9871b714";
        assert_eq!(identity_digest("node", "1", KNOWN_KEY_HEX), KNOWN_DIGEST, "the digest pins its preimage kind|typeId|itemKey");
        assert!(!sample_selected(KNOWN_DIGEST, SamplePolicy::Every(7)), "2027241037840678131 % 7 = 3 skips this identity at every=7");

        // End to end: a 1-in-7 scan skips the known row, a full scan of the same
        // page checks it, so the sample provably checks fewer rows than full.
        let audit = prepare_default();
        let item = json!({"node": {"type": ["docs", "audit", "Note"], "key": [str_cell("hello")], "values": {}, "version": "1"}});
        let props = json!({"11": str_cell("hello")});
        let record = json!({"kind": "node", "typeId": "1", "itemKey": KNOWN_KEY_HEX, "item": jb(&item), "props": jb(&props), "bucketKey": KNOWN_BUCKET_HEX, "sourceKey": "", "targetKey": ""});
        let shared = audit.into_shared();
        let mut sampled = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
        sampled.feed_page(&page_of(vec![record.clone()])).expect("the page feeds");
        let report = sampled.finish().expect("the scan reports");
        assert_eq!(report["skipped"], 1, "the known identity falls outside the 1-in-7 sample");
        assert_eq!(report["checked"], 0);
        let mut full = RecordAudit::scan(shared, None).expect("default options parse");
        full.feed_page(&page_of(vec![record])).expect("the page feeds");
        let report = full.finish().expect("the scan reports");
        assert_eq!(report["checked"], 1);
        assert_eq!(report["skipped"], 0);
    }

    #[test]
    fn audit_sampling_selects_expected_subset() {
        // Twelve synthetic identities whose digests were computed outside the
        // checker (python hashlib, first eight bytes big-endian mod 3) and copied
        // in as literals. At every=3 exactly the keys "10" and "11" fall inside
        // the sample. Each row tampers props against the item so every selected
        // row yields exactly one finding naming its externally known digest.
        let table: [(&str, &str); 12] = [
            ("10", "b29bb310af8684c9fa0483f4a3a275a9c5679f39f12ad5774d9d5e7d7b7668d9"),
            ("11", "f72e8487a2ac7fc884b67f1d66b95ab34ec9236e32b60fa8e667b3242b04ad0c"),
            ("12", "da33b2cd50d62cc10f185d435630d9427cd832b872b587343f17bf5e2c39efb3"),
            ("13", "0f70d27fa1094e696d97af1af2021978e03c7d96c7e1faafe81f2e99e23aab42"),
            ("14", "fcb95ece5c97aeb686b5fcdab9399d1dea5a94a5c909f8a8ad15cad1612dfc5b"),
            ("15", "128f90da9b6b4afdfd379549cc6f76f98f199f36c060722bb70d9b759451ea28"),
            ("16", "3837cefdcac0a548438fad7eb6b8052b696b743f3d08dfd3c3ef8e8c00a1b69f"),
            ("17", "dcec9a92e6f0d499e46ea556bc037ab1e7e24df99070b9fb85b351b030fd97ec"),
            ("18", "49268468326186c131b94e1db178105fc10bc58a8e93c1149fc04cb03351ff2c"),
            ("19", "96b90b9d284561b846b35fc758ba2c49d0805b97e0ae5bbf01f4dd221bfa72cc"),
            ("1a", "3f7927f66e673568e43c1740defeaefc2ab29efffabb9908112a06c4188ecf51"),
            ("1b", "92fdbe0f7f6307acbd0418217ef91fe5927216346d4c6fb572ad4558b4ff038b"),
        ];
        let selected_keys = ["10", "11"];
        let selected_digests: Vec<String> = selected_keys
            .iter()
            .map(|k| table.iter().find(|(key, _)| *key == *k).unwrap().1.to_string())
            .collect();
        let audit = prepare_default();
        let records: Vec<J> = table
            .iter()
            .map(|(key, _)| {
                let item = json!({"node": {"type": ["docs", "audit", "Note"], "key": [str_cell("hello")], "values": {}, "version": "1"}});
                let props = json!({"11": str_cell("tampered")});
                json!({"kind": "node", "typeId": "1", "itemKey": key, "item": jb(&item), "props": jb(&props), "bucketKey": key, "sourceKey": "", "targetKey": ""})
            })
            .collect();
        let shared = audit.into_shared();
        let mut scan = RecordAudit::scan(Arc::clone(&shared), Some(&json!({"mode": "sample", "every": 3}))).expect("options parse");
        scan.feed_page(&page_of(records)).expect("the page feeds");
        let report = scan.finish().expect("the scan reports");
        assert_eq!(report["scanned"], 12);
        assert_eq!(report["checked"], selected_keys.len(), "exactly the externally computed subset is checked");
        assert_eq!(report["skipped"], 12 - selected_keys.len());
        assert!(report["checked"].as_u64().unwrap() > 0 && report["checked"].as_u64().unwrap() < 12, "neither an always-select nor a never-select rule");
        assert_eq!(report["findingsTotal"], selected_keys.len() as u64, "each selected row disagrees exactly once");
        let identities: Vec<String> = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["identity"].as_str().unwrap().to_string())
            .collect();
        let mut sorted_ids = identities.clone();
        sorted_ids.sort();
        let mut want = selected_digests.clone();
        want.sort();
        assert_eq!(sorted_ids, want, "the findings name exactly the externally computed digests");
    }

    #[test]
    fn audit_gate_refuses_int32_overflow_type_id() {
        // One typeId rule across gate and checker: a canonical integer outside
        // int32 refuses everywhere, so sampling can never silently skip it.
        let audit = prepare_default();
        let mut record = note_record(&audit, "n-1", &[]);
        record["typeId"] = json!("2147483648");
        // The full checker refuses the same string before any proof.
        assert_eq!(code_of(audit.check_page(&page_of(vec![record.clone()]))), CODE_RECORD_INVALID);
        let shared = audit.into_shared();
        let mut scan = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
        scan.feed_page(&page_of(vec![record])).expect("the page feeds");
        let report = scan.finish().expect("the scan reports");
        assert_eq!(report["scanned"], 1);
        assert_eq!(report["checked"], 1, "an overflow id is a checked finding, never a silent skip");
        assert_eq!(report["skipped"], 0);
        assert_eq!(report["findingsTotal"], 1);
        let findings = sorted_findings(&report);
        assert_eq!(findings[0].0, CODE_RECORD_INVALID);
        assert_eq!(findings[0].1, "null", "the gate refused before proving an identity");
    }

    #[test]
    fn audit_findings_limit() {
        let audit = prepare_default();
        // Forty-one invented bad rows: each note key's last hex digit flipped, so
        // every row produces one KEY_DERIVED data finding under the full policy.
        let count = MAX_REPORTED_FINDINGS + 9;
        let records: Vec<J> = (0..count)
            .map(|i| {
                let mut record = note_record(&audit, &format!("bad-{i:03}"), &[]);
                let key = record["itemKey"].as_str().unwrap().to_string();
                let last = key.chars().last().unwrap();
                let replacement = if last == '0' { '1' } else { '0' };
                record["itemKey"] = json!(format!("{}{}", &key[..key.len() - 1], replacement));
                record
            })
            .collect();
        let shared = audit.into_shared();
        let mut scan = RecordAudit::scan(Arc::clone(&shared), Some(&json!({"mode": "full"}))).expect("options parse");
        scan.feed_page(&page_of(records)).expect("the page feeds");
        let report = scan.finish().expect("the scan reports");
        assert_eq!(report["scanned"], count);
        assert_eq!(report["checked"], count);
        assert_eq!(report["skipped"], 0);
        assert_eq!(report["findingsTotal"], count);
        assert_eq!(report["findingsOmitted"], count - MAX_REPORTED_FINDINGS);
        assert_eq!(report["verifiedFully"], false, "omitted findings are still findings");
        let findings = report["findings"].as_array().unwrap();
        assert_eq!(findings.len(), MAX_REPORTED_FINDINGS, "the report keeps a bounded prefix");
        for finding in findings {
            assert_eq!(finding["code"], CODE_KEY_DERIVED);
            assert!(finding["identity"].as_str().unwrap().len() == 64);
            assert!(finding["detail"].as_str().unwrap().chars().count() <= DIAGNOSTIC_LIMIT);
            // Diagnostics quote keys and property ids, never stored item or props text.
            assert!(!finding["detail"].as_str().unwrap().contains("bad-"), "the detail must not carry stored values");
        }
        // The rendered payload stays small: bounded findings, bounded details.
        let rendered = serde_json::to_string(&report).unwrap();
        assert!(rendered.len() < 32 * 1024, "the report payload must stay bounded, got {} bytes", rendered.len());
    }

    #[test]
    fn audit_bad_sample_refused() {
        let audit = prepare_default();
        let clean = note_record(&audit, "n-1", &[]);
        // Invalid option shapes refuse before any row is counted.
        let bad_options = [
            json!({"mode": "sample"}),                      // missing every
            json!({"mode": "sample", "every": 0}),           // below the bound
            json!({"mode": "sample", "every": 1}),           // one-in-one passes for full
            json!({"mode": "sample", "every": SAMPLE_EVERY_MAX + 1}),
            json!({"mode": "sample", "every": "7"}),         // not an integer
            json!({"mode": "half"}),                         // unknown mode
            json!({"mode": "full", "every": 3}),             // full takes no every
            json!({"mode": "full", "extra": 1}),             // extra member on full
            json!({"mode": "sample", "every": 7, "extra": 1}),
            json!([]),                                       // not an object
            json!("sample"),
        ];
        let shared = audit.into_shared();
        for options in bad_options {
            let err = RecordAudit::scan(Arc::clone(&shared), Some(&options)).err().expect("invalid options refuse");
            assert_eq!(err.code, CODE_OPTION_INVALID, "{options} must refuse as option invalid");
        }
        // Null and absent options select the documented default: full.
        assert_eq!(RecordAudit::scan(Arc::clone(&shared), None).expect("absent options default").policy(), SamplePolicy::Full);
        assert_eq!(RecordAudit::scan(Arc::clone(&shared), Some(&J::Null)).expect("null options default").policy(), SamplePolicy::Full);

        // Malformed pages refuse operationally; each variant gets a fresh session
        // because one refusal poisons its own.
        let refuses_with = |text: &str| {
            let mut scan = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
            scan.feed_page_text(text).expect_err("the malformed page refuses").code
        };
        assert_eq!(refuses_with("not json"), CODE_PAGE_INVALID);
        assert_eq!(refuses_with("{}"), CODE_PAGE_INVALID);
        assert_eq!(refuses_with(r#"{"records": {}, "continuation": null}"#), CODE_PAGE_INVALID);
        assert_eq!(refuses_with(r#"{"records": [], "continuation": 5}"#), CODE_PAGE_INVALID);
        let oversized: Vec<J> = (0..MAX_PAGE_RECORDS + 1).map(|_| json!({})).collect();
        let mut big = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
        assert_eq!(big.feed_page(&page_of(oversized)).expect_err("over-bound page refuses").code, CODE_PAGE_INVALID);
        // A poisoned session neither feeds nor reports again.
        assert_eq!(big.feed_page_text("{}").expect_err("poisoned feed refuses").code, CODE_SCAN_POISONED);
        assert_eq!(big.finish().expect_err("poisoned finish refuses").code, CODE_SCAN_POISONED);

        // A fresh session is unaffected by the poisoned one.
        let mut fresh = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
        fresh.feed_page(&page_of(vec![clean])).expect("a clean page feeds");
        assert_eq!(fresh.finish().expect("the fresh scan reports")["scanned"], 1);
    }

    #[test]
    fn audit_full_checks_all() {
        let audit = prepare_default();
        // A mixed invented page: two clean rows, a required field left absent (data
        // finding) and an unmapped type id (data finding).
        let mark_missing = mark_record(&audit, "m-1", true, false);
        let mut unmapped = note_record(&audit, "n-9", &[]);
        unmapped["typeId"] = json!("9");
        let clean_note = note_record(&audit, "n-1", &[]);
        // Every finding names the stable digest of its qualified identity; derive the
        // digests before the records move into the page and the audit is shared.
        let mark_key = audit
            .derive_key_hex(&audit.types_by_id[&4], &[json!({"string": "m-1"})], CODE_KEY_DERIVED)
            .expect("mark key derives");
        let mark_digest = identity_digest("node", "4", &mark_key);
        let unknown_digest = identity_digest("node", "9", unmapped["itemKey"].as_str().unwrap());
        let note_digest = identity_digest("node", "1", clean_note["itemKey"].as_str().unwrap());
        let selected = sample_selected(&note_digest, SamplePolicy::Every(7));
        let page = page_of(vec![
            clean_note.clone(),
            link_record(&audit, "r-1", "n-1", "t-1"),
            mark_missing,
            unmapped,
        ]);
        let shared = audit.into_shared();
        let mut scan = RecordAudit::scan(Arc::clone(&shared), None).expect("default options parse");
        scan.feed_page(&page).expect("the page feeds");
        let report = scan.finish().expect("the scan reports");
        assert_eq!(report["audit"], AUDIT_RESULT_SPEC);
        assert_eq!(report["policy"], json!({"mode": "full"}));
        assert_eq!(report["verifiedFully"], false, "a full scan with findings remaining does not claim full verification");
        assert_eq!(report["scanned"], 4);
        assert_eq!(report["checked"], 4, "full checks every row");
        assert_eq!(report["skipped"], 0);
        assert_eq!(report["findingsTotal"], 2);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = sorted_findings(&report);
        assert_eq!(findings[0].0, CODE_EVALUATION_REFUSED);
        assert_eq!(findings[1].0, CODE_UNKNOWN_TYPE);
        // Every finding names the stable digest of its qualified identity.
        assert_eq!(findings[0].1, mark_digest);
        assert_eq!(findings[1].1, unknown_digest);

        // A clean sample is reported as a sample only: never as full verification.
        let mut sampled = RecordAudit::scan(Arc::clone(&shared), Some(&scan_options("sample"))).expect("options parse");
        sampled.feed_page(&page_of(vec![clean_note.clone()])).expect("the page feeds");
        let report = sampled.finish().expect("the scan reports");
        assert_eq!(report["policy"], json!({"mode": "sample", "every": 7}));
        assert_eq!(report["verifiedFully"], false, "a clean sample claims only the sample");
        assert_eq!(report["findingsTotal"], 0);
        // Whether that one row was proved depends on its identity alone.
        assert_eq!(report["checked"], if selected { 1 } else { 0 });
        assert_eq!(report["skipped"], if selected { 0 } else { 1 });

        // A clean full scan is the only case that claims full verification.
        let mut clean_full = RecordAudit::scan(Arc::clone(&shared), None).expect("default options parse");
        clean_full.feed_page(&page_of(vec![clean_note])).expect("the page feeds");
        let report = clean_full.finish().expect("the scan reports");
        assert_eq!(report["policy"], json!({"mode": "full"}));
        assert_eq!(report["verifiedFully"], true, "a clean full scan claims full verification");
        assert_eq!(report["findingsTotal"], 0);
    }

    #[test]
    fn audit_partial_scan_never_claims_full_verification() {
        let audit = prepare_default();
        let clean = note_record(&audit, "n-1", &[]);
        let shared = audit.into_shared();

        // A session that never took a page proves nothing.
        let untouched = RecordAudit::scan(Arc::clone(&shared), None).expect("default options parse");
        let report = untouched.finish().expect("the scan reports");
        assert_eq!(report["scanned"], 0);
        assert_eq!(report["verifiedFully"], false, "an empty scan cannot claim full verification");

        // A session that stopped on a continuation token saw only part of the read:
        // even a clean first page does not prove coverage.
        let mut partial = RecordAudit::scan(Arc::clone(&shared), None).expect("default options parse");
        partial.feed_page(&json!({"records": [clean.clone()], "continuation": "tok-1"})).expect("the page feeds");
        let report = partial.finish().expect("the scan reports");
        assert_eq!(report["scanned"], 1);
        assert_eq!(report["verifiedFully"], false, "a scan stopped mid-read cannot claim full verification");

        // The same records reached through a terminal page still claim full
        // verification once the last accepted page carried a null continuation.
        let mut complete = RecordAudit::scan(shared, None).expect("default options parse");
        complete.feed_page(&page_of(vec![clean])).expect("the page feeds");
        let report = complete.finish().expect("the scan reports");
        assert_eq!(report["verifiedFully"], true, "a clean terminal-page scan claims full verification");
    }

    // --- Normalized storage facts (W3s, CONTRACT-020 section 14.9) ---------------

    /// A clean invented document: four objects, four items (three nodes, one link),
    /// four buckets, four guards, one edge, no discrepancies, receipt proving four.
    fn facts_clean() -> J {
        json!({
            "facts": "weft-storage-facts/0.1",
            "receipt": {"state": "present", "recordCount": "4"},
            "counts": {
                "objects": "4", "items": "4", "nodes": "3", "links": "1",
                "buckets": "4", "guards": "4", "edges": "1"
            },
            "companions": [
                {"relation": "item_without_object", "rows": "0"},
                {"relation": "object_without_item", "rows": "0"},
                {"relation": "object_without_bucket", "rows": "0"},
                {"relation": "bucket_without_object", "rows": "0"},
                {"relation": "bucket_without_guard", "rows": "0"},
                {"relation": "guard_without_bucket", "rows": "0"},
                {"relation": "edge_source_missing", "rows": "0"},
                {"relation": "edge_target_missing", "rows": "0"},
                {"relation": "link_item_without_edge", "rows": "0"},
                {"relation": "edge_without_link_item", "rows": "0"}
            ],
            "duplicates": {"bucketKeys": "0", "itemKeys": "0"},
            "guards": {"hashMismatched": "0"},
            "metadata": {"objectColumns": "0", "itemColumns": "0", "keySpellings": "0", "edgeEndTypes": "0"},
        })
    }

    fn facts_report(facts: &J) -> J {
        let text = facts.to_string();
        let report_text = check_storage_facts_text(&text).expect("the facts document checks");
        serde_json::from_str(&report_text).expect("the report renders")
    }

    #[test]
    fn audit_structural_orphan_duplicate_hash() {
        // The clean invented document proves: verified, complete coverage, nothing reported.
        let clean = facts_report(&facts_clean());
        assert_eq!(clean["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(clean["verified"], true);
        assert_eq!(clean["receiptCoverage"], "complete");
        assert_eq!(clean["findingsTotal"], 0);
        assert_eq!(clean["findingsOmitted"], 0);
        assert_eq!(clean["findings"], json!([]));

        // Plant three structural defects records.read cannot surface: two orphaned
        // items carrying bounded identity examples, one duplicate bucket-key group
        // and one guard whose stored hash disagrees with its bucket digest. The
        // orphan also breaks the object/item closure, which reports alongside.
        let mut bad = facts_clean();
        bad["companions"][0] = json!({
            "relation": "item_without_object", "rows": "2",
            "examples": ["0102030405060708", "0a0b0c0d0e0f1011"]
        });
        bad["duplicates"]["bucketKeys"] = json!("1");
        bad["guards"]["hashMismatched"] = json!("1");
        let report = facts_report(&bad);
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 5);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = report["findings"].as_array().expect("findings ride as an array");
        assert_eq!(findings.len(), 5);
        // Canonical order: companion examples first, each naming its adapter digest;
        // then the duplicate group, the guard hash and the broken pairing closure.
        assert_eq!(findings[0]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[0]["identity"], "0102030405060708");
        assert_eq!(findings[0]["detail"], json!("companion item_without_object: stored row 0102030405060708"));
        assert_eq!(findings[1]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[1]["identity"], "0a0b0c0d0e0f1011");
        assert_eq!(findings[1]["detail"], json!("companion item_without_object: stored row 0a0b0c0d0e0f1011"));
        assert_eq!(findings[2]["code"], "STORAGE_FACT_DUPLICATE");
        assert_eq!(findings[2]["detail"], json!("duplicate bucket-key groups: 1"));
        assert_eq!(findings[3]["code"], "STORAGE_FACT_GUARD_HASH");
        assert_eq!(findings[3]["detail"], json!("guard rows whose stored hash disagrees with the bucket digest: 1"));
        assert_eq!(findings[4]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[4]["detail"], json!("object/item: 4 matched rows vs 2 matched counterparts"));
        for finding in findings {
            assert!(finding["detail"].as_str().unwrap().chars().count() <= DIAGNOSTIC_LIMIT);
        }

        // Malformed documents refuse instead of being partially checked. Each
        // variant is a clean document mutated in exactly one admitted-shape way.
        let mut wrong_token = facts_clean();
        wrong_token["facts"] = json!("weft-storage-facts/0.2");
        let mut extra_member = facts_clean();
        extra_member["extra"] = json!(1);
        let mut bad_receipt = facts_clean();
        bad_receipt["receipt"] = json!({"state": "maybe"});
        let mut leading_zero = facts_clean();
        leading_zero["counts"]["objects"] = json!("04");
        let mut numeric_count = facts_clean();
        numeric_count["counts"]["items"] = json!(4);
        let mut unknown_relation = facts_clean();
        unknown_relation["companions"][0]["relation"] = json!("item_without_ledger");
        let mut repeated_relation = facts_clean();
        repeated_relation["companions"][1] = repeated_relation["companions"][0].clone();
        let mut oversized_examples = facts_clean();
        oversized_examples["companions"][0]["examples"] = json!(vec!["00"; MAX_COMPANION_EXAMPLES + 1]);
        let mut bad_digest = facts_clean();
        bad_digest["companions"][0]["examples"] = json!(["ZZ"]);
        let mut missing_count = facts_clean();
        missing_count["counts"].as_object_mut().expect("counts is an object").remove("nodes");
        let mut missing_companion = facts_clean();
        missing_companion["companions"].as_array_mut().expect("companions is an array").remove(0);
        for facts in [
            wrong_token, extra_member, bad_receipt, leading_zero, numeric_count,
            unknown_relation, repeated_relation, oversized_examples, bad_digest,
            missing_count, missing_companion,
        ] {
            let error = check_storage_facts_text(&facts.to_string()).expect_err("malformed facts refuse");
            assert_eq!(error.code, CODE_STORAGE_FACT_INVALID, "{}", error.detail);
        }

        // Over-budget text refuses before parsing, however well formed underneath.
        let huge = format!("{}{}", facts_clean(), " ".repeat(PAGE_TEXT_BUDGET + 1));
        let error = check_storage_facts_text(&huge).expect_err("over-budget text refuses");
        assert_eq!(error.code, CODE_STORAGE_FACT_INVALID);
    }

    #[test]
    fn audit_structural_counts_and_receipt_absence() {
        // A present receipt proving the whole-load count verifies a clean store.
        let clean = facts_report(&facts_clean());
        assert_eq!(clean["verified"], true, "a clean store with a proving receipt verifies");

        // An absent receipt is a coverage statement, not a failure: the report says
        // so explicitly and never claims full verification without it.
        let mut no_receipt = facts_clean();
        no_receipt["receipt"] = json!({"state": "absent"});
        let report = facts_report(&no_receipt);
        assert_eq!(report["receiptCoverage"], "absent");
        assert_eq!(report["verified"], false);
        assert_eq!(report["findingsTotal"], 0, "an absent receipt reports no discrepancy finding");
        assert_eq!(report["findings"], json!([]));

        // A receipt that disagrees with the stored item count proves nothing: the
        // whole-load cross-check reports the mismatch and coverage reads absent,
        // because complete claims only what a receipt proved. Both exact decimal
        // carriers ride the bounded detail.
        let mut mismatched = facts_clean();
        mismatched["receipt"] = json!({"state": "present", "recordCount": "5"});
        let report = facts_report(&mismatched);
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "absent");
        assert_eq!(report["findingsTotal"], 1);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding["code"], "STORAGE_FACT_RECEIPT_MISMATCH");
        assert_eq!(finding["identity"], json!(null));
        assert_eq!(finding["detail"], json!("load receipt records 5 items but the store holds 4 items"));

        // The partition closure: items must split exactly into nodes and links.
        let mut torn = facts_clean();
        torn["counts"]["nodes"] = json!("2");
        let report = facts_report(&torn);
        assert_eq!(report["findingsTotal"], 1);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(finding["detail"], json!("partition: nodes + links (2 + 1) must equal items (4)"));

        // A bound violation: more orphaned objects than objects exist contradicts
        // itself, and the object/item pairing underflows with it — both report.
        let mut impossible = facts_clean();
        impossible["companions"][1] = json!({"relation": "object_without_item", "rows": "5"});
        let report = facts_report(&impossible);
        assert_eq!(report["findingsTotal"], 3);
        let findings = report["findings"].as_array().expect("findings ride as an array");
        assert_eq!(findings[0]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[0]["detail"], json!("companion object_without_item: 5 rows lack their counterpart"));
        assert_eq!(findings[1]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[1]["detail"], json!("object_without_item counts 5 rows above its bound 4"));
        assert_eq!(findings[2]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[2]["detail"], json!("object/item: pairing counts underflow"));
    }

    #[test]
    fn audit_structural_bounded_results() {
        // Six companion groups each name the full bounded example set: 48 findings
        // against a 32-report cap. The counts stay self-consistent so only the
        // companion findings ride — the omission accounting is what is under test.
        const DIGEST_BASE: u64 = 0xaa;
        let mut facts = facts_clean();
        facts["counts"] = json!({
            "objects": "100", "items": "100", "nodes": "60", "links": "40",
            "buckets": "100", "guards": "100", "edges": "40"
        });
        facts["receipt"] = json!({"state": "present", "recordCount": "100"});
        for (slot, relation) in COMPANION_RELATIONS.iter().enumerate() {
            if slot < 6 {
                let examples: Vec<String> = (0..MAX_COMPANION_EXAMPLES)
                    .map(|i| format!("{:016x}", DIGEST_BASE + slot as u64 * 16 + i as u64))
                    .collect();
                facts["companions"][slot] = json!({"relation": relation, "rows": "8", "examples": examples});
            } else {
                facts["companions"][slot] = json!({"relation": relation, "rows": "0"});
            }
        }

        let text = check_storage_facts_text(&facts.to_string()).expect("the facts document checks");
        let report: J = serde_json::from_str(&text).expect("the report renders");
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["findingsTotal"], 48);
        assert_eq!(report["findingsOmitted"], 16);
        let kept = report["findings"].as_array().expect("findings ride as an array");
        assert_eq!(kept.len(), MAX_REPORTED_FINDINGS);
        assert_eq!(report["verified"], false);
        // Determinism: the same document renders byte-identically every time.
        assert_eq!(check_storage_facts_text(&facts.to_string()).expect("renders again"), text);
        // Canonical order: the first kept findings are the first relation's examples
        // in supplied order, each carrying its adapter digest as identity and its
        // full literal detail.
        const FIRST_RELATION_ROWS: [(&str, &str); 8] = [
            ("00000000000000aa", "companion item_without_object: stored row 00000000000000aa"),
            ("00000000000000ab", "companion item_without_object: stored row 00000000000000ab"),
            ("00000000000000ac", "companion item_without_object: stored row 00000000000000ac"),
            ("00000000000000ad", "companion item_without_object: stored row 00000000000000ad"),
            ("00000000000000ae", "companion item_without_object: stored row 00000000000000ae"),
            ("00000000000000af", "companion item_without_object: stored row 00000000000000af"),
            ("00000000000000b0", "companion item_without_object: stored row 00000000000000b0"),
            ("00000000000000b1", "companion item_without_object: stored row 00000000000000b1"),
        ];
        for (i, finding) in kept.iter().take(MAX_COMPANION_EXAMPLES).enumerate() {
            assert_eq!(finding["code"], "STORAGE_FACT_ORPHAN");
            assert_eq!(finding["identity"], json!(FIRST_RELATION_ROWS[i].0), "example {i} rides in order");
            assert_eq!(finding["detail"], json!(FIRST_RELATION_ROWS[i].1));
            assert!(finding["detail"].as_str().unwrap().chars().count() <= DIAGNOSTIC_LIMIT);
        }
        // Every kept finding stays inside the closed code set; omitted ones are
        // counted, never silently dropped.
        assert!(kept.iter().all(|f| f["code"] == "STORAGE_FACT_ORPHAN"));
        assert_eq!(report["findingsTotal"], json!(kept.len() as u64 + report["findingsOmitted"].as_u64().expect("omission count")));
    }

    #[test]
    fn audit_structural_example_count_over_rows() {
        // Examples can only describe rows the group counted. Naming any example over
        // a zero-row group contradicts itself and must produce a finding, never a
        // silent pass — even under an otherwise proving receipt.
        let mut zero_rows = facts_clean();
        zero_rows["companions"][0] = json!({"relation": "item_without_object", "rows": "0", "examples": ["abcd"]});
        let report = facts_report(&zero_rows);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false, "an example over a zero-row group cannot verify clean");
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("companion item_without_object: 1 identity examples above 0 affected rows"));

        // Eight digests over a single row reject with one clear finding rather than
        // eight stored-row findings; edge_source_missing feeds no closure pairing,
        // so exactly this one finding rides.
        let mut crowded = facts_clean();
        let digests: Vec<String> = (0..8).map(|i| format!("{:016x}", 0xc0 + i)).collect();
        crowded["companions"][6] = json!({"relation": "edge_source_missing", "rows": "1", "examples": digests});
        let report = facts_report(&crowded);
        assert_eq!(report["verified"], false);
        assert_eq!(report["findingsTotal"], 1, "one clear finding, not one per example");
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("companion edge_source_missing: 8 identity examples above 1 affected rows"));
    }

    #[test]
    fn audit_structural_metadata_injected() {
        // Loader-written column and spelling anomalies ride as STORAGE_FACT_METADATA
        // findings in fixed order, each with its full literal detail.
        let mut facts = facts_clean();
        facts["metadata"]["objectColumns"] = json!("1");
        facts["metadata"]["keySpellings"] = json!("1");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 2);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = report["findings"].as_array().expect("findings ride as an array");
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_METADATA");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("object rows with unexpected loader-written columns: 1"));
        assert_eq!(findings[1]["code"], "STORAGE_FACT_METADATA");
        assert_eq!(findings[1]["identity"], json!(null));
        assert_eq!(findings[1]["detail"], json!("items whose bucket key spelling disagrees with the item key: 1"));
    }

    #[test]
    fn audit_structural_item_columns_injected() {
        // Item rows carrying loader-written columns ride as one
        // STORAGE_FACT_METADATA finding with its full literal detail.
        let mut facts = facts_clean();
        facts["metadata"]["itemColumns"] = json!("1");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_METADATA");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("item rows with unexpected loader-written columns: 1"));
    }

    #[test]
    fn audit_structural_edge_end_types_injected() {
        // An edge whose endpoint type disagrees with its object row rides as one
        // STORAGE_FACT_METADATA finding with its full literal detail.
        let mut facts = facts_clean();
        facts["metadata"]["edgeEndTypes"] = json!("1");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        assert_eq!(report["findingsOmitted"], 0);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_METADATA");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("edges whose endpoint type disagrees with the object row: 1"));
    }

    #[test]
    fn audit_structural_duplicate_item_keys_injected() {
        // A duplicate item-key group rides as one STORAGE_FACT_DUPLICATE finding with
        // its full literal detail, after any companion findings and before guard hashes.
        let mut facts = facts_clean();
        facts["duplicates"]["itemKeys"] = json!("1");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_DUPLICATE");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("duplicate item-key groups: 1"));
    }

    #[test]
    fn audit_structural_object_bucket_closure_injected() {
        // One object without a bucket breaks the object/bucket pairing closure:
        // the companion finding rides first, then the closure mismatch naming both
        // matched counts literally. No other pairing is touched.
        let mut facts = facts_clean();
        facts["companions"][2] = json!({"relation": "object_without_bucket", "rows": "1"});
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 2);
        let findings = report["findings"].as_array().expect("findings ride as an array");
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_ORPHAN");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("companion object_without_bucket: 1 rows lack their counterpart"));
        assert_eq!(findings[1]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[1]["identity"], json!(null));
        assert_eq!(findings[1]["detail"], json!("object/bucket: 3 matched rows vs 4 matched counterparts"));
    }

    #[test]
    fn audit_structural_bucket_guard_closure_injected() {
        // Five guards against four buckets breaks the bucket/guard pairing closure
        // alone: one COUNT_MISMATCH finding naming both matched counts literally.
        let mut facts = facts_clean();
        facts["counts"]["guards"] = json!("5");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("bucket/guard: 4 matched rows vs 5 matched counterparts"));
    }

    #[test]
    fn audit_structural_edge_link_item_closure_injected() {
        // Two edges against one link breaks the edge/link-item pairing closure alone:
        // one COUNT_MISMATCH finding naming both matched counts literally.
        let mut facts = facts_clean();
        facts["counts"]["edges"] = json!("2");
        let report = facts_report(&facts);
        assert_eq!(report["audit"], json!("weft-storage-facts/0.1"));
        assert_eq!(report["verified"], false);
        assert_eq!(report["receiptCoverage"], "complete");
        assert_eq!(report["findingsTotal"], 1);
        let findings = report["findings"].as_array().expect("one finding rides");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["code"], "STORAGE_FACT_COUNT_MISMATCH");
        assert_eq!(findings[0]["identity"], json!(null));
        assert_eq!(findings[0]["detail"], json!("edge/link-item: 1 matched rows vs 2 matched counterparts"));
    }
}
