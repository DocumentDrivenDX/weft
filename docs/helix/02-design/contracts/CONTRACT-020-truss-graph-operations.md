---
ddx:
  id: CONTRACT-020
  type: contract
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: CONTRACT-019
      kind: informed_by
    - id: CONTRACT-003
      kind: informed_by
    - id: weft.architecture
      kind: informed_by
---

# CONTRACT-020: Truss graph operations (`truss-host/0.2` and `0.3`)

## Purpose

Truss's graph interface (Truss ADR-011, Truss CONTRACT-016) was merged as a
Python implementation (`truss.graph`, about 1,300 lines) that plans, reads and
decodes in Python. Truss ADR-010 D2/D3 and ADR-011 D3/D5 require every graph
operation to be a Weft compile/check pair, with the host only executing
statements. This contract specifies the Weft side: the protocol additions that
multi-round operations need, the six graph operations, the exact installed
routine calls, the decoding rules and the planning rules for writes. A Rust
implementer should be able to build it without reading `graph.py`.

It also contains the implementation slice plan for Weft 0.4.59 and the Truss
host slice that reduces `graph.py` to a thin host.

## Sources and fidelity

- Truss source of truth: the Truss checkout at `origin/main` `72c93aa2`:
  `packages/python/src/truss/graph.py`, `_group_runtime.py`, `groups.py`,
  `catalog_runtime.py`, `_receipt_position.py`, `_acceptance_json.py` and the
  installed SQL in `_catalog_runtime/graph.sql`, `history.sql`, `key-read.sql`,
  `read.sql`, `reader.sql`, `groups.sql` and `person-entrypoints.sql`.
- **Fidelity rule.** The port is faithful: for every input and every sequence of
  native results, the Weft operation returns the outcome the Python
  implementation returns, including refusal kind, operation index and detail
  text, except where this contract lists a deviation (Deviations, D-1 to D-14).
  Quirks that look like defects are kept and listed in R-9 so that they are
  fixed on purpose, not by accident.
- Python names are cited in `code` so reviewers can trace each rule.

## Scope and Boundaries

- Weft owns: request validation, planning, every statement's text and
  parameters, the inter-round state, result validation, decoding of every
  native payload, the exact value encodings, the outcome JSON.
- Truss owns: the installed routines (unchanged by this contract), the release
  manifest and documents it packages, transaction custody, the hosts and their
  public types.
- Weft performs no I/O and never begins, commits, retries or rolls back a
  transaction. Retrying the native group call after `request_conflict` is
  planning, not a transaction retry: it is one more round in the caller's
  transaction, exactly as the Python implementation does.
- Not in scope: the registered feed with acknowledgement, traversal, catalog
  preparation, the scoped closure check (`truss.graph_closure`, see R-15),
  the `person_apply_group_prepared` route (D-1).

## Normative Surface

### 1. Operations and functions

| Logical name (this contract) | Wire `operation` (Truss CONTRACT-016 name) | Weft functions | Python API |
|---|---|---|---|
| `graph.object.read` | `object.read_by_key` | `compile_truss_object_read_by_key_json` / `check_truss_object_read_by_key_json` | `read_object_by_key` |
| `graph.edge.read` | `edge.read_by_key` | `compile_truss_edge_read_by_key_json` / `check_…` | `read_edge_by_key` |
| `graph.neighborhood` | `edges.neighborhood` | `compile_truss_edges_neighborhood_json` / `check_…` | `list_incident_edges` |
| `graph.apply` | `graph.apply` (key-addressed subset of `group.apply`, OQ-1) | `compile_truss_graph_apply_json` / `check_…` | `apply` |
| `graph.history` | `history.revisions` | `compile_truss_history_revisions_json` / `check_…` | `entity_revisions` |
| `graph.feed` | `feed.read_after` | `compile_truss_feed_read_after_json` / `check_…` | `read_feed_after` |
| `graph.closure.inspect` | `graph.closure.inspect` | `compile_truss_graph_closure_inspect_json` / `check_…` | `inspect_graph_closure` |

The function stem is `truss_` + the wire operation with `.` replaced by `_` +
`_json`, which is what Truss `host_operations._weft_pair` derives. `call_json`
(CONTRACT-019) dispatches the installation pair and the graph functions in §1 and §14 that Weft supports. Check functions take
`{"program":…,"results":…}` through `call_json`.

`group.apply` in this release accepts only the four key-addressed operations of
CONTRACT-016 (`put_object`, `put_edge`, `delete_object`, `delete_edge`). Mixing
them with engine operations is not supported (OQ-1).

### 2. Protocol additions

#### 2.1 Version

`truss-host/0.2` introduced the graph operations in §1. `truss-host/0.3`
adds the release declaration (§2.9), the fixed body check (§13) and the copy
store operations (§14).

| Operation | Accepts |
|---|---|
| `graph.changes`, `graph.reset_positions`, `graph.replace`, `graph.apply_batch` and `records.read` | `truss-host/0.3` |
| The seven graph operations of §1 | `truss-host/0.2`, `truss-host/0.3` |
| `installation.inspect` | `truss-host/0.1`, `truss-host/0.2`, `truss-host/0.3` |

A program echoes the protocol of its request. A `truss-host/0.2` request gets
the same program as today, so existing hosts keep their execution loop. The C,
Python and WASM exposures report `truss-host/0.3`. A host that sends an older
protocol with a new operation receives `unsupported_protocol` before any
statement. A host that needs a new operation refuses a Weft binding that reports
an older protocol.

Binding exports: the Python and WASM modules each export one function per name
in `weft_runtime::truss_host::OPERATIONS`, with that name, in addition to
`call_truss_host_json`. The only other `compile_truss_*` and `check_truss_*`
exports are these:

| Binding | Exports outside `OPERATIONS` |
|---|---|
| Python | `compile_truss_postgresql_json`, `compile_truss_runtime_json`, `compile_truss_runtime_page_json` |
| WASM | `compile_truss_runtime_json`, `compile_truss_runtime_page_json`, `compile_truss_copy_json`, `check_truss_copy_json` (§16) |

`truss_host::tests::python_and_wasm_export_every_operation_and_only_listed_extras`
reads both bindings' sources and fails when an operation is missing or an
unlisted export appears.

#### 2.2 Request envelope and bounds

The envelope is CONTRACT-019's: exactly `protocol`, `operation`, `input`.
Per-operation byte bounds replace the single 1 MiB bound:

| Item | Bound | On excess |
|---|---|---|
| Request (`compile`) | 8 MiB (`graph.apply`, `graph.closure.inspect`), 1 MiB (others, with copy writer bounds in §14.1 and §14.4) | `refused` / `invalid_request` (copy writer exceptions in §14.1 and §14.4) |
| Program passed to `check` | 64 MiB | `error` / `execution_obligation` |
| Results passed to `check` | 48 MiB (96 KiB for `graph.apply_batch`) | `error` / `execution_obligation` |
| Program produced by `check` | 64 MiB | `refused` / `invalid`, detail message `resource` |
| Statements per round | 256 | (planner never exceeds it) |

JSON is parsed with duplicate-member rejection and depth 128
(`weft_model::json::checked_json` admission rules, with the byte bounds above).
Unknown members, missing members or wrong JSON types anywhere in `input` outside
`input.operations` are refused `invalid_request`. Problems inside
`input.operations` follow §8.1 (Python returns `invalid`).

Every integer in `input` and in every outcome is a canonical decimal string
(`0|[1-9][0-9]*`, CONTRACT-010), never a JSON number.

#### 2.3 Program

A program has the CONTRACT-019 members plus `state`:

```json
{
  "protocol": "truss-host/0.2",
  "operation": "group.apply",
  "round": 3,
  "max_rounds": 8192,
  "statements": [
    {"sql": "SELECT pg_catalog.encode(truss.person_group_context($1::pg_catalog.text,$2::pg_catalog.text),'base64')",
     "params": [{"family": "text", "value": "truss-catalog-runtime/0.76-candidate"},
                {"family": "text", "value": "<64 hex>"}],
     "columns": 1}
  ],
  "obligations": ["text_results", "operation_savepoint"],
  "state": { },
  "digest": "sha256:…"
}
```

- `round` starts at 1 in the program `compile` returns. A program `check`
  returns has `round` = the checked program's `round` + 1. `max_rounds` is fixed
  by `compile` and copied unchanged. A `check` that would produce `round` >
  `max_rounds` returns `{"outcome":"error","class":"execution_obligation","message":"Round budget exceeded"}`.
  `check` also refuses (`execution_obligation`) a program whose `round` exceeds
  its `max_rounds` or whose `max_rounds` differs from the operation's constant.
- **`state` (new).** A JSON object that carries everything the next round
  needs: the normalized input, the release identity, the phase and the read
  cache (§2.5). It is a member of the program, so the CONTRACT-019 digest
  (`sha256:` over the canonical JSON of the program without `digest`, computed
  with `weft_core::mutation::canonical` and `weft_core::json::sha256`) covers
  it. A host never reads or changes it; `check` verifies the digest before it
  reads `state`. The digest is an integrity check, not authentication (R-12).
  `state.schema` is `"truss-graph-state/0.1"`; the rest of `state` is
  Weft-internal and may change between Weft versions without a protocol change.
  A program is only valid with the Weft version that produced it.
- For §1 and `records.read` (§14.7), `obligations` includes `text_results` and `operation_savepoint` in
  every round, plus `transaction_setup` in the round described in §2.9. Each round
  runs in its own operation savepoint (Truss `host_operations._execute`): writes of a
  successful round are released into the caller's transaction; a round with a
  statement error is rolled back to its savepoint.

`max_rounds` constants:

| Operation | `max_rounds` | Basis |
|---|---|---|
| `object.read_by_key` | 2 | catalog, lookup |
| `edge.read_by_key` | 4 | catalog; three prefetchable reads, each may need its own round after an earlier error |
| `edges.neighborhood` | 8 | catalog; up to three node/relationship reads; page; pins |
| `graph.apply` | 8192 | each round resolves at least one read; 1,024 operations need at most about 3 reads each, plus incident pages, original request, context, apply, retry original, recover |
| `history.revisions` | 8 | catalog; node read or edge row; one R14 call per entity (at most object, edge, partner entity, plus endpoint nodes in one prefetched round); OQ-2 decision |
| `graph.closure.inspect` | 2 | owner read demanded; roles, routines and privileges prefetched in the same round |
| `feed.read_after` | 12 | catalog; pins (prefetched together); feed page; R14 of every touched entity (one round); partner reads; partner R14 and endpoint nodes (one round each, prefetched level by level) |
| Copy store routine calls (§14.1–§14.4) | 1 | one call |
| `records.read` (§14.7) | 2 | one demanded statement, followed by the terminal check |

#### 2.4 Statements

An installed-routine statement has this form. §13 and §14.7 specify
fixed SQL reads, and §14.2 specifies an ordered stream.

```
SELECT <cast>(truss.<routine>(<arguments>)[, …])
```

- One call to one installed `truss.` routine, schema-qualified; helper
  functions only from `pg_catalog`, schema-qualified.
- Parameters are positional `$1`, `$2`, … (CONTRACT-015), each sent as text
  (`{"family":"text","value":…}`), and cast in the SQL text
  (`$n::pg_catalog.text`, `::pg_catalog.int4`, `::pg_catalog.int8`,
  `::pg_catalog.jsonb`). A SQL `NULL` argument is never a parameter (the Python
  host requires every parameter to be a string): it is written in the SQL text as
  `NULL::pg_catalog.<type>`. Fixed numeric limits are written as literals.
- A `bytea` argument is sent as standard base64 text and converted with
  `pg_catalog.decode($n::pg_catalog.text,'base64')`. This keeps the exact bytes
  whatever the server or client encoding is.
- A `bytea` result is returned as `pg_catalog.encode(<call>,'base64')`. Weft
  removes `\n` (PostgreSQL inserts one every 76 characters), then decodes strict
  standard base64 (padding required, no other whitespace). A `bigint` result is
  returned as `<call>::pg_catalog.text`. SQL NULL stays NULL.
- A scalar routine statement returns exactly one row and `columns` = 1.
  The fixed SQL for `records.read` also returns one row with one text cell.
  Its bound parameters follow the same text transport and numeric cast rules.

#### 2.5 Read cache, demand rounds and effects

The graph operations are written as pure **planners** over a read cache.

- A **read** is one call to a routine marked *read* in §5, identified by a
  **read key**: the canonical JSON text (`weft_core::mutation::canonical`) of a
  descriptor array, for example
  `["lookup","adoc","m","N","n-primary","W3sia2luZCI6InN0cmluZyIsInRleHQiOiJhIn1d"]`.
- `state.reads` maps read keys to `{"cell": <text or null>}` (the single result
  cell, undecoded) or `{"native": "<SQLSTATE>"}`. Decoding happens only when a
  planner consults the entry, so a decode failure of a read the faithful
  sequence never consults has no effect.
- `state.pending` lists, in statement order, the read key (or effect key) of
  each statement in the program.
- **Planner run.** `compile` runs the planner with an empty cache. `check`
  first records the round's results into the cache, then runs the planner again
  from the start over the normalized input and the cache. Planners are
  deterministic and consult reads in the same order as the Python
  implementation calls the routines. When the planner consults a read that is
  not cached, it stops and returns a demand.
- **Demand.** The next program's first statement is the consulted read. The
  planner may add *prefetchable* reads (§5) that the faithful sequence can
  consult later and that are determined by the input and cache so far, in
  ascending operation order, without duplicates, up to 256 statements. A read
  that is not prefetchable is only issued as the first statement of a round.
- **Errors.** A statement error with class `native` is recorded as
  `{"native": sqlstate}` and is *not* terminal: the planner maps it when it
  consults that read, using the call site's table in §5. Statements after the
  error were not executed (CONTRACT-015) and are dropped from `pending`; they
  are demanded again if still needed. Because the savepoint was rolled back and
  reads have no lasting effects (assumption A-2), re-issuing is safe.
- **Effects.** `person_apply_group` and `person_recover_group_request` are
  *effects*. An effect is always the only statement of its round, its key
  includes the round number (`["apply", round]`, `["recover", round]`), and an
  effect key is never issued twice. Its result or error is consulted
  immediately by the planner.
- **Termination.** Every round resolves at least its first statement, so a
  planner reaches an outcome within the number of distinct reads it can demand
  plus its effects. `group.apply` issues the apply effect only when
  `round + 2 ≤ max_rounds`, so that the request-conflict retry (original request,
  recover) always fits; otherwise it refuses `invalid` with detail message
  `resource` before any effect.

#### 2.6 Results

`check` accepts `results` = `{"statements":[…]}` where the array is either one
success per statement, or k successes (0 ≤ k < n) followed by exactly one
error. A success is `{"rows":[[cell]]}`: exactly one row of exactly one cell,
each a string or `null`. Anything else (more entries than statements, an error
that is not last, a success after an error, a row count other than one, a
non-string cell) is `error` / `execution_obligation`.

#### 2.7 Native errors and outcomes

- `class` `transport_lost`, `cancelled` or `deadline`: terminal, as CONTRACT-019
  (`{"outcome":"error","class":…,"message":"Statement did not complete"}`).
- `class` `native` without a valid five-character SQLSTATE, or an unknown class:
  `error` / `execution_obligation`.
- `class` `native` with a SQLSTATE: recorded in the cache (§2.5) and mapped at
  the consult site. CONTRACT-019's blanket rule (`P1403` →
  `refused`/`authorization_denied`, anything else → `error`/`native`) is the
  **default site mapping**; §5 lists the sites that differ (for example
  `55P03` → `busy` for ordinary reads and `catalog_changed` for the feed).
- An `error` / `native` outcome carries its SQLSTATE and a bounded message that
  identifies the failed operation without including row data or SQL text. R1
  uses `Truss reader catalog failed`; R3 uses `Truss type reference failed`;
  R4 uses `Truss relationship reference failed`.

Terminal outcomes:

```json
{"outcome": "ok", "value": {"kind": "<value kind>", …}}
{"outcome": "refused", "code": "<graph refusal kind>", "detail": {"index": "2", "message": "…"}}
{"outcome": "error", "class": "execution_obligation", "message": "…"}
```

- The graph refusal kinds are CONTRACT-016's: `version_conflict`,
  `key_conflict`, `not_found`, `has_edges`, `endpoint_violation`,
  `multiplicity`, `invalid`, `request_conflict`, `request_expired`,
  `catalog_changed`, `authorization_denied`, `busy`, `unsupported`. Envelope
  refusals keep CONTRACT-019's codes (`invalid_request`, `unsupported_protocol`,
  `unknown_operation`).
- `detail.index` is present only when Python's `GraphRefused.index` is not
  `None`; `detail.message` is Python's `GraphRefused.detail` (often `""`).
- `not_found` *as a value* (`GraphNotFound`) is `{"outcome":"ok","value":{"kind":"not_found"}}`,
  distinct from the refusal code `not_found` (a write refused for a missing key).
- `history_unavailable` is a value:
  `{"outcome":"ok","value":{"kind":"history_unavailable","reason":"<reason>"}}`.
- A Python path that raises an exception (for example a malformed native
  payload) is `error` / `execution_obligation` with a fixed message.

#### 2.8 Release manifest

Every graph `input` has `"release": {"manifest_base64": "<standard base64>"}`:
the exact bytes of the Truss package's `_catalog_runtime/manifest.json`. Weft
decodes it (at most 1 MiB), computes `release_sha256` = lowercase hex sha256 of
the bytes, and parses the JSON (duplicate members refused). `release_id` is the
string member `releaseId` (1 to 4,096 UTF-8 bytes). Any failure refuses
`invalid_request`. Every routine call passes `release_id` and `release_sha256`
as its `expected_release` and `expected_digest` arguments, exactly as Python's
`_release()` does (`manifest['releaseId']`, `sha256(manifest bytes).hexdigest()`).
Verifying the package's other files against the manifest
(`_verified_release`) stays a host packaging concern.

#### 2.9 Release declaration (`truss-host/0.3`)

The installed routines refuse a session in which `truss.runtime_digest` is not
the digest of the installed release. With `truss-host/0.2` the host sets it on its
connection, as today. With `truss-host/0.3` Weft does it: the round 1 program of
every operation in §1 and §14, except `graph.closure.inspect`, has the obligation
`transaction_setup` and this member:

```json
"setup": {"sql":"SELECT pg_catalog.set_config('truss.runtime_digest',$1::pg_catalog.text,true)",
          "params":[{"family":"text","value":"<dig>"}],"columns":1}
```

`installation.inspect` and `graph.closure.inspect` call no routine that checks the
digest and have neither. **`transaction_setup`** means:

- The host runs `setup` once, inside a savepoint of its own, under the same custody
  as the operation (connection, deadline, cancellation). It releases that savepoint
  before it opens the first round's. The value survives the release and a rollback
  to a later savepoint, so later rounds have no `setup`.
- `setup` is not one of the `statements`. It is not in the results, and no count
  of statements in this contract includes it. The host ignores its row.
- If it fails, the host rolls back to that savepoint and releases it, runs nothing
  else and reports the error itself by the table of Truss CONTRACT-015. The caller's
  transaction stays usable, unless the cleanup cannot be confirmed (§14, "Cleanup").
- The value lasts until the caller's transaction ends, or until the caller rolls
  back to a savepoint of its own that is older. Each operation sets it again.

#### 2.10 Session time zone

The graph operations need no particular session time zone. Each installed routine these programs call sets `TimeZone` to `UTC`
for its own duration, and the cells are text or base64 that PostgreSQL does not
convert. Truss CONTRACT-015 still asks for `UTC` on a Go host's session; the
owner of the connection sets it. Section 15 specifies how administration runs in any session time zone.

### 3. Values and shared JSON shapes

#### 3.1 Exact cells (CONTRACT-010)

Input and output values are exact cells:

| Kind | JSON | Python type |
|---|---|---|
| string, integer, decimal, binary, timestamp, date | `{"kind":K,"text":T}` | `TextValue` |
| boolean | `{"kind":"boolean","value":true}` | `BooleanValue` |
| null | `{"kind":"null"}` | `NullValue` |
| sequence | `{"kind":"sequence","items":[cell,…]}` | `SequenceValue` |
| map | `{"kind":"map","entries":[{"key":S,"value":cell},…]}` | `MapValue` / `MapEntry` |
| localTimestamp | `{"kind":"localTimestamp","text":T}` | `LocalTimestampValue` |

Objects are closed (exactly these members). Weft does not validate the text of
scalar kinds (Python's `TextValue` does not); the engine does. Cell equality is
equality of canonical JSON text, which matches Python dataclass equality.

The host converts Python inputs before building `input` (typed construction):
`str` → string, `int` → integer with `str(int)`, `bool` → boolean, `None` →
null, exact objects → their cells. `LocalTimestampValue` text is validated by
the Python type before transport.

#### 3.2 Shared shapes

```
NodeType  = {"document_id": S, "module_id": S, "record_id": S}
EdgeType  = {"document_id": S, "module_id": S, "relationship_id": S}
NodeRef   = {"type": NodeType, "key": [cell | null, …]}
Identity  = {"id": D, "type_id": D, "definition_pin": S, "owner": {"document_id": S, "module_id": S}}
Values    = [[name, cell], …]        // order specified per operation
Actor     = [[key, cell], …]
Expected  = {"state":"any"} | {"state":"absent"} | {"state":"version","version": D}
```

`D` is a canonical decimal string. A `type` member is a `NodeType` when it has
`record_id` and an `EdgeType` when it has `relationship_id`. `null` appears in a
`NodeRef.key` only where §8.6 says so.

#### 3.3 Decoding native cells

- **Stored and retained cells** (`_cell`): edge-row `props`, history event
  property values and asserted-origin values. A cell must be an object; `null`
  → null; `boolean` → `{"kind":"boolean","value":v}`; `sequence` and `map`
  recursively; `localTimestamp` → localTimestamp (text must match
  `YYYY-MM-DDTHH:MM:SS.ffffff`); `string|integer|decimal|binary|timestamp|date`
  → that kind with its `text`. Any other shape is `execution_obligation`.
- **Flat object-read cells** (`logical_object_cell(local=False)`): values from
  `person_lookup_string_key`. A JSON string → string cell; `true`/`false` →
  boolean; JSON `null` → null; an object → exact cell, closed: `{"kind":"null"}`,
  `{"kind":"boolean","value"}`, `{"kind":"sequence","items"}`,
  `{"kind":"map","entries"}` or `{"kind","text"}` with a kind from §3.1;
  `localTimestamp` → `execution_obligation`.

#### 3.4 Canonical encodings Weft owns

All JSON below is written with `weft_core::mutation::canonical` (sorted keys,
no whitespace, serde_json escaping: `\"`, `\\`, `\b`, `\f`, `\n`, `\r`, `\t`,
other controls `\u00xx` lowercase, no escaping of non-ASCII). Every object key
in these payloads is ASCII, so this is byte-identical to Python's
`json.dumps(…, sort_keys=True, separators=(',',':'), ensure_ascii=False)`.
Sorting of names (values, `unset`) is by Unicode code point (Rust `str` order),
which is Python's `sorted` order.

| Encoding | Definition | Python |
|---|---|---|
| **E1 graph request digest** | lowercase hex sha256 of canonical `{"operations":[W…],"profile":"truss-graph-interface/0.1"}`; W per §8.2 | `_canonical`, `_operation_wire` |
| **E2 asserted origin** | `{"entries":[{"key":K,"value":{"kind":"string","text":V}}…],"kind":"map"}` with entries `truss.graph.request` = E1, `actor` if given, `now` if given, sorted by key | `apply` |
| **E3 group input bytes** | canonical of the group input object, §8.4 | `_bytes(_wire(input))` |
| **E4 group request bytes** | `{"state":"none"}`, or `{"identity":{"authorizedScopeIdentity":A,"inputProfile":"truss-group-input/0.1.0","interfaceVersion":"truss-request-identity/0.1.0","requestId":R},"state":"present"}` | `_bytes(_wire(request))` |
| **E5 documents bytes** | `[{"documentId":I,"sourceText":T},…]` in input order | `apply_group` |
| **E6 lookup key values** | canonical array of the key cells (strings as `{"kind":"string","text":…}`); native parses it as `jsonb`, so member order is not significant | `lookup_key_in_transaction` |
| **E7 neighborhood continuation** | base64url **with** `=` padding of `json.dumps({"documentId","key","moduleId","relationshipId"}, sort_keys=True, separators=(',',':'))` with `ensure_ascii=True`: non-ASCII as `\uxxxx` lowercase, astral characters as surrogate pairs | `list_incident_edges` |
| **E8 history selection** | `{"definitionId":D,"documentId":Doc,"id":"n","kind":"object"|"edge","moduleId":M}` sent as `jsonb` | `_read_history` |

E1 and E3 must match Python byte for byte, so that a request written by the
Python host replays through Weft and the reverse (S2 golden vectors).

### 4. Catalog functions (pure)

The reader catalog (R1) is
`{"catalogRevision":n,"layoutProfile":…,"modules":[M…]}`; numbers in it are JSON
integers. Each module `M` has `documentId`, `moduleId`, `types`
(`{typeId,recordId,kind,provisional}`), `properties`
(`{propertyId,typeId,fieldId,name,scalarType,nullability,cardinality,itemDefinition}`,
readable properties only), `keys` (`{typeId,keyId,keyNumber,propertyIds,primary}`),
`relationships`
(`{relationshipId,authoredId,name,…,endpoints:[{sourceType,targetType}],associationTypeId?}`).

- **`record(NodeType)`** (`_record`): the first module with that `documentId`
  and `moduleId`, and in it the first type with `kind == "record"` and
  `recordId == record_id`. Returns `typeId`, `properties` = that module's
  properties with that `typeId` (by `propertyId`), `primary` = the first key in
  that module with that `typeId` and `primary == true`, or none. None if not
  found.
- **`types()`** (`_types`): for every module and every record type in it,
  `typeId → (NodeType, primary, names)`, `names` = `propertyId → name` of that
  module's properties of the type. A later module overwrites an earlier one.
- **`association(EdgeType)`** (`_association`), consulting reads:
  1. Find the first module with the edge type's document and module. In it, the
     first relationship with `authoredId == relationship_id`. If there is none,
     or it has no `associationTypeId`: none (do not search other modules).
  2. `types()[associationTypeId]` must exist and have a primary key with exactly
     one property; `record(record type)` must exist.
  3. `record_pin` = R3 for the record's NodeType; `relationship_pin` = R4 for
     the edge type. If either is absent: none.
  4. Result: `relationTypeId` (= `relationshipId`), `recordType`,
     `recordTypeId`, `properties` (of the record), `keyName` (= name of the
     primary key's property), `recordPin`, `relationshipPin`, `endpoints`.
  Python calls `_association` and its two reads afresh at every call site; Weft
  reads each pin once per operation and reuses it (D-2).

### 5. Installed routine calls

`rel` = `release_id`, `dig` = `release_sha256` (§2.8). "Default" mapping is
§2.7's. "Refusal mapping" (`_refusal`) is: `P1403` → `authorization_denied`,
`22023` → `invalid`, `54000` → `invalid`, `55P03` → `busy`, `0A000` →
`unsupported`, each with `detail.message` = the SQLSTATE; any other SQLSTATE →
`error`/`native`.

**R1 reader catalog** — read, demanded only (first read of every operation).
Key `["catalog"]`.
```sql
SELECT pg_catalog.encode(truss.person_reader_catalog(65536,1048576,$1::pg_catalog.text,$2::pg_catalog.text),'base64')
```
Params `[rel, dig]`. Decode: base64 → UTF-8 JSON object with `modules` array.
Native `P1403` → `refused` / `authorization_denied`; `55P03` → `refused` /
`busy`; every other native SQLSTATE → `error` / `native` with that SQLSTATE
and message `Truss reader catalog failed`. SQL NULL or malformed catalog data
→ `error` / `execution_obligation`.

**R2 key lookup** — read, prefetchable. Key
`["lookup",doc,module,record,keyId,base64(E6)]`.
```sql
SELECT pg_catalog.encode(truss.person_lookup_string_key($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,NULL::pg_catalog.bytea,pg_catalog.decode($5::pg_catalog.text,'base64'),NULL::pg_catalog.bytea,1048576,$6::pg_catalog.text,$7::pg_catalog.text),'base64')
```
Params `[doc, module, record, keyId, base64(E6), rel, dig]`; `keyId` is the
primary key's `keyId`. NULL → not found. Otherwise a JSON object; require
`profile` ∈ {`truss-python-scalar-object/0.4`, `truss-python-logical-object/0.1`},
`releaseId == rel`, `releaseSha256 == dig`, else `execution_obligation`. Used
members: `documentId`, `moduleId`, `id`, `typeId`, `definitionPin`, `version`,
`catalogRevision`, `values` (`[[name, flat cell]…]`, §3.3). Identity =
`{id, type_id: typeId, definition_pin: definitionPin, owner: {documentId, moduleId}}`.
Error mapping (`lookup_key_in_transaction` then `_read`): `P1403` →
`authorization_denied`, message `unauthorized`; `22023` → `invalid`, message
`source_or_key`; `0A000` → `invalid`, `profile`; `54000` → `invalid`,
`resource`; `55P03` → `busy`; other → `error`/`native` with SQLSTATE.

**R3 type reference** — read, prefetchable. Key `["typeref",doc,module,record]`.
```sql
SELECT pg_catalog.encode(truss.person_group_type_reference($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text),'base64')
```
Params `[doc, module, record, rel, dig]`. Pin = member `definitionPin`. SQL
NULL → no pin. `P1403` → `refused` / `authorization_denied`; `55P03` →
`refused` / `busy`; other native errors → `error` / `native` with message
`Truss type reference failed` and that SQLSTATE. A non-NULL payload that is
malformed or lacks a required pin member → `error` / `execution_obligation`.

**R4 relationship reference** — read, prefetchable. Key
`["relref",doc,module,relationship]`. Routine
`truss.person_group_relationship_reference`, same argument shape as R3. SQL
NULL → no pin. `P1403` → `refused` / `authorization_denied`; `55P03` →
`refused` / `busy`; other native errors → `error` / `native` with message
`Truss relationship reference failed` and that SQLSTATE. A non-NULL payload
that is malformed or lacks a required pin member → `error` /
`execution_obligation`.

**R5 original request** — read, **demanded only** (it authorizes a retained
receipt). Key `["original",request_id]`.
```sql
SELECT pg_catalog.encode(truss.person_graph_original_request($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text),'base64')
```
Params `[request_id, rel, dig]`. NULL → none. Else JSON
`{"outcome":"expired"}` or
`{"outcome":"found","inputBase64","requestBase64","documentsBase64"}`.
Errors: refusal mapping.

**R6 edge by key** — read, prefetchable. Key `["edge",doc,module,relationship,key]`.
```sql
SELECT pg_catalog.encode(truss.person_graph_edge_by_key($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text,$6::pg_catalog.text),'base64')
```
Params `[doc, module, relationship, key text, rel, dig]`. NULL → none. Else the
edge row (§6). Errors: refusal mapping.

**R7 incident edges** — read, prefetchable. Key
`["incident",nodeId,nodeTypeId,direction,relTypeId|null,cursor|null,limit,maxBytes]`.
```sql
SELECT pg_catalog.encode(truss.person_graph_incident_edges($1::pg_catalog.int8,$2::pg_catalog.int4,$3::pg_catalog.text,<rel>,<cursor>,$k::pg_catalog.int4,$k+1::pg_catalog.int4,$k+2::pg_catalog.text,$k+3::pg_catalog.text),'base64')
```
`<rel>` is `$4::pg_catalog.int4` or `NULL::pg_catalog.int4`; `<cursor>` is the
next parameter `::pg_catalog.jsonb` (canonical JSON of
`{"documentId","key","moduleId","relationshipId"}`) or `NULL::pg_catalog.jsonb`;
parameters are numbered densely in argument order. Result
`{"edges":[row…],"more":bool}`. Errors: refusal mapping.

**R8 read after** — read, demanded only. Key
`["feed",after|null,limit,documents,maxBytes]`.
```sql
SELECT pg_catalog.encode(truss.person_graph_read_after(<after>,$k::pg_catalog.int4,$k+1::pg_catalog.jsonb,$k+2::pg_catalog.int4,$k+3::pg_catalog.text,$k+4::pg_catalog.text),'base64')
```
`<after>` is `$1::pg_catalog.text` or `NULL::pg_catalog.text`; documents is the
canonical JSON array of document ids. Result
`{"transactions":[{"writerXid","position","facts":[{"seq","at","kind","typeId","id","version","eventBase64"}…]}…],"next"}`.
Errors (`_feed_raw`): `P1403` → `authorization_denied`; `22023` → `invalid`;
`55P03` → **`catalog_changed`**; `54000` → `invalid`; message = SQLSTATE; other
→ `error`/`native`.

**R9 association partner** — read, prefetchable. Key
`["partner",xid,doc,module,relationship,kind,key]`.
```sql
SELECT truss.person_graph_association_partner($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text,$6::pg_catalog.text,$7::pg_catalog.text,$8::pg_catalog.text)::pg_catalog.text
```
Params `[writer xid, doc, module, relationship, "o"|"e", key text, rel, dig]`.
NULL → none; else entity id. Errors: refusal mapping.

**R10 history page** (superseded by R14; kept for its table) — read, prefetchable. Key
`["history",kind,doc,module,definition,id,cursorBase64|null]`.
```sql
SELECT pg_catalog.encode(truss.read_history($1::pg_catalog.jsonb,<cursor>,NULL::pg_catalog.int8,4096,8388608,$k::pg_catalog.text,$k+1::pg_catalog.text),'base64')
```
`$1` = E8; `<cursor>` = `pg_catalog.decode($2::pg_catalog.text,'base64')` or
`NULL::pg_catalog.bytea`. Result `{"outcome":"page","events":[…],"safeWatermarkXid",
"cursorBase64"?}`; each event `{contentBase64, sha256, writerXid, seq, version}`;
`content` = strict base64 decode, and its lowercase hex sha256 must equal
`sha256`, else `execution_obligation`. `read_history` is called directly, not
through a `person_` wrapper (Truss graph closure lists it). Before the call,
Python validates the entity (`_read_history`): `kind` object/edge, `id` 1 to
2^63−1, document/module/definition 1 to 4,096 UTF-8 bytes without NUL; else the
page is unavailable `context`. Error mapping to `history_unavailable` reason:
`P1403` → `authorization`, `54000` → `resource`, `0A000` → `profile`,
`55000` → `integrity`, `22023` → `context`, `P1010` → `history`. `55P03` →
`refused` / `busy`; other SQLSTATEs → `error` / `native`.

**R14 entity events** — read, prefetchable (Truss `e0450efe`, the OQ-2 decision). Key
`["events",kind,doc,module,definition,id]`. One call returns every retained event
of one entity below the snapshot frontier, oldest first by integer
(`writerXid`, `seq`); there is no cursor.
```sql
SELECT pg_catalog.encode(truss.person_graph_entity_events($1::pg_catalog.jsonb,$2::pg_catalog.int4,$3::pg_catalog.int4,$4::pg_catalog.text,$5::pg_catalog.text),'base64')
```
Params `[E8, "65536", "16777216", rel, dig]`. Result
`{"outcome":"events","safeWatermarkXid","events":[{contentBase64,sha256,writerXid,seq,version}…]}`;
the events decode exactly as R10 page events (strict base64, sha256 check). An
unknown entity gives `"events":[]`. Error table follows R10's
`history_unavailable` reasons, except `55P03` → `refused` / `busy`; `54000`
(over the count or byte bound) never truncates and is reason `resource`. R10 is
no longer used by Weft.

**R11 group context** — read, **demanded only** (it takes `schema_head FOR SHARE
NOWAIT`). Key `["context"]`. Routine `truss.person_group_context($1,$2)`, base64
result: `{layoutProfile, mutationProfile, valueProfile, requestFingerprintProfile,
authorizedScopeIdentity, sourceEpoch, historyProfile, …}` (profiles are
`{identity,version,sha256}`). Errors: `P1403` → `authorization_denied`; `55P03` → `busy`; other →
`error`/`native` with SQLSTATE.

**R12 apply group** — effect. Key `["apply",round]`.
```sql
SELECT pg_catalog.encode(truss.person_apply_group(pg_catalog.decode($1::pg_catalog.text,'base64'),pg_catalog.decode($2::pg_catalog.text,'base64'),pg_catalog.decode($3::pg_catalog.text,'base64'),$4::pg_catalog.text,$5::pg_catalog.text),'base64')
```
Params `[base64(E3), base64(E5), base64(E4), rel, dig]` (input, documents,
request). Result decoded by §8.7. Errors: `P1403` → `authorization_denied`;
other → `error`/`native`.

**R13 recover group request** — effect. Key `["recover",round]`. Routine
`truss.person_recover_group_request` with the same argument shape as R12,
passing the original `inputBase64`, `documentsBase64`, `requestBase64` from R5
in that order. Same error mapping as R12.

### 6. Edge rows

R6 and R7 rows (`runtime_graph_edge_row`):

```json
{"relTypeId":"7","relationshipId":"L","documentId":"adoc","moduleId":"m",
 "edgeId":"12","edgeVersion":"1","key":"e1",
 "object":{"id":"13","typeId":"5","version":"2","props":{"<propertyId>":cell}},
 "source":{"id":"10","typeId":"4","props":{"<propertyId>":cell}},
 "target":{"id":"11","typeId":"4","props":{…}}}
```

**Edge projection** (`_edge`), used by `edge.read_by_key` and
`edges.neighborhood`:

- `type` = `{document_id: documentId, module_id: moduleId, relationship_id: relationshipId}`.
- `key` = `[{"kind":"string","text":key}]`.
- `identity` = `{id: edgeId, type_id: relTypeId, definition_pin: <R4 pin for this
  edge type>, owner: {documentId, moduleId}}`. No pin → `execution_obligation`
  (Python raises constructing the identity).
- `source`/`target`: `types()[typeId]` (missing → `execution_obligation`); no
  primary key → key `[]`; else the `_cell` of `props[str(pid)]` for each primary
  `propertyId` in order, skipping absent ones.
- `values`: for each `object.props` member whose id is in
  `types()[object.typeId].names`, `[name, _cell(cell)]`, sorted by name
  (code point). This is the readable projection: the routine returns only
  readable properties, and names come from the reader catalog.
- `version` = `edgeVersion + object.version − 1`.

**Edge state** (`_edge_state`), used by `group.apply`: needs R4 for the row's
edge type, `types()[object.typeId]` and R3 for that record type, and for each
endpoint `types()[typeId]` and R3 for that node type. Any missing → refusal
`authorization_denied` with the operation index. State:
`edge` = stored reference to `{edgeId, relTypeId, edge pin, row document/module}`;
`object` = stored reference to `{object.id, object.typeId, record pin, record
type document/module}`; `endpoints` = stored references `{id, typeId, node pin,
node type document/module}`; `edgeVersion`, `objectVersion`,
`version = edgeVersion + objectVersion − 1`; `values` = name → `_cell` of
`object.props` restricted to the record's names; `touched = false`.

### 7. `object.read_by_key` and `edge.read_by_key`

#### 7.1 `object.read_by_key`

Input: `{"release":…, "type": NodeType, "key": [cell…]}`.

Planner (`read_object_by_key` → `_read`):
1. R1. Use the SQLSTATE and decode mapping in §5.
2. `record(type)` none → `invalid` `unknown node type`; no primary →
   `unsupported` `node type has no primary key`; `len(key) != len(primary.propertyIds)`
   → `invalid` `key arity`.
3. Lookup admission (`lookup_key_in_transaction`): document, module, record and
   `keyId` must be 1 to 4,096 UTF-8 bytes without NUL, else `invalid`
   `selection`. Key cells must be 1 to 1,024 and each a string, integer,
   decimal or binary cell or a boolean, with no NUL in any text, else `invalid`
   `key_values`; E6 over 1 MiB → `invalid` `resource`.
4. R2. Error → R2 mapping. NULL → `{"kind":"not_found"}`.
5. Value:
```json
{"kind":"found","type":NodeType,"key":[cell…],"identity":Identity,
 "values":[[name,cell]…],"version":"3","catalog_revision":"2"}
```
`key` echoes the input cells; `values` keep the routine's order (not sorted);
`version` and `catalog_revision` from the payload.

Rounds: 2.

#### 7.2 `edge.read_by_key`

Input: `{"release":…, "type": EdgeType, "key": [cell…]}`.

1. R1. Use the SQLSTATE and decode mapping in §5.
2. `association(type)` (R3 record pin, R4 relationship pin; prefetch both with
   R6 in round 2) none → `invalid` `unknown association relationship`.
3. Key must be exactly one string cell, else `invalid` `edge key is one string`.
4. R6 (refusal mapping). NULL → `{"kind":"not_found"}`.
5. Value: `{"kind":"found", …edge projection (§6)}`. R4 for the row's edge type
   is the same read as step 2's.

### 8. `group.apply`

#### 8.1 Input and envelope validation

```json
{"release": {…},
 "documents": [{"document_id": "adoc", "source_text": "<UMF document text>"}],
 "operations": [
   {"operation":"put_object","type":NodeType,"key":[cell…],"values":[[name,cell]…],"expected":Expected},
   {"operation":"put_edge","type":EdgeType,"key":[cell…],"source":NodeRef,"target":NodeRef,"values":[[name,cell]…],"expected":Expected},
   {"operation":"delete_object","type":NodeType,"key":[cell…],"expected":Expected},
   {"operation":"delete_edge","type":EdgeType,"key":[cell…],"expected":Expected}],
 "request_id": "r-1" | null,
 "actor": "alice" | null,
 "now": "2026-12-08T00:00:00Z" | null}
```

`documents` are the original accepted UMF documents the Python host passes to
`apply_group` (`GraphInterface(documents=…)`). `values` keep caller order;
`put_edge` `values` may be `[]`.

Checks in Python order (`apply`):
1. `operations` not an array of 1 to 1,024 items → `invalid` `operations`.
2. Any item that is not exactly one of the four shapes (a NodeType with an
   object operation, an EdgeType with an edge operation, NodeRef endpoints with
   NodeType, cells per §3.1, `Expected` per §3.2 with `version` ≥ 1, value
   names non-empty and unique) → `invalid` `operation shape`.
3. Compute E1 and E2.
4. If `request_id` is not null: it must be 1 to 1,024 UTF-8 bytes without NUL,
   else `invalid` `request id`. Then R5 (§8.6).
5. R1. Use the SQLSTATE and decode mapping in §5.
6. Translation (§8.3), R11, apply (§8.4), outcome (§8.5).

#### 8.2 E1 wire per operation (`_operation_wire`)

```
{"expected": {"state":"any"|"absent"} | {"state":"version","version":"n"},
 "key": [cell…],
 "operation": "<name>",
 "type": [document_id, module_id, record_id | relationship_id],
 "source": [[doc,module,record],[cell…]],      // put_edge only
 "target": [[doc,module,record],[cell…]],      // put_edge only
 "values": [[name,cell]…]}                      // puts only, sorted by name
```

#### 8.3 Translation (`_translate`)

State: `nodes` (slot → node state or *absent*), `edges` (slot → edge state or
*absent*), `group` (engine operations), `plan` (`(index, operation, key, count)`).
Node slot = (NodeType, canonical JSON of the key cells); edge slot = (EdgeType,
key text). A **reference** is stored (`{"identity":…,"state":"stored"}`) or an
alias (`{"alias":A,"state":"alias"}`). Two references are the same if both are
stored with equal `(id, type_id)`, or if they are equal JSON.
`versioned(ref, version, touched)` = the decimal string of `version` when
`touched` is false and `ref` is stored; otherwise absent (no `expectedVersion`).

**node_state(index, NodeType, key)**: if the slot is new, run `_read`
(§7.1 steps 2–4, with `R2`). A refusal from it is re-issued with `index`; an
error outcome is returned as is; found → `{ref: stored(identity), version,
values: name → cell (from §3.3), touched: false}`; not found → *absent*.

For each operation `i` in order:

1. **Object operations.** `record(type)` none → `invalid` `unknown node type`
   [i]; no primary → `unsupported` `node type has no primary key` [i]; key arity
   → `invalid` `key arity` [i]; then node_state. `reference`, `version` from the
   node state (none if absent).
2. **Edge operations.** `association(type)` none → `invalid`
   `unknown association relationship` [i]; key not one string → `invalid`
   `edge key is one string` [i]. If the slot is new: R6 (refusal mapping,
   re-indexed [i]); NULL → *absent*; else edge state (§6), which may refuse
   `authorization_denied` [i]. `reference` = edge state `edge`, `version` = its
   `version`.
3. **Expectations.** `absent` and version present → `key_conflict` [i];
   `version` and none → `not_found` [i]; `version` ≠ live → `version_conflict`
   [i] message `live version <v>`; a delete and none → `not_found` [i].
4. **delete_object.** Count live incident association edges (below). A refusal
   from that is re-indexed [i]; a count > 0 → `has_edges` [i] message
   `<n> association edges`. Append
   `{"operation":"delete_object","target":reference,"expectedVersion"?:versioned(reference, version, touched)}`;
   plan count 1; slot ← *absent*.
   **Live incident count** (`_live_incident`): the set of edge slots in `edges`
   that are present and have `reference` among their endpoints (same-reference
   test); if `reference` is stored, page R7 with node id/type from its identity,
   direction `both`, relationship NULL, limit 1000, 8,388,608 bytes, cursor from
   the last row of the previous page while `more`; add every row slot
   (EdgeType of the row, row `key`) that is **not a key of `edges`** (slots set to
   *absent* earlier in the group count as not live). Count = the set's size.
5. **delete_edge.** Append `delete_edge` on the edge reference
   (`versioned(edge, edgeVersion, touched)`), then `delete_object` on the object
   reference (`versioned(object, objectVersion, touched)`); plan count 2; slot ←
   *absent*.
6. **Puts — values.** `declared` = name → property (object: the record's
   properties; edge: the association's properties).
   - **Key injection, put_object**: for each primary `propertyId` and the key
     cell at the same position: if the property's name is among the given
     names, the given cell must equal the key cell, else `invalid`
     `<name>: key field differs from object key` [i]; otherwise collect
     `[name, key cell]`. Values = collected pairs (primary-key order) followed
     by the given values in caller order.
   - **Key injection, put_edge**: if `keyName` is given, its cell must equal the
     key cell, else `invalid` `key field differs from edge key` [i]; otherwise
     values = `[[keyName, key cell]]` + given values.
   - For each `[name, cell]`: **coercion** (`_declared_kind`): if the declared
     property has `scalarType == "decimal"` and `cardinality == "one"` and the
     cell is an integer cell, it becomes `{"kind":"decimal","text":<same text>}`.
     **Check** (`_value_problem`): undeclared → `undeclared field`; null cell →
     allowed only if `nullability == "nullable"`, else `null not allowed`; when
     `cardinality == "one"` and `scalarType` ∈ {string, integer, decimal,
     boolean, timestamp, date, binary}, the cell kind must be that scalar type
     (decimal also admits integer), else `expected <scalarType>`; other scalar
     types or cardinalities are not checked. A problem → `invalid`
     `<name>: <problem>` [i].
   - `authored` = `[{"name":N,"value":cell}…]` in value order; `new` = name →
     cell; `unset` = declared names not in `new`, sorted.
7. **put_object.** Absent: R3 for the type, no pin → `authorization_denied`
   [i]; append `{"alias":"graph-<i>","operation":"create_object","ownership":{"state":"rootless"},"typeDefinitionPin":pin,"values":authored}`;
   node ← `{ref: alias "graph-<i>", version 1, values: new, touched: true}`.
   Present: append
   `{"operation":"update_object","target":reference,"set":authored,"unset":unset,"expectedVersion"?:versioned(…)}`;
   node ← `{ref, version + (1 if new ≠ old values else 0), values: new, touched: true}`
   (**unchanged put**: equal values keep the version). Plan count 1.
8. **put_edge.** For `source` then `target`: `record(endpoint type)` none →
   `endpoint_violation` `<side> type` [i]; node_state (refusals re-indexed
   [i]); *absent* → `endpoint_violation` `<side> not found` [i]. **Endpoint
   admission**: `(source typeId, target typeId)` must be one of the
   association's `endpoints` pairs, else `endpoint_violation`
   `endpoint pair not admitted` [i].
   - Absent edge: append
     `{"alias":"graph-<i>-record","operation":"create_object","ownership":{"state":"rootless"},"typeDefinitionPin":recordPin,"values":authored}`
     then
     `{"alias":"graph-<i>","operation":"create_edge","orderKey":{"state":"text","text":key},"relationshipDefinitionPin":relationshipPin,"source":src,"target":tgt,"values":[]}`;
     edge state ← aliases, `edgeVersion = objectVersion = version = 1`,
     endpoints, values, `touched: true`.
   - Present edge: append `update_object` on the object (`set` authored, `unset`,
     `versioned(object, objectVersion, touched)`), then
     `{"operation":"update_edge","target":edge,"set":[],"unset":[],"endpointChange"?:{"source":src,"target":tgt},"expectedVersion"?:versioned(edge, edgeVersion, touched)}`,
     with `endpointChange` only when some endpoint is not the same reference.
     `objectVersion += 1` if values changed; `edgeVersion += 1` if an endpoint
     moved; **edge version = objectVersion + edgeVersion − 1**; `touched: true`.
   Plan count 2.
9. After all operations: more than **1,024** engine operations → `invalid`
   `group exceeds 1024 engine operations` (no index).

**After a touch** every later `expectedVersion` on that entity is absent; the
engine's own chaining checks it, and the planner's predicted versions only feed
expectation checks of later operations.

#### 8.4 Group input and apply

1. R11 (demanded). `P1403` → `authorization_denied`.
2. Group input object (E3):
```json
{"assertedOrigin": E2, "catalog": {"selection":"current"},
 "interfaceVersion": "truss-group-input/0.1.0",
 "layoutProfile": P, "mutationProfile": P, "valueProfile": P,
 "operations": [engine operation…]}
```
   with the three profiles from R11. Request (E4) with
   `authorizedScopeIdentity` from R11 when `request_id` is given.
3. Pre-native checks (`apply_group`), in order:
   - Owned profile = `mutationProfile` equal to
     `{"identity":"truss-owned-scalar-graph","version":"0.1","sha256":"5f5badaa3b0beb01fef08d48883395eabc8499155d4c31f7ef802e63d49a6dde"}`.
     More than 1,024 engine operations (owned) or 128 (otherwise), or more than
     1,024 values in one `values`/`set` → unavailable `resource`.
   - Every create/update value must be a container within depth 32 and 4,096
     nodes, sequences and maps at most 1,024 items, leaves null/text/boolean
     cells (a top-level `localTimestamp` is refused) → else unavailable
     `profile`. Origin entries are strings.
   - Documents: 1 to 512 with unique ids, else failed invalid input with
     diagnostic `{"code":"original_documents"}` /
     `{"code":"duplicate_documents"}`.
   - E3 > 1 MiB, E4 > 64 KiB or E5 > 4 MiB → unavailable `resource`.
   These become outcomes through §8.5 (`resource` → `invalid` `resource`;
   `profile` → `catalog_changed` `profile`; invalid input → `invalid` with the
   diagnostic text).
4. If `round + 2 > max_rounds`: `invalid` `resource`. Else R12 (effect).

#### 8.5 Outcome (`_outcome`)

From the decoded group result (§8.7) and `plan`:

- **Success** (`applied` or `replayed`). Walk `plan`; for each entry take the
  next `count` semantic results (their total must equal the result count, else
  `execution_obligation`). Each result's version is `deletionVersion` for
  `deleted`, else `version`. For count 2: put_edge results are `[object, edge]`
  and delete_edge results are `[edge, object]`; the primary is the edge result,
  `record_identity` the object result's identity. Outcome: the common outcome if
  all are equal, else the first of `created`, `deleted`, `changed` present.
  Version = sum of versions − (count − 1). `revision` = the `xid` of the last
  event across all results in plan order, or `""`.
```json
{"kind":"applied","replayed":false,"revision":"8123",
 "results":[{"index":"0","type":NodeType|EdgeType,"key":[cell…],"identity":Identity,
             "version":"1","outcome":"created","record_identity":Identity|null}]}
```
  `replayed` is true for disposition `replayed`.
- **Failed.** Operation failure: `invalid_input` → `invalid`, `key_conflict` →
  `key_conflict`, `expected_version` → `version_conflict`, `not_found` →
  `not_found`, `dependencies` → `has_edges`, `multiplicity` → `multiplicity`;
  `index` = the plan entry containing `operationIndex` (absent if none). A
  failure without `operationIndex` and code `invalid_input` → `invalid` with
  message = the whole native result text. `request_conflict` →
  `request_conflict` (then §8.6 retry). `unauthorized_person` →
  `authorization_denied`. `precondition_failed` → `version_conflict`.
- **Unavailable**: `receipt_expired` → `request_expired`; `observation` →
  `busy`; `resource` → `invalid`; every other reason → `catalog_changed`;
  message = the reason.

#### 8.6 Request id replay and retry

- **Before planning** (step 4 of §8.1): R5. Refusal mapping on error. None →
  continue. `{"outcome":"expired"}` → `request_expired`. Found → **replay**.
- **Replay** (`_replay`): decode `inputBase64` (strict base64, JSON). If its
  `assertedOrigin.entries` member `truss.graph.request` is not exactly
  `{"kind":"string","text":E1}` → `request_conflict`. Frame checks
  (`recover_group_request`): input 1 to 1 MiB, request 1 to 64 KiB, documents 1
  to 4 MiB, input and request numeric-free strict JSON, input `interfaceVersion`
  and request `identity.inputProfile` both `truss-group-input/0.1.0`; failure →
  `invalid` `{"code":"frame_integrity"}`. Then R13 (effect), decoded with
  request present, and §8.5 with a plan of count 1 per object operation and 2
  per edge operation, keys from the input.
- **RequestConflict retry**: when R12 returns failed `request_conflict` and
  `request_id` is given, demand R5 again (a new key, `["original",request_id,
  round]`, so it is a fresh read). If it returns found, replay; none or a
  refusal returns `request_conflict`; native errors use the refusal table
  (`P1403` → `authorization_denied`, `55P03` → `busy`, `22023`/`54000` →
  `invalid`, `0A000` → `unsupported`, other → `error`/`native` with SQLSTATE).
  A malformed result → `error`/`execution_obligation`; an `expired` original
  follows Python's `_replay` and returns `request_expired`.

#### 8.7 Native group result decoding (`_result`)

The R12/R13 cell decodes to at most 18,500,000 bytes of JSON with **no number
tokens** and no duplicate members. Closed shapes:

- `{"outcome":"unavailable","reason":R}` with R ∈ {`profile`, `receipt`,
  `receipt_expired`, `request_not_observed`, `observation`, `resource`}; the
  receipt reasons only when a request is present.
- `{"outcome":"failed","code":"precondition_failed","failures":[{"conditionId","reason","rule"}…]}`
  (non-empty; rule ∈ object_exists, key_absent, property_equals,
  relationship_absent, relationship_count).
- `{"outcome":"failed","code":C,"nativeState":S}` with optional
  `operationIndex` (canonical decimal ≤ 1023) and C→S: `invalid_input` 22023,
  `key_conflict` 23505, `request_conflict` P1001 (request present only),
  `expected_version` P1003, `not_found` P1004, `dependencies` P1005,
  `unauthorized_person` P1403, `multiplicity` P1405; `multiplicity` also
  requires exactly `phase:"final_state"`, `rule` ∈ relationship.{source,target}_{min,max},
  `entity` (`{kind:"new_object",creationOperationIndex,typeId}` or
  `{kind:"object",id,typeId}`, decimal texts, typeId ≥ 1, creation index ≤
  1023) and `relationship` `{documentId,moduleId,relationshipId}`; other codes
  must not carry `phase` or `rule`.
- `{"outcome":"success","disposition":"applied","durability":"pending","semantic","receiptToken","attemptId"}`
  with canonical UUID `attemptId`; `receiptToken` a valid receipt position
  (below) when a request is present, else `null`.
- `{"outcome":"success","disposition":"replayed","durability":"pending"|"committed","semantic","receiptToken","observationBase64","observationSha256"}`
  plus optional canonical UUID `attemptId`; request present; valid receipt
  position; the observation (below) consistent with the token and durability.
- `semantic` = exactly `{interfaceVersion:"truss-group-result/0.1.0",
  executedCatalogRevision, layoutProfile, mutationProfile, results, aliases}`;
  each result `created` (create_object/create_edge, non-empty events),
  `changed` (update_*, non-empty events), `unchanged` (update_*, no events) or
  `deleted` (delete_*, `deletionVersion`, `deleted`, non-empty events); events
  `{sourceEpoch, historyProfile, xid, seq}`; identities `{id, typeId,
  definitionPin, owner:{documentId,moduleId}}`.
- **Receipt position** (`decode_receipt_position`): base64url without padding,
  1 to 16,384 chars, canonical re-encoding; content numeric-free JSON exactly
  `{interfaceVersion:"truss-receipt-position/0.1.0", positionProfile:{identity,
  version, sha256}, installationId, sourceEpoch, receiptStorageRowId,
  writerXid}` with the bounds of `_receipt_position.py`, and the bytes equal to
  `json.dumps(ordered, ensure_ascii=False, separators=(',',':'))` of the members
  **in that declared order** (not sorted).
- **Replay observation** (`_native_receipt_observation`): canonical base64 of
  bytes whose sha256 is `observationSha256`; closed numeric-free object with the
  thirteen text members of `_group_runtime.py`, profile
  `truss-native-create-replay-observation/0.1`, decimal and digest formats and
  ranges as there, `sourceEpoch`, `originalWriterXid`, `receiptStorageId` equal
  to the token's, and `basis` `same_transaction` iff durability `pending` iff
  `observingXid == originalWriterXid`.

Any violation → `error` / `execution_obligation`. These decoders port
`_result`, `_semantic`, `_receipt_position.py` and the numeric-free decoder
(`_acceptance_json.py`) exactly; S3 carries their negative cases.

### 9. `edges.neighborhood`

Input:
```json
{"release":{…},"node":{"type":NodeType,"key":[cell…]},"direction":"both",
 "relationship":EdgeType|null,"limit":"100","continuation":"<token>"|null,
 "maximum_bytes":"8388608"}
```

1. `direction` ∉ {out, in, both}, `limit` not 1..1000 or `maximum_bytes` not
   1..16,777,216 → `invalid` `direction or limit`.
2. Continuation: base64url decode (padding required) to a JSON object with
   exactly `documentId`, `moduleId`, `relationshipId`, `key`, all non-empty
   strings; else `invalid` `continuation`.
3. R1. Use the SQLSTATE and decode mapping in §5.
4. If `relationship` is given: `association` none → `invalid`
   `unknown association relationship`; `relTypeId` = its `relationTypeId`.
5. `_read` of the node (§7.1 steps 2–4). Not found → `{"kind":"not_found"}`;
   refusals and errors as there (not re-indexed).
6. R7 (refusal mapping) with node id/type id from the identity, `direction`,
   `relTypeId` or NULL, the cursor, `limit`, `maximum_bytes`.
7. Edges = §6 projection of each row (R4 per distinct row edge type; prefetch).
   `continuation` = E7 of the last row when `more` and the page is non-empty,
   else `null`.
```json
{"kind":"page","edges":[{"type":EdgeType,"key":[cell],"identity":Identity,"source":NodeRef,
  "target":NodeRef,"values":[[name,cell]…],"version":"2"}…],"continuation":"…"|null}
```

### 10. `history.revisions`

Input:
```json
{"release":{…},"type":NodeType|EdgeType,"key":[cell…]|null,
 "identity":Identity|null,"record_identity":Identity|null,
 "limit":"100","continuation":"7"|null}
```

1. `limit` not 1..1000 or `continuation` < 1 → `invalid`
   `limit or continuation`. Both `key` and `identity` null → `invalid`
   `key or identity required`. `record_identity` only with an EdgeType.
2. R1. Use the SQLSTATE and decode mapping in §5.
3. **Node.** `record` none → `invalid` `unknown node type`. Without identity:
   `_read`; not found → `{"kind":"not_found"}`; refusals/errors as is. Events =
   all retained events of `("object", doc, module, record, id)` (below).
   Revisions: for each event in order whose `operation` ∈ {create, metadata,
   delete}, `_revision`: image = `before` for delete, else `after`;
   `values` = `[name, _cell]` for each image property, name =
   `record.properties` name by `propertyId`, or the decimal `propertyId` text
   when unknown, sorted by name; `actor` = asserted-origin entries in stored
   order without key `truss.graph.request`, values by `_cell`; `database_role`
   = `origin.databaseRole` or `""`; `committed_at` = image `updatedAt` or `""`;
   `version` = `eventVersion`; `revision` = the event's `writerXid`;
   `operation` metadata → `update`; `source`/`target` null.
4. **Edge.** `association` none → `invalid` `unknown association relationship`.
   Without identity: key exact; not one string → `invalid`
   `edge key is one string`; R6 (refusal mapping); NULL → not found;
   `edge_id` = `edgeId`, `object_id` = `object.id`. With identity: `edge_id` =
   `identity.id`, `object_id` = `record_identity.id` or none. Revisions = the
   edge history (§10.2).
5. Sort revisions by version descending (stable); with `continuation` keep
   versions < continuation; take `limit`; `continuation` = the last kept
   version when more remain, else `null`.
```json
{"kind":"page","revisions":[{"version":"5","operation":"update","values":[[name,cell]…],
  "actor":[["actor",{"kind":"string","text":"alice"}]],"database_role":"consumer",
  "committed_at":"2026-12-08T00:00:01.000000Z","revision":"8124",
  "source":NodeRef|null,"target":NodeRef|null}…],"continuation":"5"|null}
```

#### 10.1 Entity events (`_events`)

One R14 call per entity. An unavailable result (§5 R14) ends the operation with
that `history_unavailable` reason; native errors outside the table are
`error`/`native`. Events are sorted by (integer `writerXid`, integer `seq`)
(Weft re-sorts defensively); each event's `content` is parsed as JSON. Different
entities are independent reads; the planner prefetches every entity it knows it
needs in the same round. (Python paged R10; this is deviation D-4.)

#### 10.2 Edge history merge (`_edge_history`)

Inputs: edge type, association, `edge_id` or none, `object_id` or none.
1. Edge events if `edge_id`, else `[]`; object events if `object_id`, else `[]`.
2. **Partner lookups.** If `object_id` is none and edge events exist: take the
   first semantic event (create/metadata/delete) of the edge events; its key is
   its image's `orderKey.text`; R9 with that event's `writerXid`, kind `o`, the
   key (refusal mapping); a result becomes `object_id` and its events are read.
   Symmetrically when `edge_id` is none and object events exist: key from the
   image property whose id is the association key property (`_cell(...).text`),
   R9 kind `e`.
3. Neither stream has events → empty history (`[]`, a `page` with no
   revisions). Exactly one has events → `history_unavailable` reason
   `association pair`.
4. `semantic` = every create/metadata/delete event of both streams tagged `o`
   or `e`, sorted by (writerXid, seq).
5. Walk with state `o`, `e` (images, initially none) and `oVersion`,
   `eVersion` (0). For event *x* at the cursor: set state[side] = image(x),
   version[side] = `eventVersion`, origin = `x.origin`; advance. Then absorb
   following events *y* while `y.writerXid == x.writerXid` and
   `y.operation == x.operation`:
   - for `create` and `delete`: absorb at most one *y*, and only if its side
     differs from *x*'s (the object/edge pair);
   - for `metadata`: absorb every such *y*, either side (all updates of one
     transaction become **one merged update** with the state after the last).
   Absorbing sets state and version for *y*'s side and origin = `y.origin`.
6. If state `o` or `e` is still none, emit nothing for this run. Otherwise emit
   a revision: `version = oVersion + eVersion − 1`; operation create/update/
   delete; `values` from state `o` properties (association property names,
   decimal id fallback), sorted; `actor`, `database_role` from the run's last
   origin; `committed_at` = the larger (string comparison) of the two images'
   `updatedAt` (`""` if missing); `revision` = *x*'s `writerXid`; `source` and
   `target` = node keys of state `e`'s `source` and `target` (`{id, typeId}`).
7. **Node key** (`_node_key`, cached per (typeId, id) for the operation):
   `types()[typeId]` missing → `refused` `authorization_denied` message
   `unreadable endpoint type`; read all events of that object (§10.1, one R14 call);
   key = `[]` without a primary key; else, in the first semantic event's image,
   the `_cell` of each primary `propertyId`, `null` where absent; no semantic
   event → `[]`. `NodeRef` = `{type, key}`.
8. Record `edge_of[(recordType, object_id)] = edge_id` for the feed.

Faithful consequences (tested): a same-transaction create → update → delete of
one edge yields versions 4 (delete), 2 (update), 1 (create); values-only then
endpoints-only updates in one transaction yield one update whose version jumps
by two.

### 11. `feed.read_after`

Input:
```json
{"release":{…},"after":"truss-graph-feed/0.1:812"|null,"limit":"100",
 "document_ids":["adoc"]|null,"maximum_bytes":"8388608"}
```

1. `limit` not 1..1000 → `invalid` `limit or position`.
2. R1. Use the SQLSTATE and decode mapping in §5.
3. Documents = `document_ids` if non-empty, else the sorted distinct
   `documentId`s of the catalog modules.
4. For every module of a selected document, every relationship with
   `associationTypeId`: `association(EdgeType(doc, module, authoredId))`
   (prefetch R3/R4); when not none, `by_record[associationTypeId]` and
   `by_relation[relationshipId]` = (edge type, association). A none association
   is silently not registered (R-9).
5. R8 (feed mapping).
6. For each transaction in order (`changes` = [], `touched` = []):
   for each fact in order: decode `eventBase64` (strict) as JSON; skip unless
   `operation` ∈ {create, metadata, delete};
   - `kind == "e"` and `typeId` ∈ `by_relation`: **touch** (edge type, key =
     image `orderKey.text`, side `edge`, id); a non-association edge fact is
     skipped.
   - `kind == "o"` and `typeId` ∈ `by_record`: touch (key = association key
     property `_cell(...).text`, side `object`, id).
   - `kind == "o"` and `typeId` is an `associationTypeId` of a selected
     relationship that was not registered: skip (R-9).
   - otherwise `types()[typeId]` (skip if absent): a **node change**
     `{type, key: [_cell of each primary propertyId or null], id: fact.id,
     operation, version: fact.version, values: [[name or decimal id, _cell]]
     sorted by name, actor, database_role, at: fact.at, source: null, target: null}`.
   **Touch**: search `touched` from the end for an entry with the same edge type
   and key; if found and its side id is unset or equal, set it and stop; if it
   holds a different id, append a new entry; if none is found, append.
7. Then for each touched entry in order: the edge history (§10.2) for (edge
   type, edge id, object id), cached by that triple for the whole page, with one
   node-key cache for the page. If it is not a list: a refusal or error is
   returned as is; `history_unavailable` reason `authorization` →
   `authorization_denied`, any other reason → `invalid`, message
   `history_unavailable:<reason>`. For each revision whose `revision` equals the
   transaction's `writerXid`, append an **edge change**
   `{type: edge type, key: [string key], id: edge id (or edge_of of the object,
   or ""), operation, version, values, actor, database_role, at: committed_at,
   source, target}`.
8. Value:
```json
{"kind":"page","next":"truss-graph-feed/0.1:815",
 "transactions":[{"position":"truss-graph-feed/0.1:813","changes":[change…]}…]}
```

### 12. Weft/Truss split

| Concern | Owner |
|---|---|
| Exact cell model, admission, equality, integer→decimal coercion, readable projection | Weft (§3, §6) |
| E1–E8 encodings, base64/base64url, sha256, canonical JSON | Weft |
| Reader-catalog interpretation (`record`, `types`, `association`) | Weft |
| Statement text, parameters, NULL inlining, result casts | Weft |
| Planning, read cache, rounds, effects, retries | Weft |
| Decoding of every routine payload, the group result, receipt position, replay observation, history events, feed facts | Weft |
| Outcome JSON | Weft |
| Release manifest bytes and package integrity (`_verified_release`) | Truss host |
| Accepted UMF documents passed to `group.apply` | Truss host (from the assembly or `GraphInterface(documents=…)`) |
| Typed construction of `input` from Python types (§3.1) | Truss host |
| Executing statements under custody (savepoints, admission, deadlines) | Truss host |
| Typed decoding of the outcome JSON into `GraphObject`, `GraphEdge`, … (strings → `int` for versions and indexes) | Truss host |
| Installed routines, `graph_closure` inspection | Truss |

### 13. `graph.closure.inspect`

Port of Truss `graph_closure.inspect_graph_closure` (ADR-011 D8). It reads the
catalog only: no installed routine is called and nothing is written. Run it with
a connection that can read `truss.catalog_runtime_installation`.

Input (`release` is in the envelope but unused by the statements):
```json
{"release":{…},
 "baseline":{"routines":[{"name":"person_x","arguments":"a text","sha256":"<64 hex>","references":["helper"]}…],
             "implicit":["trigger_fn"…],
             "acl":{"public":["sig"…],"reader":["sig"…],"writer":["sig"…]}},
 "entries":["person_apply_group"…],
 "reader_roles":["role"…],"writer_roles":["role"…],"caller_roles":["role"…]}
```
`baseline` is derived by the host from the packaged release (`_baseline()` in
Python): `routines` has one member per `inventory.routines` row with `arguments`
the identity arguments, `sha256` the lowercase hex SHA-256 of the UTF-8
definition text and `references` the distinct `truss.<name>(` references of the
definition; `implicit` is the sorted set of routine names that the release's
triggers, indexes, constraints, columns, policies and rules name; `acl.<class>`
is the set of routine signatures (`name(type, type)`, as `format_type` prints)
whose `EXECUTE` the release grants to that class (`acl` members may be omitted,
meaning none). `entries` defaults to the seventeen `GRAPH_ENTRY_ROUTINES` of
`graph_closure.py` (`person_graph_entity_events` included); `caller_roles`
defaults to empty. Unknown members, an empty name or role, or a `sha256` that is
not 64 lowercase hex characters are `invalid_request`.

Statements (one round; the first is demanded, the rest prefetched; all text
parameters, no routine of the installation called):

| Key | Read | Parameters |
|---|---|---|
| `["owner"]` | `SELECT owner_oid::text FROM truss.catalog_runtime_installation` | none |
| `["roles"]` | role name and oid (text) of the named roles that exist | JSON array of reader, writer and caller roles |
| `["routines"]` | for every `truss` routine whose name is in the closure: name, identity arguments, signature, SHA-256 of `pg_get_functiondef`, owner, `proconfig`, and `aclexplode(coalesce(proacl, acldefault('f', owner)))` as `[grantee oid, privilege, name, grantable]` | JSON array of the closure's names |
| `["privileges"]` | per existing role: `CREATE` on schema `truss` and the `truss` relations and sequences on which it holds a privilege | JSON array of the roles |

All oids travel as decimal text, so no cell holds a JSON number.

The static closure is Python's `release_closure`: start from every overload of
each entry and implicit name, follow `references` over every overload of the
referenced name. Entries without a baseline routine are reported first. The
checks and message texts are those of `inspect_graph_closure`, in its order:
missing entries, missing roles, then per routine (sorted by name and arguments)
not installed, definition digest, owner, pinned `search_path`
(`search_path=pg_catalog, pg_temp`, quoted or not), `EXECUTE WITH GRANT OPTION`
for a non-owner, PUBLIC holder against the release, other holders against the
reader and writer classes, module roles lacking a release grant; then per role
(in reader, writer, caller order) `CREATE` on the schema and each relation or
sequence privilege.

Output (`ok`):
```json
{"entries":[…],"routines":["name(arguments)"…],"problems":[…],"passed":true}
```

**Fixed body (`truss-host/0.3`).** Truss CONTRACT-016 "Admission" also fixes
what `graph_changes_answer` may use. The input gets one optional member; without it,
the operation is as above:

```json
"fixed_body":{"routine":"graph_changes_answer",
  "digests":[{"signature":"graph_changes(text, text, text)","sha256":"<64 hex>"},
             {"signature":"graph_changes_answer(text, oid)","sha256":"<64 hex>"}],
  "relations":["truss.graph_copy_item","pg_catalog.pg_roles"…],
  "functions":["pg_catalog.pg_current_snapshot()"…],
  "operators":["pg_catalog.=(text, text)"…]}
```

Truss passes the lists and digests, written by hand; Weft compares and has no list
of its own. All five members are required, and `digests` has exactly these two
routines, each once. Relations, functions and operators are schema-qualified.

A `signature` has the form of `baseline.acl`: the name and the argument types only,
as `format_type` prints them, joined with `, `. It is not the `arguments` of
`baseline.routines`, which are identity arguments and include argument names, and
Weft never compares one with the other. Functions and operators use the same form
for their types; a missing left operand is `NONE`.

A copy store qualifies only when both fixed definitions are installed with their
digests. If `entries` names `person_graph_changes` and there is no `fixed_body`, the
report has the problem `person_graph_changes: fixed body not checked`.

- The routine names in `digests` join the names that `["routines"]` reads. That statement
  then computes every definition with `search_path` `pg_catalog, pg_temp`. It does
  so itself: materialized steps, each reading the one before, save the old value,
  set the new one for the transaction, read the definitions and set the old value
  back. An error is undone by the savepoint.
- One more prefetched statement, `["body"]`, takes `routine` and `relations` as
  parameters. It finds every number but 0 after `:relid`, `:funcid`, `:opfuncid`,
  `:aggfnoid`, `:winfnoid`, `:opno`, `:opnos`, `:eqop` and `:sortop` in the text of
  `pg_proc.prosqlbody`, and returns the name of each such relation, function and
  operator, or its number when it has no row. For each `truss` relation in
  `relations` the catalog join requires the recorded installation owner and
  no parent or child in `pg_inherits`, including partitions. A failed match
  keeps the declared name with a null kind. A match returns `relkind`, whether
  row security is on, and the numbers of policies and rules. Other places in
  the tree are covered by the digest.

This check covers reads. Truss installs write triggers on copy tables, and
PostgreSQL does not fire them on `SELECT`. The check does not audit those
triggers or prevent later DDL by an owner or superuser.

These problems are added at the end, in this order and sorted by name:

| Problem | Text |
|---|---|
| A routine of `digests` is missing or has another digest | `<signature>: fixed definition differs` |
| `routine` has no body of this kind, or is not exactly one routine | `<routine>: no fixed body` |
| The body uses something that is not in its list | `<routine>: uses <name>` |
| A `truss` relation of `relations` is missing, has another owner, has a parent or child, is not `relkind` `r`, or has row security, a policy or a rule | `<relation>: not a plain table` |

`entries` keeps its default, because an older Truss release does not have the new
wrappers; Truss passes its own list.

A native error on any statement is the usual `error`/`native` outcome (for
example `42501` when the connection cannot read the installation table). A
payload that is not the expected shape is `execution_obligation`.

### 14. Copy store operations (`truss-host/0.3`)

Truss ADR-013 D1 and Truss CONTRACT-016 "Copy stores" define the meaning,
the routines, the item shapes, the refusals and the duties of the program that
owns the transaction. This section adds only the Weft side.

| Wire `operation` | Weft functions | Statement |
|---|---|---|
| `graph.replace` | `compile_truss_graph_replace_json`, `check_truss_graph_replace_json` | `truss.person_graph_replace` |
| `graph.apply_batch` | `compile_truss_graph_apply_batch_json`, `check_truss_graph_apply_batch_json` | `truss.person_graph_apply_batch` |
| `graph.changes` | `compile_truss_graph_changes_json`, `check_truss_graph_changes_row_json`, `check_truss_graph_changes_json` | `truss.person_graph_changes` |
| `graph.reset_positions` | `compile_truss_graph_reset_positions_json`, `check_truss_graph_reset_positions_json` | `truss.person_graph_reset_positions` |
| `records.read` | `compile_truss_records_read_json`, `check_truss_records_read_json` | Fixed SQL over the copy-store tables (§14.7) |

The following rules apply to the routine calls in §14.1–§14.4.

- `max_rounds` is 1. A program has `setup` (§2.9) and one statement, the call.
  There is no catalog read and no prefetch.
- `obligations` are `text_results`, `transaction_setup` and `checked_savepoint`,
  and for `graph.changes` also `stream_rows` (§14.2). A host refuses a program with
  an obligation that it does not know before it runs anything (Truss CONTRACT-015).
- Types, keys, cells and items have the shape of Truss CONTRACT-016 "One item",
  in both directions, not the shapes of §3.2. Cells are closed as in §3.1.
- Native errors of the call: `P1403` → `refused` /
  `authorization_denied`; `55P03` → `refused` / `busy`, both with
  `detail.message` = the SQLSTATE; any other → `error` / `native` with its
  SQLSTATE and the message `Truss graph replace failed`,
  `Truss graph changes failed`, `Truss graph reset failed` or
  `Truss graph apply batch failed`.
- A refusal that Truss returns as JSON becomes `refused` with its `reason` as
  `code` and its other members, unchanged, as `detail`. So `start_over` has
  `"detail":{"detail":"epoch"}`. An unknown reason, or a shape that Truss does
  not define, is `error` / `execution_obligation`.
- **`checked_savepoint`** replaces `operation_savepoint` in these copy operations
  and in §15. The host opens the savepoint after `setup` and keeps it open through the
  last check. When the outcome is `ok`, it releases the savepoint and then reports
  `ok`. In every other case it rolls back to it and then releases it: any `refused`,
  also one that was a native error, any `error`, and a stop by the caller. A refusal has written
  nothing, so nothing is lost.
- **Cleanup.** The first cause is always what the host reports: the `refused` or
  `error` outcome, the failed release after `ok`, or the error of the caller's own
  function. If the host cannot confirm that the rollback and the release both
  succeeded, it keeps that cause and adds the signal `transaction_unusable`: in an
  outcome the member `"transaction_unusable":true`, next to the caller's own error in
  the form of the platform. The caller must then roll back its transaction.

#### 14.1 `graph.replace`

Input: `{"release":…,"scopes":[…],"options":{"remove":["gamma"],"allowEmpty":false}}`.
`scopes` is the member of that name of Truss's `original_set`. All members are
required.

Weft refuses `invalid_request` for a wrong JSON shape, a repeated or unknown
member (`version` in an item is one), a cell that is not closed, U+0000 in any
string, and options over 1 MiB. It checks nothing that needs the catalog or the
other items; Truss does that.

Weft writes both documents as canonical JSON (§3.4), with lists in the order given:

| Document | Content | Limit | Over it |
|---|---|---|---|
| `original_set` | `{"interfaceVersion":"truss-graph-replace/0.1.0","scopes":[…]}` | 16,777,216 bytes | `refused` / `too_large` |
| `original_options` | `{"allowEmpty":…,"remove":[…]}` | 1,048,576 bytes | `refused` / `invalid_request` |
| The request, before it is parsed (instead of §2.2) | | 37,115,224 bytes | `refused` / `too_large` |

Weft’s `too_large` has `"total":"0"` and three empty lists, and nothing runs. The request limit
is the doubled set, the doubled options, a manifest of 1 MiB in base64, and 64 KiB for
the envelope:

33,554,432 + 2,097,152 + 1,398,104 + 65,536 = 37,115,224 bytes.

Set and options are doubled because a host's JSON can be longer than the canonical
text: Go writes U+2028 and U+2029 in six bytes instead of three, always. A
host writes no whitespace and turns off other optional escapes (Go:
`SetEscapeHTML(false)`).

**From Go.** The same mapping is used backwards for items and refusals. An empty list
is `[]`, never `null`.

| Go (Truss CONTRACT-015) | JSON |
|---|---|
| `Scope` | `name`, `nodes`, `links` |
| `NodeType`, `LinkType` | `[DocumentID, ModuleID, RecordID]`, `[DocumentID, ModuleID, RelationshipID]` |
| `Ref.Key`; `LinkRef.Key` | `key`, the cells in order; `key` with that one cell |
| `Link.Source`, `Link.Target` | `source`, `target`, each with `type` and `key` |
| `Fields` | `values`, one member per field. A repeated name is written twice, and Weft refuses it. |
| `Version` | Not sent; read from `version` |
| `RefusedNode.Fields`, `RefusedLink.Fields` | `fields` |
| `String`, `Integer`, `Decimal`, `Timestamp` | `{"kind":"string","text":…}`, and so on with `integer`, `decimal`, `timestamp`. The text is passed unchanged |
| `Bool`, `Null` | `{"kind":"boolean","value":true}`, `{"kind":"null"}` |
| `List` | `{"kind":"sequence","items":[…]}` |
| `Map` | `{"kind":"map","entries":[{"key":…,"value":…}]}`, in the order given |

A `Value` that was never set is not `Null`; it is written `{}`, and Weft refuses it. A
received cell of another kind of §3.1 is kept as it is. Weft passes authored key
spellings through. Truss keeps the first stored spelling of a key, including when
its current copy row is a delete, and uses that spelling in items and link ends.
Go's encoder replaces invalid
UTF-8 without an error, so the host refuses such a string before it encodes.

Call, an effect (§2.5):

```sql
SELECT pg_catalog.encode(truss.person_graph_replace(pg_catalog.decode($1::pg_catalog.text,'base64'),pg_catalog.decode($2::pg_catalog.text,'base64'),$3::pg_catalog.text,$4::pg_catalog.text),'base64')
```

Params `[base64(original_set), base64(original_options), rel, dig]`. `state` does
not repeat the input, so the program holds the set once.

The result is decoded as in §2.4. `replaced` gives the value
`{"kind":"replaced","created":D,"changed":D,"deleted":D,"unchanged":D}`.
`refused` has one of the reasons `too_large`, `busy`, `second_replace`,
`invalid`, `duplicate`, `wrong_scope`, `empty`, `unlisted_scope`, `missing_end`,
`multiplicity`. The detail preserves Truss’s `total`, `scopes`, `nodes` and
`links`. Truss gives the number of entries before truncation as a canonical
decimal string and lists at most 100 entries across the three lists. The cap
fills scopes first, then nodes, then links. Each list follows the set’s order,
with stored scopes ordered by name in byte order. Each scope name and each
type and key counts once. For `invalid`, each listed node and link also has the
first five field names at most, in byte order. A native busy error has
`detail.message` instead.

Truss bounds the refusal to fit the 48 MiB results limit in §2.2. If a host
supplies larger results, `check` returns `error` / `execution_obligation`
with the message `Result too large`.

#### 14.2 `graph.changes`

Input: `{"release":…,"after":S|null}`. `null` asks for a full copy; a host whose API
uses an empty string for that sends `null`. A string that has U+0000 or is longer
than 1,024 bytes cannot be a position: compile answers `refused` / `start_over` with
the detail `malformed`. Any other string goes to Truss as it is.

Call:

```sql
SELECT c.answer FROM truss.person_graph_changes($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text) WITH ORDINALITY AS c(answer,n) ORDER BY c.n
```

`WITH ORDINALITY` numbers the rows as the routine returns them, so the order is asked
for and not assumed. PostgreSQL knows that they arrive in that order and does not sort.

Params `[after, rel, dig]`; for `null` the first argument is
`NULL::pg_catalog.text` and the others are `$1` and `$2`. This is the one
statement that returns any number of rows, and its cell is plain text, not
base64. The connection's `client_encoding` must be `UTF8`, which the host's
driver sets.

**`stream_rows`** means:

1. Each execution starts with the state `null` and keeps its state to itself. A retry
   starts again at compile. It gets a program with the same digest, so Weft cannot
   detect a state left over from an earlier execution.
2. Run the statement once and read its rows as they arrive. Hold only the current
   row. Check the column count as for any statement.
3. Give each row, in order, to the row check with the state that it returned last.
   If it returns `state` and `items`, hand on the items, then read the next row. If it
   returns an `outcome`, that is the first cause: hand on nothing more, and close or
   cancel the query and drain it.
4. Read until the driver reports that the statement has completed or failed. The row
   with the position is not the end: an error can still follow it. Only when the driver
   has confirmed the end, and no row check has failed, call the final check. Only its
   `ok`, followed by the release of the savepoint, makes the items valid and gives the position. Until then they are provisional, and the host says so
   to its caller.

If the caller's function fails or the caller cancels, the host also closes or cancels
the query and drains it, and calls no further check. In each of these cases it starts
the cleanup of §14 only after the driver has confirmed that the query has finished;
without that confirmation the cleanup is not confirmed either.

**Row check**

`check_truss_graph_changes_row_json(program, state, row)`; through `call_json` the
input is `{"program":…,"state":…,"row":[cell]}`. It is a third function of the
operation, next to the pair that a host derives from the name: every exposure has it,
and `call_json` accepts its name. It returns either
`{"state":{…},"items":[…]}` or `{"outcome":"error","class":"execution_obligation","message":…}`,
never `ok` or `refused`. Limits: 2 MiB for the cell, 16 KiB for the state, and 8 MiB
for the whole input as JSON, where a cell can take twice its size. The largest cell that
Truss sends is one item of 1 MiB with its envelope.

| Row | Accepted when | Result |
|---|---|---|
| `{"part":D,"items":[…]}` | `part` is one more than the parts so far; there is at least one item; each is one of Truss's four items; no delete when `after` is `null` | The items, unchanged and in order |
| `{"position":S,"parts":D,"items":D}` | `position` has 1 to 1,024 bytes; both totals equal what was counted | No items; the answer is complete |
| `{"outcome":"refused","reason":…}` | It is the first row, and the reason is `authorization_denied`, `not_ready` or `start_over` with one of Truss's three details | No items; the refusal is kept for the final check |

Everything else is the error above, including any row after one of the last two
kinds. Weft does not check that a key comes only once, because that would need a
list of all keys; Truss's one `SELECT` guarantees it.

**State.** A JSON object of constant size that the host passes on unchanged. It
has `schema` (`"truss-graph-stream/0.1"`), the digest of the program, the number
of parts and items, the end if one was seen (position or refusal), and its own
`digest`, computed like a program's. A changed state, or one from another
program, is `error` / `execution_obligation`.

**Final check**

`check_truss_graph_changes_json(program, results)`. The results are §2.6's, except
that the one entry has the state in place of rows:

```json
{"statements":[{"stream":{…last state, or null…}}]}
```

| Entry | Outcome |
|---|---|
| `stream` with a position | `ok`, value `{"kind":"changes","position":S,"parts":D,"items":D}` |
| `stream` with a refusal | `refused` |
| `stream` without an end, or `null` | `error` / `execution_obligation`, message `Answer ended before its last row` |
| `error` | The common rules above, or §2.7 for a lost connection, a cancel or a deadline. It wins over any state, also when the position was already seen |

#### 14.3 `graph.reset_positions`

Input: `{"release":…}`. Call, an effect:

```sql
SELECT pg_catalog.encode(truss.person_graph_reset_positions($1::pg_catalog.text,$2::pg_catalog.text),'base64')
```

Params `[rel, dig]`. The result `{"outcome":"reset"}` gives the value
`{"kind":"reset"}`. The reset counts only once the caller's transaction has
committed.

#### 14.4 `graph.apply_batch`

Input has exactly `release`, `putNodes`, `putLinks`, `deleteNodes` and
`deleteLinks`. All four arrays are required and at least one contains an entry.
Puts use the node and link shapes in §14.1. Deletes use only `type` and `key`.
Weft checks the closed shapes and exact cells, rejects duplicate JSON members,
bare numbers and U+0000, and preserves list order and authored cell text.
Truss checks catalog validity and the final graph.

Weft constructs canonical JSON from the four arrays and
`"interfaceVersion":"truss-graph-apply-batch/0.1.0"`. It returns `too_large`
above 2,048 entries or 2,097,152 UTF-8 bytes of canonical batch JSON. The
request envelope also returns `too_large` before parsing above 5,657,944 bytes
(twice the batch limit, a base64-encoded 1 MiB manifest and 64 KiB for the
envelope, as in §14.1). For these compile refusals the detail is
`{"diagnostics":[],"truncated":false}`. Invalid input shape is `invalid_request`.

The program holds the batch once, in the call's parameters
`[base64(original_batch), rel, dig]`.

```sql
SELECT pg_catalog.encode(truss.person_graph_apply_batch(pg_catalog.decode($1::pg_catalog.text,'base64'),$2::pg_catalog.text,$3::pg_catalog.text),'base64')
```

The decoded result is at most 64 KiB. An `applied` result gives
`{"kind":"applied","created":D,"changed":D,"deleted":D,"unchanged":D}` with
canonical nonnegative decimal counts. The caller owns commit.

Truss's JSON refusal reasons are `too_large`, `busy`, `second_write`,
`invalid`, `duplicate`, `missing_end`, `has_edges`, `multiplicity` and
`work_limit`. Weft preserves `diagnostics` and the boolean `truncated` in
`detail`. Diagnostics list at most 100 entries in request array and index
order. Each entry names its `array` and numeric zero-based `index`.
`invalid` and `missing_end` carry up to five field names in byte order.
`multiplicity` carries `side` (`source` or `target`) and the qualified
`relationship` triple. Truss can omit field lists or relationship names
when truncating the response.

#### 14.5 Transcripts

`<…>` stands for text that is left out; `REL` is the `release` object, `rel` and
`dig` its id and digest, `SETUP` is the `setup` member of §2.9, and each program also
has `state` and `digest`. Types and keys are those of the example catalog in Truss CONTRACT-016.

**Replace.** Request and program:

```json
{"protocol":"truss-host/0.3","operation":"graph.replace","input":{"release":REL,
 "scopes":[{"name":"alpha","links":[],"nodes":[{"type":["docs","docs","Document"],
   "key":[{"kind":"string","text":"alpha"},{"kind":"string","text":"a.md"}],
   "values":{"title":{"kind":"string","text":"A"}}}]}],
 "options":{"remove":[],"allowEmpty":false}}}
```
```json
{"program":{"protocol":"truss-host/0.3","operation":"graph.replace","round":1,"max_rounds":1,
 "setup":SETUP,"statements":[
  {"sql":"SELECT pg_catalog.encode(truss.person_graph_replace(<…>),'base64')",
   "params":[{"family":"text","value":"<base64 set>"},{"family":"text","value":"<base64 options>"},
             {"family":"text","value":"rel"},{"family":"text","value":"dig"}],"columns":1}],
 "obligations":["text_results","transaction_setup","checked_savepoint"]}}
```

Results and outcome, then the same for a store that also has the scope `beta`:

```json
{"statements":[{"rows":[["<base64 of {\"outcome\":\"replaced\",\"created\":\"1\",<…>}>"]]}]}
{"outcome":"ok","value":{"kind":"replaced","created":"1","changed":"0","deleted":"0","unchanged":"0"}}
```
```json
{"statements":[{"rows":[["<base64 of {\"outcome\":\"refused\",\"reason\":\"unlisted_scope\",<…>}>"]]}]}
{"outcome":"refused","code":"unlisted_scope","detail":{"total":"1","scopes":["beta"],"nodes":[],"links":[]}}
```

**Changes, full copy.** The second item is larger than 256 KiB and is alone in
its part. Request and program:

```json
{"protocol":"truss-host/0.3","operation":"graph.changes","input":{"release":REL,"after":null}}
```
```json
{"program":{"protocol":"truss-host/0.3","operation":"graph.changes","round":1,"max_rounds":1,
 "setup":SETUP,"statements":[
  {"sql":"SELECT c.answer FROM truss.person_graph_changes(NULL::pg_catalog.text,$1::pg_catalog.text,$2::pg_catalog.text) WITH ORDINALITY AS c(answer,n) ORDER BY c.n",
   "params":[{"family":"text","value":"rel"},{"family":"text","value":"dig"}],"columns":1}],
 "obligations":["text_results","transaction_setup","checked_savepoint","stream_rows"]}}
```

Row checks, as state and row → answer:

```text
null, ["{\"part\":\"1\",\"items\":[{\"node\":<a.md>}]}"]             → {"state":S1,"items":[{"node":<a.md>}]}
S1,   ["{\"part\":\"2\",\"items\":[{\"node\":<b.md, 300,000 bytes>}]}"] → {"state":S2,"items":[{"node":<b.md>}]}
S2,   ["{\"position\":\"P\",\"parts\":\"2\",\"items\":\"2\"}"]         → {"state":S3,"items":[]}
```

Final check:

```json
{"statements":[{"stream":S3}]}
{"outcome":"ok","value":{"kind":"changes","position":"P","parts":"2","items":"2"}}
```

**Changes, cut off.** The rows end after part 2 without an error from the driver.
The host has handed on two items, and its caller must discard them:

```json
{"statements":[{"stream":S2}]}
{"outcome":"error","class":"execution_obligation","message":"Answer ended before its last row"}
```

If the driver reports the lost connection, the entry is
`{"error":{"class":"transport_lost"}}` and the outcome is `error` / `transport_lost`.

**Changes, start over.** One row
`{"outcome":"refused","reason":"start_over","detail":"epoch"}` gives no items, and
the final check returns:

```json
{"outcome":"refused","code":"start_over","detail":{"detail":"epoch"}}
```

**Reset.** Request, program, results and outcome:

```json
{"protocol":"truss-host/0.3","operation":"graph.reset_positions","input":{"release":REL}}
```
```json
{"program":{"protocol":"truss-host/0.3","operation":"graph.reset_positions","round":1,"max_rounds":1,
 "setup":SETUP,"statements":[
  {"sql":"SELECT pg_catalog.encode(truss.person_graph_reset_positions($1::pg_catalog.text,$2::pg_catalog.text),'base64')",
   "params":[{"family":"text","value":"rel"},{"family":"text","value":"dig"}],"columns":1}],
 "obligations":["text_results","transaction_setup","checked_savepoint"]}}
```
```json
{"statements":[{"rows":[["<base64 of {\"outcome\":\"reset\"}>"]]}]}
{"outcome":"ok","value":{"kind":"reset"}}
```

**An older host.** Any copy-store operation requested with `truss-host/0.2`:

```json
{"outcome":"refused","code":"unsupported_protocol","detail":{"message":"Unsupported truss-host protocol"}}
```

#### 14.6 Not covered

- For 16 MiB sets, measured WebAssembly linear memory ranged from about
  180 to 422 MiB at compile. The large-value fixture used about 216 MiB at
  check with a stand-in success response. At compile, 32,406 nodes with 20
  null fields used 422 MiB and 65,149 links used 317 MiB. Many small items
  use more memory because Weft holds the set as a JSON tree. The Go host
  will use a 512 MiB limit. The host budgets for its graph and PostgreSQL
  separately.
- `tests/truss-host/pg18-copy.py` uses stand-in routines on PostgreSQL 18. It checks
  pinned deparsing and restoration of `search_path` within one statement, an ordered
  Function Scan without a Sort, release setup without assigning a transaction ID,
  and savepoint cleanup after a rejected row in an active stream.

#### 14.7 `records.read` (experimental, PostgreSQL 18)

Read one page of live stored records for the copy-store bulk-load audit. The
SQL filters out delete tombstones before paging. Use
`compile_truss_records_read_json` and `check_truss_records_read_json` with
`truss-host/0.3` and the standard release input. The optional `limit` is a
canonical decimal string from `"1"` through `"1024"` and defaults to `"128"`.
Omit `continuation` or pass null to begin. On success, the value contains
`records` and a `continuation`. Pass the returned token unchanged to continue.
A null response token marks the last page. Each program has `max_rounds` 2,
release setup and one demanded SQL statement. The terminal check consumes one
text cell. The obligations are `text_results`, `transaction_setup` and
`operation_savepoint`. The byte budget can shorten a page
before the row limit is reached.

The host holds a single read-only REPEATABLE READ or SERIALIZABLE transaction
for the entire scan and supplies a role with access to the underlying copy-store
tables and full row visibility. A continuation is bound to its originating
transaction and release. Start over on `snapshot_changed`.
`unsupported_profile` means the transaction or row visibility does not meet
the requirements, and `record_too_large` means one record exceeds the page
budget. The SQL cell is bounded to 8 MiB including its envelope.

Records advance in copy-item primary-key order by kind under the C collation,
integer type ID and binary key SHA-256. A record contains `kind`, decimal-string
`typeId`, lowercase-hex `itemKey` and `bucketKey`, stored `props` and `item`
as text, and lowercase-hex `sourceKey` and `targetKey` for links (empty strings
for nodes). Each record must have one matching object and one bucket for that
object's type. Links also require one edge and one live node item per typed
endpoint. Missing or ambiguous companions terminate the page with an execution
obligation error. Run Truss's structural audit for rows without a copy item and
other storage invariants. UMF value and key verification belongs to the audit
check step.

#### 14.8 Stored-record audit (`weft-record-audit/0.1`, experimental)

The check step behind section 14.7 is a pure host-side audit of the pages
`records.read` returned. The Python bridge exposes it as
`prepare_record_audit_json(context, resources)`: `context` is one catalog
context document as JSON text and `resources` are exactly the five engine
resource texts in `ENGINE_RESOURCES` order (`spec/core/schema.json`,
`spec/core/semantic-type-reference.schema.json`,
`spec/core/extension-package.schema.json`,
`spec/metamodel/generated/core-constraints.json`,
`spec/metamodel/generated/domain-policy.json`). Every resource is digest-checked
against the pinned UMF revision before parsing, so a tree that drifted refuses
as `RECORD_AUDIT_UMF_RESOURCE_MISMATCH` instead of evaluating records against
other resources, and each referenced source document is prepared exactly once.
The prepared audit starts bounded scan sessions with `.scan(policy_json)`; the
session object, not the audit, carries the counts.

Omitting the policy or passing null selects the default full policy that proves
every row. Otherwise the admitted shape is exactly
`{"mode":"sample","every":n}` with `n` an integer from 2 through 1000000;
everything else refuses as `RECORD_AUDIT_OPTION_INVALID` before any row counts.
One-in-one is not admitted because it would pass for full without saying so.

A sample selects rows by the stable digest of their qualified stored identity —
SHA-256 over the UTF-8 bytes of `kind|typeId|itemKey`, rendered lowercase hex —
never by page position or byte boundary: the first eight digest bytes are read
as a big-endian integer and the row is kept when that integer modulo `every` is
zero. The same input therefore yields the same checked identities however the
rows arrive split across pages or however the pages render as bytes. An
identity that fails its gate counts as checked with a data finding; only a
proved identity the sample passed over counts as skipped, and every row is
counted: `scanned = checked + skipped`.

Feed each page of one read to the session exactly once, in order, as the text
`records.read` returned. A malformed envelope, a page above the 1024-record read
bound, or page text above the 8 MiB SQL cell budget refuses operationally as
`RECORD_AUDIT_PAGE_INVALID` and poisons the session: later feeds and the report
refuse as `RECORD_AUDIT_SCAN_POISONED` rather than silently dropping rows, so
data findings never hide an operational failure and an operational refusal never
appears as a finding.

`finish()` renders one bounded, aggregateable report: the token
`weft-record-audit/0.1` in its `audit` member, the admitted policy, the
`scanned`/`checked`/`skipped` counts, `findingsTotal` and `findingsOmitted`,
and at most 32 findings, each naming a `RECORD_AUDIT_*` code, the stable
identity digest where the identity proved, and a detail bounded to 256
characters. Diagnostics never quote stored item or props text. Hosts may combine
per-scan counts and omission totals across reads but must not treat omitted
findings as absent. A clean sample reports as a sample only:
`verifiedFully` stays false unless the policy is full and no finding remains,
so only a full scan claims full verification. It also stays false unless the
session consumed a terminal page — one whose continuation was null — so a scan
that stopped on a continuation token or never took a page cannot claim coverage
of the whole store. The host must feed every page from the first; the check
looks only at the last page it was given.

#### 14.9 Normalized storage facts (`weft-storage-facts/0.1`, experimental)

The structural half of the audit checks storage facts `records.read` cannot
surface: missing or extra companions, duplicate keys, guard hashes,
loader-written metadata columns, count closures and the whole-load count cross-check
against the load receipt. A backend adapter owns the physical projection — it reads
its own copy-store tables and renders exactly one `weft-storage-facts/0.1`
document; the checker owns only the fact schema and the invariants above it, so it
runs unchanged on any conforming backend. The Python bridge exposes it as one
pure function, `check_storage_facts(facts_json)`, with no session, no SQL and no
I/O. Structural checks always run in full independently of any item sample and are
not affected by the sampling policy admitted in section 14.8.

The document carries exactly these members:

- `facts`: the token `weft-storage-facts/0.1`.
- `receipt`: `{"state":"absent"}` when no load receipt exists, or
  `{"state":"present","recordCount":d}` where `d` is the exact canonical decimal
  carrier of the receipt's item count. Absence is an explicit coverage statement,
  never collapsed into presence.
- `counts`: the seven row-count carriers, each an exact canonical decimal string:
  `objects`, `items`, `nodes`, `links`, `buckets`, `guards`, `edges`.
- `companions`: an array enumerating each of the ten closed relations exactly
  once — `item_without_object`, `object_without_item`, `object_without_bucket`,
  `bucket_without_object`, `bucket_without_guard`, `guard_without_bucket`,
  `edge_source_missing`, `edge_target_missing`, `link_item_without_edge`,
  `edge_without_link_item` — as `{"relation":r,"rows":d}` and optionally
  `"examples":[h,...]`: at most eight identity digests the adapter chose for
  affected rows, never stored payloads. Every digest is lowercase hexadecimal,
  nonempty, of even length and at most 64 characters; a group names at most as
  many examples as it has rows, and more examples than rows report one clear
  finding rather than one per example. Coverage is explicit: every relation is
  enumerated, including with zero rows.
- `duplicates`: `{"bucketKeys":d,"itemKeys":d}` duplicate key-group counts.
- `guards`: `{"hashMismatched":d}` guard rows whose stored digest disagrees with
  their bucket's digest.
- `metadata`: `{"objectColumns":d,"itemColumns":d,"keySpellings":d,
  "edgeEndTypes":d}` counts of loader-written column, key-spelling and endpoint
  type anomalies.

Every decimal is canonical: `"0"` or digits without a leading zero, within the
`u64` bound. The whole document is bounded to 8 MiB of text and refuses as
`STORAGE_FACT_INPUT_INVALID` before parsing when above it. Anything outside the
closed shape refuses as `STORAGE_FACT_INPUT_INVALID`; nothing malformed is
partially checked.

The report carries the token `weft-storage-facts/0.1` in its `audit` member,
`receiptCoverage` (`"complete"` when a receipt proved the load, `"absent"`
otherwise), `findingsTotal`, `findingsOmitted` and at most 32 findings in fixed
canonical order — companion groups first, then duplicate groups, guard hashes,
metadata counters, count bounds, closure identities and the receipt cross-check —
each naming a `STORAGE_FACT_*` code (`ORPHAN`, `DUPLICATE`, `GUARD_HASH`,
`METADATA`, `COUNT_MISMATCH`, `RECEIPT_MISMATCH`), the adapter-chosen identity
digest where a companion group named examples, and a detail bounded to 256
characters quoting only counts and digests, never stored values.

`verified` is true only when no finding remains anywhere and a receipt proved the
whole-load count; an absent receipt reports as absent coverage rather than as a
failure or a silent pass. Hosts combine per-backend reports by summing
`findingsTotal`/`findingsOmitted` and must not treat omitted findings as absent.

### 16. Browser copy (experimental, PGlite 0.5.10)

A dedicated local database holds one read-only replica. The page owns storage,
transactions, cancellation and transport. Only sync writes. There is no Truss
installation, release setup, grant data or local authorization decision.

WASM exposes one local pair, `compile_truss_copy_json(request)` and
`check_truss_copy_json(program, results)`. Build `weft-wasm` with
`--features copy-only` to export just this pair. All arguments and returns
are JSON text. An example request follows.

```json
{"protocol":"weft-copy/0.1","operation":"copy.position","input":{}}
```

Compile returns `{"program":…}` with protocol, operation, table `format`
(`"2"`), statements and digest as in §2. One round. Execute in order, bind each
parameter as text and check column counts (one for `copy.finish`, zero for
other writes). Give check the unchanged program and §2.6 results as text
rows, including empty rows arrays for zero-column statements. Stop on SQL
failure. Only `{"outcome":"ok","value":…}` succeeds. Invalid requests are
refused. Changed programs and bad results are execution errors.

| Operation | Input | Success value |
|---|---|---|
| `copy.schema` | `{}` | null. Create nodes, links and singleton position with format and nullable position if absent |
| `copy.position` | `{}` | Held position string or null. Another format gives refusal `format_mismatch` |
| `copy.clear` | `{}` | null. Delete all links and nodes for a full answer |
| `copy.apply` | `{"items":[…]}` | null. Replace or delete by type and key for any nonempty batch of items in the order received, at most 8 MiB as a request, each type and key once |
| `copy.finish` | `{"position":"…"}` | null. Store the final position |
| `copy.node` | `{"type":[…],"key":[…]}` | The inner node object or null |
| `copy.list` | `{"type":[…],"limit":n}` with optional `"after":[key cells]` | Array of up to n inner nodes of that type, strictly after the key |
| `copy.neighborhood` | Same address plus `"direction":"out"`, `"in"` or `"both"` | Array of incident link objects with both addresses, across scopes, self-loop once, unspecified order |

`copy.list` takes an integer limit from 1 through 1,000. Omit `after` for
the first page. Pass the last node's key unchanged for the next page.
The key need not still exist. An empty array means there are no more nodes.
For one consistent view, read all pages in the same transaction.

The order is byte order of PostgreSQL's JSONB text for the entire key array
under the C collation. This fixed total order may differ from the order users
expect for display. Format 2 adds an index on the first 128 characters of type
and 384 of key so very long addresses fit. The query checks the complete
type and compares full keys within each prefix in both filtering and sorting.
Recreate format 1 copies as described below.

Use the first spelling supplied by the server everywhere, including lookups.
Compare complete type and ordered key as JSON, preserving cell text. Links
have no foreign keys. Either end may arrive later. Unknown deletes succeed.
The server supplies each identity at most once per answer. `copy.apply`
refuses repeated type and key pairs in one batch, including deletes.

The copy's name comes from the stable workspace id. Only one PGlite instance
may have the store open, for reads too. Use PGliteWorker, which shares one
instance between tabs, or hold an exclusive Web Lock from open to close.
In addition only one sync runs at a time.

On open run `copy.schema` and `copy.position` before exposing reads. If opening
the store, `copy.schema` or `copy.position` fails in any way, or gives
`format_mismatch`, close the database in every tab, delete its storage, create
it again and ask for a full answer. If it cannot be deleted because another
tab has it open, say so or use a new name. The page must never drop single
tables.

In one page-owned transaction read position again and request changes after
that position. For a full request (null), clear first, even for an empty
graph. Apply the items exactly once in order. The server sends the position
and the number of items as the last message, and only after `Changes` has
returned without an error. The page counts the items that it applied. It calls
`copy.finish` only when that message has come and the numbers are equal. A
connection that ends without it is a failure. Commit after `copy.finish`.
On any failure, refusal, interruption or timeout roll back the whole sync.
On `start_over` retry with a full request.

The page restarts a timer at each message. When it runs out, the page aborts
the request and makes the transaction callback throw. PGlite then rolls back.
Waiting reads run after that. Reads that belong together run in one PGlite
transaction.

## Implementation slice plan (Weft 0.4.59)

Module: `crates/weft-runtime/src/truss_graph/`, with `truss_host.rs` keeping
the public dispatch (`OPERATIONS`, `call_json`). Add `base64 = "=0.22.1"` to
`weft-runtime` (already a `weft-core` and `weft-model` dependency). Reuse
`weft_core::mutation::canonical`, `weft_core::json::sha256` and
`weft_model::json::checked_json_bounded`.

| Slice | Files | Content | Unit tests |
|---|---|---|---|
| **S1 protocol driver** | `truss_graph/program.rs` | `truss-host/0.2` envelope, per-operation bounds, seal/verify with `state`, round/`max_rounds`, results prefix-plus-error validation, read cache, demand/prefetch assembly, effects, native error recording, statement builder (`$n`, NULL inlining, base64 in/out) | tampered `state` → `execution_obligation`; round increments and budget exceeded; partial results; error not last; extra results; rows ≠ 1; non-text cell; effect never re-issued; native error recorded and not terminal; transport classes terminal; 0.1 envelope refused for graph ops; `installation.inspect` unchanged under 0.1 and 0.2 |
| **S2 values and encodings** | `values.rs`, `encodings.rs` | §3.1 admission, §3.3 decoders, E1–E8, coercion, `_value_problem` | golden vectors produced by the Python implementation (non-ASCII and astral names, booleans, null, sequence, map, localTimestamp; E1, E3, E4, E5, E7); coercion table; value-problem table; strict base64/base64url negatives |
| **S3 native decoders** | `native.rs`, `catalog.rs`, `group_result.rs` | R1–R13 payload decoders, `record`/`types`/`association`, §8.7 with receipt position and observation, history page sha256 check, numeric-free strict JSON | one fixture per routine captured from a native run; every rejection branch of §8.7; position canonicality; observation correspondence |
| **S4 key reads** | `object_read.rs`, `edge_read.rs` | §7 | scripted round transcripts: found, not found, each error-mapping row, R1 P1403 → `authorization_denied`, R1 55P03 → `busy`, other R1 native SQLSTATE preserved, association none, R3/R4 native error mapping, malformed pin payload → `execution_obligation`; NULL pin → no association |
| **S5 neighborhood** | `neighborhood.rs` | §9 | validation order, continuation round trip and refusal, not-found node, page with `more`, missing pin → `execution_obligation` |
| **S6 apply** | `apply/translate.rs`, `apply/outcome.rs`, `apply/replay.rs` | §8 | table-driven: every refusal and its index/message, precedence when several apply; key injection and mismatch; versioned vs absent expectations after a touch; edge version arithmetic; unchanged put; 1,024 engine operations; 128 for a non-owned profile; `has_edges` counting same-group adds and deletes and paging R7; endpoint admission; E3 bytes for a mixed group; replay digest match/mismatch; expired; frame integrity; RequestConflict retry found/none; `round + 2` guard; outcome mapping incl. revision and record identity |
| **S7 history** | `history.rs` | §10 | node revisions; edge merge cases (create pair, merged updates, same-transaction create/update/delete = 4/2/1, values-then-endpoints and endpoints-then-values), partner both directions, empty history, `association pair`, node-key resolution and cache, unreadable endpoint type, pagination and continuation; 55P03 → `busy` |
| **S8 feed** | `feed.rs` | §11 | node change shape incl. `null` key members; touch pairing incl. delete-and-recreate of one key in one transaction; association not registered when a pin is SQL NULL; native/malformed pin failure fails the feed page; `edge_of` fallback; history refusal mapping; R8 mapping incl. `55P03` → `catalog_changed` |
| **S10 closure** | `closure.rs` | §13 | closure over references, overloads and implicit names; every problem text and order; missing entries and roles; defaults; native error; malformed payloads; statements syntax-checked against PostgreSQL 18 |
| **S9 bindings and release** | `weft-python/src/lib.rs`, `weft-wasm/src/lib.rs`, `weft-ffi/src/lib.rs`, `weft-ffi/include/weft.h` | one compile and one check function per pair (sixteen with `installation.inspect`) in Python and wasm; `call_json` names; protocol `truss-host/0.3` | one transcript per operation run through `call_json`, the pyo3 function and the wasm function with identical output; FFI round trip; unknown name |

S1 and S2 come first; S3 depends on S2; S4–S8 depend on S1–S3 and are
independent of each other; S9 last.

### Truss host slice (after umf-weft 0.4.59)

- **T1 host loop** (`host_operations.py`): protocol `truss-host/0.2`; execute
  `$n` statements (psycopg's `%s` paramstyle does not accept `$1`: use
  `psycopg.RawCursor` or `pgconn.exec_params`, R-1); refuse a returned program
  whose `round` is not the previous + 1 or exceeds `max_rounds`; run each round
  under `PsycopgHost` custody (`_run_operation`), not on a bare connection (R-2).
- **T2 `graph.py`** keeps its public dataclasses and `GraphInterface`
  signatures (`documents`, `bun_executable` accepted and ignored). Each method
  builds `input` (§3.1 typed construction, manifest bytes, documents), calls the
  host loop and maps the outcome: `ok` → the dataclass (`version`, `index`,
  `catalog_revision`, `continuation` of history → `int`); `refused` with a graph
  kind → `Ok(GraphRefused(kind, index, detail))`; `history_unavailable` →
  `Ok(HistoryNotAvailable(reason))`; `error`/`native` →
  `Error(ExecutionFailure('execution_obligation', …, sql_state=…))`; other errors
  and envelope refusals → `Error(ExecutionFailure(class, message))`. Removed:
  `_translate`, `_outcome`, `_replay`, `_edge_history`, `_node_key`, `_events`,
  `_cell`, `_declared_kind`, `_value_problem`, `_canonical`, every SQL call.
  Expected size: under 350 lines, mostly dataclasses.
- **Must pass unchanged**: `test_graph_interface_native.py`,
  `test_graph_acceptance_native.py`, `test_graph_closure_native.py` (the routines
  run are a subset of `GRAPH_ENTRY_ROUTINES`), on pgserver PostgreSQL 17.11 per
  the repository's verification rules. Exception:
  `test_concurrent_identical_request_replays_after_interleaved_commit` patches
  `graph._original`, which no longer exists (OQ-4).
- `scripts/check-host-thinness.py` covers `graph.py`.

## Deviations (D)

- **D-1** Only `person_apply_group` is used; Python's
  `person_writer_schema_basis` + `person_apply_group_prepared` route for
  all-create or all-update object groups is not ported (R-7).
- **D-2** Each read is performed once per operation and reused; Python re-reads
  type and relationship pins at every `_association`/`_edge` call.
- **D-3** Reads may be prefetched and then not consulted; only reads marked
  prefetchable in §5 are.
- **D-4** History and feed read each entity with one `person_graph_entity_events`
  call (R14) instead of Python's R10 page loop; `max_rounds` is 8. A refusal
  `54000` for an entity over 65,536 events or 16 MiB is `history_unavailable`
  `resource` where Python paged.
- **D-5** Continuation tokens are decoded strictly (padding required, no
  non-alphabet characters); Python's `urlsafe_b64decode` discards non-alphabet
  characters.
- **D-6** Envelope shape errors are `invalid_request`; Python's typed API made
  them unrepresentable.
- **D-7** Refusals always carry `detail.message`, even when empty; the R1
  failure case that says "no detail" still has `{"message": ""}`.
- **D-8** Requests are parsed at nesting depth 128 but programs at 130, because
  `state.input` adds levels to the program; the program bound is 64 MiB and results 48 MiB.
- **D-9** Decoders require canonical decimal strings for ids; the expected
  version is parsed as an unsigned 128-bit integer.
- **D-10** Python's `_cell` leniency on extra members is mirrored where the
  reference is lenient; carriers the reference validates are validated.
- **D-11** Prefetched statements are only issued after the demanded read of the
  round is satisfied, so round one holds the demanded read alone unless the
  planner demands it first; an effect read is always alone in its round.

- **D-12** `feed.read_after` decodes every fact of the page before it reads any
  entity history, so a malformed later fact is an `execution_obligation` even
  when an earlier entity's history would have been refused; Python interleaves.
- **D-13** `graph.closure.inspect` takes the release baseline (digests,
  references, ACL signatures) from the host instead of the package, compares
  the SHA-256 of each installed definition instead of the text, and lists
  holders and missing-grant roles in ascending oid order where Python iterates
  a set.
- **D-14** When a request id's original is expired on the RequestConflict retry,
  the result is `request_expired`, as Python does (the contract draft said
  otherwise).

## Open Questions (OQ)

- **OQ-1** Wire name for graph writes: `group.apply` as CONTRACT-016 says (this
  contract), or a distinct `graph.apply` until engine operations are admitted
  too?
- **OQ-2** Should Truss add a routine that returns several retained mutation
  groups per call (or should Weft batch R10 in a recursive CTE), to remove the
  one-round-per-version cost of history and feed (R-3)?
- **OQ-3** Should the node-key resolution read only up to the first semantic
  event instead of the whole endpoint history? Same result except when a later
  page would fail.
- **OQ-4** How to keep CONTRACT-016-AC5's interleaved-commit case covered
  natively without monkeypatching: a two-connection race test, or a Truss test
  hook that forces R5 to miss once?
- **OQ-5** Should `max_rounds` exhaustion be `error`/`execution_obligation`
  (this contract, per CONTRACT-015) or a business refusal?
- **OQ-6** Keep or fix the quirks in R-9 (each needs a CONTRACT-016 decision).

## Decisions on the open questions (2026-12-08)

- **OQ-1** The write operation is `graph.apply`, distinct from `group.apply`,
  until engine operations are admitted on the same wire.
- **OQ-2** Truss adds one installed routine, `truss.person_graph_entity_events`,
  that returns every retained event of one entity below the snapshot frontier in
  one bounded call (graph.sql is unreleased, so this is not a migration). History
  and feed use it instead of paging R10 one round per version. This removes R-3's
  quadratic cost and the 65,536-round bound; history and feed `max_rounds` become
  small constants.
- **OQ-3** Moot with OQ-2: the node-key resolution reads the batch once.
- **OQ-4** Replace the monkeypatch with a two-connection race test.
- **OQ-5** `max_rounds` exhaustion is `error` / `execution_obligation`.
- **OQ-6** Keep the R-9 quirks for this port so the existing native tests pass
  unchanged; each is recorded as a CONTRACT-016 known gap for later decision.
- **R-15** `graph.closure.inspect` becomes a Weft pair too (slice S10); the
  Python `graph_closure` keeps only the host call.

Truss T2 test changes (2026-12-08): the interleaved-commit replay test became a
two-connection race (OQ-4), and the closure native test expects
`person_graph_entity_events` instead of `read_history` in the closure (D-4). No
other assertion changed.

## Assumptions (A)

- **A-1** The installed routines are unchanged; their parameter order is as in
  §5 (taken from `graph.py`, `catalog_runtime.py`, `_group_runtime.py`).
- **A-2** R1–R4, R6, R7, R9, R10 and R14 leave no lasting effect when their
  savepoint is released or rolled back, so prefetching and re-issuing them is
  safe. R5 (receipt authorization) and R11 (`FOR SHARE NOWAIT`) are not assumed
  so and are demanded only. A native test in S4–S8 checks no journal, receipt or
  audit row appears from reads.
- **A-3** Results of one round are read in separate statements and snapshots in
  READ COMMITTED, as Python's separate calls were.

## Risks (R)

- **R-1 (blocking)** Truss's Python host passes `$n` SQL with a parameter list
  to psycopg's `cursor.execute`, which only accepts `%s`; `installation.inspect`
  has no parameters, so this is untested. T1 must switch to a cursor that binds
  server-side `$n` parameters.
- **R-2 (blocking)** `host_operations.run_operation` runs on a bare connection,
  outside `PsycopgHost`'s custody (`_FunctionCursor` fresh admission, caller
  transaction identity, statement timeout). Graph writes need that custody
  (CONTRACT-007); T1 must add a Weft-program path to `PsycopgHost`.
- **R-3 (resolved by OQ-2)** History and feed read each entity once (R14), so
  round count is constant. `state` still holds every event of every entity read,
  up to 16 MiB each; feed pages still read every touched edge's and endpoint
  node's full history.
- **R-4** `group.apply` carries up to 4 MiB of documents in `state` through
  every round; feed and history `state` can reach tens of MiB, copied across the
  FFI each round.
- **R-5** E1 and E3 must match Python byte for byte for cross-host replay; key
  order is safe (ASCII keys), escaping matches serde_json, but this needs the S2
  golden vectors. E7 needs Python's `ensure_ascii` escaping, which Weft lacks
  (new small encoder).
- **R-6** Prefetching changes which statements run, not which results are
  consulted; A-2 must hold. Reusing one pin read (D-2) can differ from Python
  under a concurrent catalog change in READ COMMITTED.
- **R-7** Dropping the prepared record route (D-1) may slow large create/update
  groups; outcomes are assumed equal because the native writer owns precedence.
- **R-8 Modules Weft lacks today.** Present: sha256
  (`weft_model::json::sha256`, re-exported as `weft_core::json::sha256`),
  canonical JSON (`weft_core::mutation::canonical`, UTF-16 key order),
  arbitrary-precision numbers and duplicate-member rejection
  (`weft_model::json::checked_json*`), `base64` crate in the workspace. Missing:
  (a) a numeric-free strict JSON decoder (`_acceptance_json`; small: walk and
  reject numbers); (b) the Truss reader-catalog model; (c) the group-result,
  receipt-position and replay-observation decoders; (d) the retained history
  event model (`truss-history-event/0.2.0-proposal`); (e) an ASCII-escaping JSON
  writer for E7; (f) `base64` as a `weft-runtime` dependency. No decimal or
  timestamp arithmetic is needed: coercion relabels the kind, and version
  arithmetic is integer (use checked `i128` and treat overflow as
  `execution_obligation`).
- **R-9 Faithful quirks.** R1 `P1403` is `authorization_denied`, `55P03` is
  `busy`, and other native SQLSTATEs are preserved; unavailable `profile`
  becomes `catalog_changed`; `55P03` is `busy` for reads but
  `catalog_changed` for the feed; R3/R4 map
  `P1403` to `authorization_denied`, `55P03` to `busy`, and preserve other
  native SQLSTATEs; a missing association pin silently omits that relationship
  from a feed page, while a native or malformed pin failure fails the page;
  feed node keys may contain `null`; history names fall back to the property id.
- **R-10** Protocol bump to `truss-host/0.2` must land in Weft and the Python
  host together; other hosts still send 0.1 for `installation.inspect`, which
  stays accepted.
- **R-11** The interleaved-commit replay test cannot pass unchanged (OQ-4).
- **R-12** The program digest is unkeyed: a host could forge `state`. This is
  CONTRACT-019's trust model (the host can run any SQL anyway); it is not an
  authorization boundary.
- **R-13** After the apply effect, the operation still needs up to two rounds
  (original request, recover); the `round + 2` guard reserves them.
- **R-14** Raised byte bounds (8 MiB requests, 64 MiB programs) differ from
  CONTRACT-019's 1 MiB; bindings must accept such strings.
- **R-15** `truss.graph_closure` still composes SQL in Python (ADR-010 drift);
  it is out of scope here.

## Precedence and Compatibility

Truss CONTRACT-015 governs the envelope and CONTRACT-016 the graph semantics;
this contract governs the Weft functions, statements, state and decoding.
CONTRACT-019 continues to govern `installation.inspect`. A program's shape and
`state` are Weft-version-specific; a program is valid only with the Weft that
produced it.

## Error Semantics

| Condition | Outcome |
|---|---|
| Malformed envelope or `input` outside `operations` | `refused` / `invalid_request` |
| Wrong protocol | `refused` / `unsupported_protocol` |
| Digest, operation, round or `max_rounds` mismatch; malformed results | `error` / `execution_obligation` |
| Round budget exceeded | `error` / `execution_obligation` |
| Native error | mapped at its consult site (§5); default CONTRACT-019 |
| Transport lost, cancelled, deadline | `error` with that class |
| Malformed native payload | `error` / `execution_obligation` |
| Graph refusals | `refused` with the CONTRACT-016 kind, `detail.index`, `detail.message` |
| Copy store refusals (§14) | `refused` with Truss's reason; its other members as `detail` |
| Streamed answer without its last row (§14.2) | `error` / `execution_obligation` |
| `setup` fails (§2.9) | The host rolls back to the savepoint of `setup` and reports the error |
| Cleanup not confirmed (§2.9, §14) | The first cause, with `"transaction_unusable":true` |

## Examples

`object.read_by_key`, round 1 program (digest elided):

```json
{"program":{"protocol":"truss-host/0.2","operation":"object.read_by_key","round":1,"max_rounds":2,
 "statements":[{"sql":"SELECT pg_catalog.encode(truss.person_reader_catalog(65536,1048576,$1::pg_catalog.text,$2::pg_catalog.text),'base64')",
   "params":[{"family":"text","value":"truss-catalog-runtime/0.76-candidate"},{"family":"text","value":"<64 hex>"}],"columns":1}],
 "obligations":["text_results","operation_savepoint"],
 "state":{"schema":"truss-graph-state/0.1","pending":["[\"catalog\"]"],"reads":{},"input":{…}},
 "digest":"sha256:…"}}
```

Its check with the catalog returns the round 2 program (one R2 statement).
Checking round 2 with `[[null]]` returns
`{"outcome":"ok","value":{"kind":"not_found"}}`; with a `P1403` error it returns
`{"outcome":"refused","code":"authorization_denied","detail":{"message":"unauthorized"}}`.

`group.apply` refused at its third operation:

```json
{"outcome":"refused","code":"version_conflict","detail":{"index":"2","message":"live version 4"}}
```

### 15. Fresh installation and catalog administration (experimental W4/W5)

Use §1 naming, protocol 0.3 only, §2.8 release, §2.9 setup, READ COMMITTED
and §14 `checked_savepoint`. Install and grant have two rounds. The first
takes locks and checks readiness, the second writes and checks readback.
Each round pairs a command with a scalar SELECT. A command error ends
that round immediately. Grant validation returns an array of indexed errors
(empty when ready), install readiness returns `ready`.
Accept has one round. Keep **one savepoint across both rounds** until the
last checked success. Roll back on any other outcome, including a failed
check. Setup stays outside it and truss.runtime_digest lasts to transaction
end. Only here, a statement with columns 0 and empty params may contain
multiple commands. Send unchanged via simple query on the same connection,
consume every result, require no rows and report `{"rows":[]}`. A row is
an execution obligation failure. Each SELECT returns one text cell.

§2 errors apply. Wrong version gives unsupported_protocol, mismatched
operation unknown_operation, malformed fields or bounds invalid_request,
bad bundle content invalid_input, lock contention busy and missing authority
unauthorized. Results remain pending commit. The trusted host verifies
the embedded runtime tree and profile pins at packaging, chooses names,
creates logins and module permission roles and manages memberships.
The browser binding omits these pairs unless built with the truss-admin
feature. The Go host uses the full C ABI. Only install receives SQL.
Never source release files from a bundle.

The manifest covers UTF-8 installation.json with exactly these members.

| Member | Meaning |
|---|---|
| interfaceVersion | truss-installation/1 |
| units | Ordered array of `{"file":"layout.sql","startAt":null}` etc. String startAt retains the first matching marker and everything after it |
| settings | Exact catalog_preparation._configuration() object |
| relations | Original _STRUCTURE["relations"] query |
| registrar, administrator | Arrays of unqualified signatures like catalog_report(int), including the CURRENT_USER subset in both |
| reader, writer, allWriters, closedWriter | Same syntax for both requested roles, requested writers only, all module_access writers and the partial write routines to revoke respectively |

**installation.install** (8 MiB) takes release, files, owner_role,
registrar_role and key_reuse (allow or forbid). Files maps basenames to
original text of installation.json, its SQL units and both person entrypoint
JSON files. Weft verifies the hashes and emits the recipe. The host gives
install its own transaction. SQL pins search_path, TimeZone (UTC), DateStyle
(ISO, MDY) and truss.install_key_reuse locally before DDL and restores
them afterwards.
Any server time zone works. Checks run in this order.

1. invalid_roles for equal, empty, NUL, pg_-prefixed or over-63-byte names.
2. busy if pg_try_advisory_xact_lock(1953658227,1735549296) fails.
3. unauthorized unless direct superuser, read_only for a read-only transaction,
   unsupported_postgres outside the manifest major and minimum minor,
   unsupported_profile outside READ COMMITTED.
4. An occupied schema gives already_installed only for a plain installation
   table with the expected columns, matching release, digest and layout and
   valid empty managed policy. Otherwise incompatible. Then role_exists for
   occupied names. Concurrent installs in different databases can race
   after this check, in which case role creation can return native 23505.
5. Before writing, refuse incompatible for any enabled database event
   trigger, any cluster role membership with member OID at least 16384,
   or rights or default privileges outside PUBLIC, installer and PostgreSQL
   roles. The authority and privilege refusals direct callers to Truss's
   Python installer. Other incompatible refusals describe the failed check.

An initially absent custom setting restores as the PostgreSQL empty
placeholder. SQL creates two NOLOGIN NOINHERIT roles without special attributes, transfers
ownership, closes PUBLIC defaults and grants the release entries. Require
ownership, role attributes and exact final ACLs including grantors and grant
options. Store installation, empty managed policy and the witness in
_initialization_custody.canonical bytes (sorted ASCII keys, integer OIDs,
UTC, installerSha256 from manifest ../_initialization_custody.py naming the
rules, originalRelation from relations). Bracket groups.sql on one backend,
transaction and database within 300 seconds. Require the observed horizon
in the complete native candidate set. Failed custody or final checks give
incompatible. Success returns kind installed and installation_id.

**catalog.accept** (24 MiB) takes release, prepared_base64, documents_base64,
capability_profiles_base64 and request_key (1–1024 bytes). The bundle tool
checks names and evaluate_catalog_support. Run CONTRACT-015 OpenCatalog
including settings and release checks before database access. Send standard
base64 of the exact prepared block, ordered original documents (array) and
embedded capability-profiles.json. The block is
`{"input":<AcceptanceInput 0.2.0>,"reportEvidence":<registration preparation 2.0>}`
in producer order. Evidence has exactly interfaceVersion
(truss-registration-preparation/2.0) and documents matching input.documents
in number and order. Each has exactly documentId, contentSha256, validation,
plus dddProfile and dddValidation iff vocabularies["umf.ddd"].version is
0.1.0. Both validations require valid true, boolean complete and list
diagnostics. Weft checks identities and SHA-256 against original bytes,
builds source/2 archives and the summary (sourceFormat, umf, documentValidations)
and calls person_catalog_accept_with_keys as registrar login with empty
declarations, origin {}, no CAS. The routine sets its own path and zone.
SQL checks installation, settings, evidence, authority and replay and
compares report acceptedInput, revision and identity. Return kind registered
or unchanged, revision, registration_id and replayed. Bad input or settings
give invalid_input, changed replay request_conflict, incompatible data
compatibility with violations, native bounds resource, missing runtime
installation and unsupported transaction or feature unsupported_profile.

**module_access.grant** (8 MiB) takes release, installation_base64 (original
installation.json) and grants, 1–512 objects with document_id, module_id
(1–4096 bytes), distinct reader_role and writer_role (1–63 bytes). SQL
pins and restores search_path. Require direct role administrator inheriting
the owner or superuser. Refuse protection before and after locking
catalog_runtime_installation SHARE ROW EXCLUSIVE NOWAIT. Lock schema_head
FOR SHARE NOWAIT. Protected, mismatched or unaccepted installation gives
incompatible, wrong transaction unsupported_profile. Batch invalid_input
lists indexed errors for duplicate_selection, unknown_module, unknown_role
and unsafe_role (including inherited privileges). SQL upserts and reads
back policy, grants schema and routine rights and closes partial writes.
Success returns kind granted.
