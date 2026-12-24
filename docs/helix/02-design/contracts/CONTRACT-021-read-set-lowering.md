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
pull request 393 and is not in a UMF release.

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
| `readSet` | `{id, version}` |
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
| `{kind:"after", path, field}` | the cursor's order-tuple member for `field` |
| `{kind:"parent", path, field}` | the cursor's parent-tuple member for `field` |

`nodes` lists, per node in pre-order: `path`, `read`, `result`, `page`, `limit`,
`more`, `key` and `returned` (output names of the Fields the raw rows carry: the
declared `fields` then any cursor key Field not listed).

## Statement shape

One `SELECT` returning one `jsonb` column `umf_result`:

- Per node, an inner `SELECT ... ORDER BY <read order> LIMIT page+1` (`LIMIT 1` for
  `one` and `optional`) carrying `row_number()`, wrapped in
  `jsonb_agg(obj ORDER BY rn)` as `{"rows":[...]}`. The extra row is the `more`
  signal; UMF decodes it.
- Each child is a `CROSS JOIN LATERAL` over the parent's limited derived table, so a
  child exists only for a parent row the person sees. A `parent` bind compares with
  the parent's native column.
- Every table is read under its own row policy; the statement adds no predicate,
  Field or limit beyond `fields` narrowing, the per-parent `page` limit and the bind.
- Values are rendered as the table-operation carriers render them (text for numbers,
  UTF-8 `YYYY-MM-DD"T"HH24:MI:SS.US"Z"` for timestamps, hex for `bits128`).
- A continuation of a root node adds the keyset predicate on the read's order. A
  continuation of a child returns `{"rows":...,"parentVisible":bool}` and no rows when
  the parent is not visible to the person. Continuation below a derived parent is
  refused.

## Admission Weft adds

- The read set's reads are admitted as table operations of the same module. A page
  read's `orderBy` must end with its cursor Key components, except components fixed
  by a top-level equality in `where` (a bound Key prefix is constant per parent).
- The `umf.read-sets` extension is carried by the table lifecycle module shape; it
  is not interpreted there.
- Weft's carriers have no `float` or `binary`; a read set over those Fields is refused.

## Not covered

No execution, no database gate, no byte or row accounting (UMF decode does that), no
native frame guard. The fixtures replay statement vectors, not rows; row equality with
each `oracle` is the host gate.
