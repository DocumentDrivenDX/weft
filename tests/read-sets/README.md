# UMF read-set database cases

`umf/*.cases.json` are the UMF `fixtures/read-sets` files from UMF draft pull
request 393 (head `1b19c92f9`), copied unchanged. `admission.cases.json` is not copied:
it has no database cases.

`crates/weft-postgresql/tests/read_set_fixtures.rs` lowers each database case's
`lowered` statement with `weft_postgresql::read_set::lower_json` and checks:

- the lowering produces one statement, and UMF's `readSets/admit` (through the shared
  dispatch) agrees on paths, reads, pages, `more`, ordering tuples and returned Fields;
- every member of the case's oracle is a returned Field or child of the lowered node,
  with no more rows than the node's limit (page+1, or 2 for `one` and `optional`);
- inputs are bound, a continuation binds exactly the `after` members the case carries,
  and no data value of the fixture appears as a literal in the statement;
- the statement vector equals
  `docs/helix/03-test/fixtures/read-sets/cases.json` (Weft's conformance-case
  format). Regenerate it with `WEFT_REGENERATE_READ_SET_CASES=1`.

No database runs. Row equality with each oracle is the host gate's job.
`migration-during-call` (both cases) expects `SCHEMA_MISMATCH` from the host and is
host-only. The `carriers` model declares `decimal` without facets and a
`numeric(12,2)` column holding `12345678901.25`; the adapter derives the facets from the
native column.
