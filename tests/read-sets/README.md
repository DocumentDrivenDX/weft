# UMF read-set host cases

`umf/*.cases.json` are the UMF `fixtures/read-sets` files from UMF draft pull
request 393 (head `45d37594aa1dd2fa86640f9dff9549290395e924`), copied unchanged.
`admission.cases.json` is not copied: it has no `hostCases`.

`crates/weft-postgresql/tests/read_set_fixtures.rs` replays each `hostCases`
entry against `weft_postgresql::read_set::lower_json` and checks:

- the lowering produces one statement and UMF's `readSets/admit` plan agrees on paths,
  reads, pages, `more`, cursor keys and returned Fields;
- every member of the entry's `oracle` is a returned Field or child of the lowered
  node, with no more rows than the node's limit;
- inputs are bound, `statementLog.neverBound` values appear in neither the statement
  nor a parameter source;
- the statement vector equals
  `docs/helix/03-test/fixtures/read-sets/cases.json` (Weft's conformance-case
  format). Regenerate it with `WEFT_REGENERATE_READ_SET_CASES=1`.

No database runs. Row equality with each `oracle` is the host gate's job.
`migration-during-call/migration-before-call` expects zero statements and is host-only.
`carriers/all-domains` is refused: Weft carriers have no `float` or `binary`.
