# Changelog

Older releases: see [GitHub Releases](https://github.com/DocumentDrivenDX/weft/releases).

## Unreleased

- Experimental `weft.tx2-program/0.1` (`compile_tx2_program_json`): the PostgreSQL 18
  statement program for `umf.actions.tx/2` exact-key `set` and `delete`, `insert/1`
  and `assert`, one status row per effect (CONTRACT-021).
- Table-operation read programs bind the row limit as a parameter with source
  kind `limit` and the value in `nativeLimit`, and the insert-batch guard is
  bounded by the declared `batch.maxItems`, so one SQL text serves every read
  size and batch item count. Do not release this until a UMF release binds the
  `limit` source from `nativeLimit`: published `umf-access` 0.10.24 refuses it
  (UMF pull request 430 binds it).
- Weft now builds against UMF 0.10.24.
- Table-query SQL admits only named `:parameter` placeholders. A placeholder
  written in the native `$n` form is refused when the query is prepared.
- Table-query SQL is refused when a column is not pinned, when a table or alias
  name is used as a value, when a nested wildcard covers a declared table, when
  the column list of an aliased join renames past the columns whose order is
  known without the native table, and when it uses `NATURAL JOIN` or a clause
  PostgreSQL does not have, such as `QUALIFY`. These checks can refuse SQL that
  prepared before. A root `ORDER BY` alias or ordinal in parentheses now sorts
  by the projected expression, as the bare form does.
- The READMEs now state that the Linux wheels are install-tested before publish
  while the macOS arm64 wheel is built but not install-tested.
- The stored-record audit report keeps `verifiedFully` false unless the last
  accepted page carried a null continuation, so a partial or empty scan no
  longer claims full verification. The host must feed every page from the
  first; the check looks only at the last page it was given.
- Databricks action and bulk write plans compare string keys and values under
  `COLLATE UTF8_BINARY`, so a key that differs only by case no longer matches
  another row and a case-only edit no longer reads as unchanged.
- Databricks approximate reads group string keys under `COLLATE UTF8_BINARY` in
  `GROUP BY`, the matching projections and `approx_count_distinct` arguments,
  keeping case variants in separate groups. Uniqueness checks stay uncollated.
- The browser and Node WebAssembly modules export the named `records.read`
  compile and check functions.
- The nightly PostgreSQL 18 job compares Truss installation, catalog acceptance
  and module grants with the Truss 0.3.0 Python package for both key reuse modes.

## 0.4.63 - 2026-12-20

The stored-record read and audit features below are experimental.

- Truss hosts can compile and check `records.read`, a bounded page read of whole
  stored records within one read-only repeatable snapshot. It is available
  through the common host dispatcher and the Python wheel.
- The Python wheel audits those pages with `prepare_record_audit_json`, checking
  stored records with UMF. It reports a bounded number of findings and can check
  a deterministic 1-in-N sample.
- The Python wheel adds `check_storage_facts`, structural checks of normalized
  storage facts (`weft-storage-facts/0.1`) supplied by a backend adapter.
- The audit checks are not part of the Go or browser WebAssembly modules.

## 0.4.62 - 2026-12-14

- Remove the macOS release smoke test; keep building the macOS wheel.
- Version 0.4.61 was never published.

## 0.4.61 - 2026-12-14

- The browser wrapper exports `createMutationCompiler`, so pages can compile
  bulk UPDATE plans with the shared Rust compiler. A scheduled Chromium check
  compares its responses with the Python wheel's.
- Compiling large generated reads takes much less processor time: Weft reads
  the model once per request instead of once per statement. Output is the same.
- A generated read `/8` request whose table has an incomplete logical path is
  refused. Before, it crashed the compiler.
- Truss hosts can compile and check `graph.apply_batch` to put or delete a
  bounded set of nodes and links in a copy store and receive checked change
  counts.

## 0.4.60 - 2026-12-12

- Python and WebAssembly expose the Truss host protocol version and a common
  JSON dispatcher. Shared tests check requests and responses across Rust,
  Python, WebAssembly and the C ABI.
- The experimental Go module `github.com/DocumentDrivenDX/weft/bindings/go`
  embeds Weft as WebAssembly for wazero without cgo. It has a separate
  release tag, `bindings/go/v0.4.60`.
- Weft reads large, nested JSON inputs faster while preserving results,
  limits and refusal codes.
- Graph reads preserve native database errors and pin refusals. Hosts can
  retry a busy history lock.
- With `truss-host/0.3`, hosts can stream graph changes and reset copy
  positions. The closure check flags inherited or partitioned reader tables
  and tables with an unexpected owner.
- Graph replacement validates the complete set of nodes and links and
  returns checked change counts.
- Browser pages can sync a PGlite graph copy and list nodes by type and key
  with the copy-only WebAssembly build. Recreate older copies for format 2.
- Hosts can install Truss in a fresh private database as a superuser,
  accept a prepared catalog and grant module access through checked SQL.
  Browser builds require the `truss-admin` feature for these operations.
- Weft now uses UMF 0.10.18 and its portable JSON-LD patches. Nightly checks
  require the native PostgreSQL table tests and exercise temporal reads
  against the latest UMF release.

## 0.4.59 - 2026-12-08

- Truss graph operations (`truss-host/0.2`, CONTRACT-020): compile/check pairs
  for `object.read_by_key`, `edge.read_by_key`, `edges.neighborhood`,
  `graph.apply`, `history.revisions`, `feed.read_after` and
  `graph.closure.inspect`, in `weft_runtime::truss_graph`. Weft owns every
  statement, the key-addressed write planning (expected versions, edge versions,
  endpoint admission, request-id replay), value and wire encodings, the
  per-transaction edge-history merge and feed pairing. Programs run over several
  rounds; inter-round `state` is covered by the program digest. Exported from the
  `weft` Python module (`compile_truss_<op>_json` / `check_truss_<op>_json`),
  `weft-wasm` and the `weft-ffi` `weft_call` dispatcher.
- `truss-host/0.1` stays accepted for `installation.inspect`.

## 0.4.58 - 2026-12-05

- Truss host operations (`truss-host/0.1`, CONTRACT-019): the
  `installation.inspect` compile/check pair (`compile_truss_installation_inspect_json`,
  `check_truss_installation_inspect_json`, `call_json`) in
  `weft_runtime::truss_host`, exported from the `weft` Python module and
  `weft-wasm`. Hosts run the returned statements on their own driver; Weft does
  no I/O. Programs carry a `sha256:` digest that check verifies.
- New crate `weft-ffi` (not published): a C ABI (`weft_call`, `weft_free`,
  `weft_truss_host_protocol`; header `crates/weft-ffi/include/weft.h`) over the
  same operations, for hosts such as Go that link a static library.
- New crate `weft-model` (published to crates.io; `crates/weft-model/README.md`): UMF
  0.10 document preparation, name and identity resolution, logical types,
  descriptors, exact literals, exact instants and diagnostics, moved out of
  `weft-core` so other compilers can depend on them. `weft-core` re-exports them
  under their old module paths (`model`, `application_model`, `ir`, `error`,
  `json`, `current_string_domain`, `syntax::Name`), so existing code compiles
  unchanged.
- `Catalog` admission flags are an explicit `Admission` profile
  (`Catalog::prepare_with`, `Catalog::admit`, `Catalog::admission`); prepared
  documents are read through `Catalog::documents`.
- `LogicalType` is generic over its family set. weft's dialect profiles keep the
  four-family `Family` and cannot represent anything wider, so weft-sql 0.1
  through 0.3 accept and refuse exactly what they did. The opt-in `ScalarFamily`
  adds UMF `timestamp` (exact UTC instants) and `float` (finite binary64 tokens),
  available through `Catalog::field_as`, `Catalog::entity_descriptor_as` and the
  other `*_as` methods; `Admission::nullable_fields` types `absent-allowed`
  Fields as nullable.
- CoreLiteral admission against UMF Field domains (`security_literals`, and the
  field-domain normalizer from `security_ontology`) moves to
  `weft_model::core_literal`; `weft_core::security_literals` re-exports it.
  Diagnostic codes are unchanged.
- New crate `weft-expr` (published to crates.io; `crates/weft-expr/README.md`): typed
  `Field`/`Value` operands, comparison operators and their typing rule, exact
  arithmetic domains and expressions, and the `weft.update-selection/1`
  predicate format of CONTRACT-009. `weft-core` re-exports the operand,
  comparison and arithmetic types under their old paths. The mutation frontend
  builds selections with it, and `inspect_selection` and the PostgreSQL mutation
  lowering decode them with one shared walker instead of two hand-written ones.
  Wire shapes and refusal messages are unchanged.
- New crate `weft-backend` (published to crates.io; `crates/weft-backend/README.md`):
  the CONTRACT-002 backend boundary. Manifest types and validation (accepted
  interface versions and language pairs come from the frontend), the `Frontend`
  and `Backend<F>` traits, a `TargetArtifact` emit output (`sql::Emission` for
  SQL backends, `NoArtifact` for backends that emit nothing), the checked compile
  pipeline and `Registry<F, A>`. `weft_core::backend` becomes weft's frontend
  (`WeftPlans`) and keeps its `Backend` trait, `Context`, `Registry` and type
  paths, so backend implementations compile unchanged; check order, refusal
  codes and the `Compilation` wire shape are unchanged.
- New crate `weft-postgresql-emit` (published to crates.io;
  `crates/weft-postgresql-emit/README.md`): PostgreSQL identifier quoting,
  parameter slots, string literals, typed casts with the `C` collation and exact
  result decoders, moved out of `weft-postgresql` (which re-exports
  `Identifier`, `qualified`, `Parameters` and `CatalogDomain`). Duplicated cast,
  literal and decoder helpers in the Truss runtime, candidate and mutation
  lowerings now call it; emitted SQL is unchanged. The Truss layout stays in
  `weft-postgresql`.
- The SQL carrier has result decoders for the opt-in families: `utc-instant`
  (`YYYY-MM-DDTHH:MM:SS.ffffffZ`) for `timestamp` and `ieee754-binary64-hex` (the
  binary64 bit pattern) for `float`. `Emission`, `Column` and `Representation`
  take a family-set parameter that defaults to `Family`, so weft's emissions
  cannot carry these columns and weft's emission checks refuse the new decoders.
  `weft_postgresql_emit::decodable` projects a PostgreSQL expression to its
  decoder's text, and `decoder_for` now returns a decoder for every family.
  Experimental: only unit tests exercise them.
- `bun scripts/module-boundaries-update.ts` regenerates the dependency and
  public-declaration inventory in `docs/helix/02-design/module-boundaries.json`.
- The shared crates are published to crates.io by the release workflow, at the
  release version. The Cargo workspace version is now the release version
  (0.4.58), and `weft-python` inherits it; `compilerVersion` in compile
  responses stays `weft/0.1.0` (`weft_core::COMPILER_VERSION`), so responses do
  not change. `scripts/check-release-version.py` checks the workspace version
  against the tag and, with `--shared-crates` (run in CI), that each shared crate
  inherits it and is pinned at exactly it. CI packages and builds the four crates
  as crates.io would on every pull request (`cargo publish --dry-run`). The
  bundled UMF 0.10 schema moves to `crates/weft-model/schema/` so the crate
  carries it.

- Generated read algebra v6 to v8 and ordinary pages (PR #59).
- The query-codec-instructions schema reference uses the target's URN `$id`, so
  `bun run specs:check` passes again.
- Release process simplified: one `release.yml` (tag-driven; tests, builds Linux
  and macOS arm64 wheels, an sdist and WebAssembly tarballs, smoke-installs each
  wheel, then publishes to PyPI with trusted publishing and creates the GitHub
  Release with SHA256SUMS and a build provenance attestation).
- CI tests every pull request: Rust workspace, installed wheel, schema checks.
- Repository cleanup: committed run output, receipts and candidate binaries were
  removed from the tree (they remain in git history).
- UMF is consumed by release tag instead of a commit pin, and moves to UMF 0.10.11
  (`umf-v0.10.11`, the release that ports the UMF core to Rust). The vendored
  `umf-temporal` schemas were refreshed from that tag.
- The source distribution now builds a wheel (flat license files, schema inputs
  shipped in the sdist); a metadata check guards it in pull requests.
- The `weft-sql` distribution name is retired. `umf-weft` is the only name.
- The 408 MB source tarball is no longer attached to releases; the sdist and git
  tag are the source distribution.

## 0.4.57

- Published to PyPI as `umf-weft` with wheels for Linux x86_64, Linux aarch64 and
  macOS arm64. See the GitHub Release for details.

## 0.4.56

- See the GitHub Release.

## 0.4.55

- The Python distribution was renamed from `weft-sql` to `umf-weft`. The import
  stays `weft`. Compiler behavior is unchanged from 0.4.54.

## 0.4.54

- Unity current aggregate compiler work integrated; typed-expression compiler
  (G02) retained.

## 0.4.53

- Closed compiler profile for typed same-row backfill expressions in UMF table
  operation 0.2 (G02).
