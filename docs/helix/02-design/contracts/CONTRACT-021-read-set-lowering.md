---
ddx:
  id: CONTRACT-021
  type: contract
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: US-012
      kind: informed_by
    - id: CONTRACT-003
      kind: informed_by
    - id: weft.architecture
      kind: informed_by
---

# CONTRACT-021: Read-set lowering (`weft.read-set/0.1`)

**Status:** experimental. It depends on UMF CONTRACT-090, which is a draft in UMF
pull request 393 (head `1b19c92f9`) and is not in a UMF release.

## Purpose

Lower one `umf.read-sets` 0.1.0 read set to one PostgreSQL 18 statement that returns
the raw result CONTRACT-090 defines. UMF decides meaning, admission, decoding and
cursors; Weft decides the physical statement; the host connects, runs the statement
as the person in one read-only transaction and publishes.

## Request

`weft_postgresql::read_set::lower_json` takes one JSON object.

| Member | Meaning |
| --- | --- |
| `version` | `weft.read-set/0.1` |
| `target` | `postgresql18`, as for table operations |
| `module`, `binding` | As a table-operation module request; the binding's `modelJson` holds the read set |
| `readSet` | `{id}` |
| `continue` | Optional `{path}`: lower only the node at that slash-joined path |

The statement does not depend on input or cursor values; they are bound by the host.

## Result

`{version, status:"compiled", statements:1, sql, dbapiSql, parameterOrder,
parameterSources, dbapiParameterOrder, nodes, result, execution}` or
`{version, status:"blocked", diagnostics:[{code}]}`.

Each parameter source is one of:

| Source | Value the host binds |
| --- | --- |
| `{kind:"input", parameter}` | the call input |
| `{kind:"literal", value, nativeValue}` | the declared literal |
| `{kind:"after", path, field}` | the verified payload's `after` member for `field` (the full ordering tuple) |
| `{kind:"parent", path, field}` | the verified payload's `parent` member for `field` |

`nodes` lists, per node in pre-order: `path`, `read`, `result`, `page`, `limit`,
`more`, `key`, `after` (the cursor's ordering tuple: `orderBy` Fields, then Key Fields not
already in it) and `returned` (output names of the Fields the raw rows carry: the declared
`fields`, then every ordering and Key Field not listed).

## Statement shape

One `SELECT` returning one `jsonb` column `umf_result`:

- Per node, an inner `SELECT ... ORDER BY <read order> LIMIT page+1` (`page` is 1
  for `one` and `optional`, so two rows reach the decoder, which checks cardinality) carrying `row_number()`, wrapped in
  `jsonb_agg(obj ORDER BY rn)` as `{"rows":[...]}`. The extra row is the `more`
  signal; UMF decodes it.
- Each child is a `CROSS JOIN LATERAL` over the parent's limited derived table, so a
  child exists only for a parent row the person sees. A `parent` bind compares with
  the parent's native column.
- JSON member names (node names, Field output names) are never spliced as string
  literals: each object is `to_jsonb` of a row whose column aliases are the names
  quoted through the PG18 identifier profile, and a name outside it refuses.
- A `parent` bind compares with plain `=` when both Fields are `required`, so an index
  on the child column can serve the lateral lookup; otherwise it is null-safe.
- Every table is read under its own row policy; the statement adds no predicate,
  Field or limit beyond `fields` narrowing, the per-parent `page` limit and the bind.
- Values are rendered as the table-operation carriers render them (text for numbers,
  UTF-8 `YYYY-MM-DD"T"HH24:MI:SS.US"Z"` for timestamps, lowercase hex for `bits128` and
  `binary`, sixteen lowercase hex digits of the binary64 value (`float8send`) for `float`).
- A continuation of a root node adds the keyset predicate on the read's order. A
  continuation of a child returns `{"rows":[...]}`, and `{"rows":[]}` when the parent
  row is not visible to the person (no flag). It binds `after` and `parent` from the
  payload `readSets/decodeCursor` verified, never from the token. Continuation below a
  derived parent is refused. String ordering and the cursor comparison both use
  `COLLATE "C"`.

## Admission Weft adds

- The read set's reads are admitted as table operations of the same module, as UMF
  CONTRACT-079 defines them. A page read's `orderBy` is its complete Key; Weft adds no
  weaker rule.
- The `umf.read-sets` extension is carried by the table lifecycle module shape; it
  is not interpreted there.
- `float` and `binary` are read carriers (native `float8` and `bytea`). They have no
  literal, default or write codec yet, so a literal bind, default or write on such a
  Field is refused.
- A `decimal` Field needs `precision` and `scale` facets. The UMF `carriers` fixture
  declares none, so the adapter derives them from the native `numeric` column.

## Parameter sources and SD-037 section 2.3

SD-037 describes `lowerReadSet` as taking inputs and the decoded cursor and returning
typed parameters. This contract returns parameter *sources* instead: the statement
depends on no value and can be cached, and Weft never sees a value. The host maps
`input` from the call, and `after` and `parent` from the decoded cursor payload
(`after` holds one member per `orderBy` Field, `parent` the Fields the child's
`parent` binds name). UMF CONTRACT-090 should name parameter sources as the
interface or add a pure bind step; until it does, this is Weft's choice.

## Not covered

No execution, no database gate, no byte or row accounting (UMF decode does that), no
native frame guard. The fixtures replay statement vectors, not rows; row equality with
each `oracle` is the host gate.
