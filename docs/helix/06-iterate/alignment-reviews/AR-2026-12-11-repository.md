# Weft repository alignment review

Reviewed 2026-12-11 (US Eastern) against origin/main `5915ba4f` (Weft 0.4.59). The local HELIX skill was unavailable. I followed the upstream HELIX align mode by hand, using the flow in `.helix.yml`, the PRD, features, stories, architecture, ADRs and contracts as authority, and source, fixtures, tests and CI commands as evidence. This pass covers the repository’s frontend, backends, host boundaries, generated artifacts, embeddings and qualification tooling. Candidate contracts are assessed at their declared scope. Follow-ups below are proposed work. [HELIX align mode](https://github.com/DocumentDrivenDX/helix/blob/eb3ba50909be9a019eaaa4e85c14ceb4981a28e9/workflows/modes/align.md)

## The nightly UMF failure

The same resolver failure is visible on [December 8](https://github.com/DocumentDrivenDX/weft/actions/runs/48133312717/job/147715027047), when the job selected `umf-v0.10.15`. The [December 11 run](https://github.com/DocumentDrivenDX/weft/actions/runs/48899934914/job/150388066007) failed in `cargo update -p umf-core -p umf-codegen`. The workflow selects the latest released UMF tag and rewrites every `umf.git` tag in both manifests. On the baseline the root manifest points the `xsd-types =0.9.6` crates.io patch at that Git repository. UMF [removed the vendored copy](https://github.com/DocumentDrivenDX/umf/commit/30235f02) by `umf-v0.10.13` and now consumes the published crate. The selected tag was [`umf-v0.10.18`](https://github.com/DocumentDrivenDX/umf/releases/tag/umf-v0.10.18). In a detached copy of main, the CI tag lookup, rewrite and update reproduced “does not appear to contain any packages matching the name `xsd-types`” with exit 101.

Commit `18e5394d` advances the two UMF dependencies and their portable JSON-LD patches together, mirrors the three added JSON-LD patches in [UMF’s root manifest](https://github.com/DocumentDrivenDX/umf/blob/umf-v0.10.18/Cargo.toml), uses published `xsd-types 0.9.6`, and updates the lockfile and the two Git-source entries in the module map. The CI release lookup, manifest rewrite, `cargo update -p umf-core -p umf-codegen` and `cargo test -p weft-model -p weft-core -p weft-postgresql` completed locally on Rust 1.90.0. The mechanical tag substitution still assumes that future tags contain the patched crates.

## Spec alignment and evidence

| Authority | Source and test evidence |
| --- | --- |
| FR-1–3, US-001, CONTRACT-001 | The source parsers and resolvers are in `crates/weft-core/src/{syntax,application_syntax,resolve,application_resolve}.rs`. `tests/application/resolve.rs:13,28,76,96` exercises explicit version selection, joined bag and presence descriptors, bound parameter domains and compatibility. Runtime native result parity is a separate gate. |
| FR-4–7, US-002–004, CONTRACT-002/003 | `crates/weft-backend/src/boundary.rs` owns the reusable registry/emission checks. `tests/register-backend/pipeline.rs:8,30,55,119,197` exercises a third backend, qualification, atomic refusal and ordering of capability checks. Truss has both compiler tests and scheduled PostgreSQL probes. Ashlar’s compile-time tests cover physical SQL/obligations (for example `tests/ashlar-databricks/compiler.rs:167,241,968`). US-004-AC1/AC4 still need native result and host obligation evidence. |
| FR-8–12, US-005/006, ADR-001/002 | The Python/WASM wrappers use `weft-runtime` (their manifests). CI runs the installed wheel and Chromium parity for two Truss corpora (`.github/workflows/ci.yml:85,238`). `tests/application/model.rs:114,191` covers selected/unknown content, while `tests/qualify-and-evolve/{resources,properties}.rs` exercise exactness and bounded refusal. The current Cargo boundary map checks actual dependencies and inventories public declarations. This provides structural evidence, with within-crate semantic ownership still review-owned. |
| FR-13–18, US-007, CONTRACT-004/005, CONTRACT-010–017 | `tests/application/resolve.rs:13,28` and `tests/ashlar-databricks/compiler.rs:120,167,241` cover application reads, exact key continuation, count and authored relationship forms. `crates/weft-databricks/tests/paths.rs:71,184,255` adds targeted two-hop positive and inverse cases. Current-presence and related requirements have explicit feature chains and scheduled tests (`.github/workflows/ci.yml:184–188`), with no basis here to promote them beyond their selected candidate profiles. |
| US-008, TD-008, CONTRACT-008 | Boundary checking exists in `scripts/checks/check-module-boundaries.py` and `scripts/module-boundaries.ts`. The documented host runner and diagnostic retrieval entry points are absent after the repository reset, so the active delivery scope for AC4/AC5 needs an owner decision. The finite security model in `docs/helix/02-design/spikes/security-obligations/model.py` asserts its authored cases, with independent Rust fixture tests covering selected components. No current native or general formal qualification follows from the model. |
| FR-19–22, US-009, CONTRACT-006/007 | Separate security transport and guarded relational component tests exist (`crates/weft-core/tests/security_admission.rs` and `crates/weft-postgresql/tests/security_guarded_transport.rs:73,148,312,389`). They check admission, refusal and correspondence. The complete native protection and release boundary is incomplete. |
| FR-23–26, US-010/011, CONTRACT-009 | `tests/mutation/compiler.rs:35,70` and `tests/mutation/embedding.rs:298,347,378` cover exact source, selection and compatibility. The installed wheel runs mutation checks (`.github/workflows/ci.yml:92`). The current Chromium parity job uses the two read corpora only, leaving US-011-AC2 without scheduled coverage for the existing browser mutation harness. Native mutations and execution/authorization are separate from compilation. |
| Generated ORM boundary, CONTRACT-018 | `crates/weft-postgresql/src/raw_read_generated_join_v8.rs:1159,1333` covers a required to-one join, inherited Page/Relay support and nullable-key refusal for the issuer. Full compiler-free composition goes beyond that slice. |
| CONTRACT-019/020 | `crates/weft-runtime/src/truss_host.rs:13,19,39` and `truss_graph/program.rs:624,647,756,952` establish dispatch, negotiation and component sequencing. Python and WASM export the graph functions. The C ABI advertises the old protocol and CI lacks the per-operation cross-binding transcripts required by S9. |

## Ranked follow-ups

### 1. Advertise Truss host 0.2 and verify graph bindings

Clients that discover the protocol can select 0.1 and have graph operations refused.

- **DIVERGENT.** CONTRACT-020 §2.1 and S9. Rust reports 0.2 in `crates/weft-runtime/src/truss_host.rs:14`. The C ABI in `crates/weft-ffi/src/lib.rs:7,45,74` returns and asserts 0.1. The Python/WASM wrapper ranges at `crates/weft-python/src/lib.rs:35–75` and `crates/weft-wasm/src/lib.rs:288–351` export functions without an advertised protocol constant.
- **Assignment.** Medium, normal.
- **Completion.** One protocol source feeds all three embeddings. Every compile/check pair replays a shared transcript across runtime, installed wheel and Chromium, with a C ABI round trip, unknown-name refusal, graph 0.1 refusal and both revisions accepted for `installation.inspect`.
- **Coordination.** Independent of test optimizations. Coordinate with rank 7 if changing the same CI tests.

### 2. Require the native PostgreSQL table-operation test

CI can stay green when the native script fails.

- **INCOMPLETE.** `.github/workflows/ci.yml:277–287` still marks the step `continue-on-error` because of the old PyPI gap. PyPI now resolves both `umf-access` and `umf-codegen` at 0.10.18. The December 11 PostgreSQL job installed the dependencies and reached actual PostgreSQL assertions. [Job log](https://github.com/DocumentDrivenDX/weft/actions/runs/48899934914/job/150388065923)
- **Assignment.** Small, small and well-specified.
- **Completion.** Run the existing step on the PostgreSQL 18.6 service with an intentional failing assertion and prove the job goes red, then restore the assertion and prove it passes with the required gate.
- **Coordination.** Shares CI with rank 7. Independent of rank 1.

### 3. Run the UMF canary with the production feature enabled

The current canary can resolve the Git packages and pass without compiling the only code path that uses them.

- **INCOMPLETE.** `.github/workflows/ci.yml:331–336` passes no feature flag. `crates/weft-core/Cargo.toml:9,22–23` makes the dependencies optional, and `crates/weft-python/pyproject.toml:18` enables them through `raw-postgresql-reads`.
- **Assignment.** Small, small and well-specified.
- **Completion.** The latest-tag job builds the actual `engine-temporal` dependency path and exercises the temporal inspector/oracle tests. Preserve the resolver check and distinguish upstream patch breakage from API drift.
- **Coordination.** Use the repaired pin as a baseline. Could land with rank 7 if editing CI together.

### 4. Restore scheduled Chromium parity for bulk UPDATE

Changes can pass the installed-wheel tests without exercising the browser mutation transport.

- **INCOMPLETE.** US-011-AC2 calls for the same exact source/plan and ordered diagnostics on Rust, installed Python and Chromium. `tests/mutation/python-check.py:39–44,57–60` prepares exact wide-integer and Unicode cases. `tests/mutation/browser-check.ts:6,14–16` exists but CI only consumes the Truss read reports (`.github/workflows/ci.yml:229–250`).
- **Additional gap.** `tests/mutation/browser-check.ts` calls `createMutationCompiler`, which `packages/weft-browser/src/index.ts` does not export; FR-26 and US-011-AC2 promise browser mutation compilation, so the browser package should export the shared-core compiler instead of deleting the check.
- **Assignment.** Small, small and well-specified.
- **Completion.** Run the existing browser check from the current CI-built WASM/wrapper and installed-wheel corpus with outputs in the runner temp directory. Assert exact responses, golden plan digests and UTF-16 surrogate refusal.
- **Coordination.** Can reuse the Chromium build from rank 1. Independent of native mutation execution.

### 5. Add one compiler-free grouped aggregate profile

Generated ORM consumers cannot express admitted grouping and HAVING through the current read algebra.

- **INCOMPLETE.** PRD generated ORM boundary and CONTRACT-018 lines 121–127, 398–399. `raw_read_generated_join_v8.rs:940–954,1159` extends /7 with required to-one joins and preserves Page/Relay. The /8 slice explicitly excludes grouped reads, joined Page, search and action compositions.
- **Assignment.** Large, needs design.
- **Completion.** An owner-approved profile issues a closed GROUP BY/HAVING fragment set and exact result/parameter codecs. UMF’s generated executor runs representative empty, duplicate and null cases on local PostgreSQL with Weft absent and admits only the new profile. Existing /6–/8 output and refusals retain their semantics.
- **Coordination.** Coordinate with UMF. Sequence after rank 8 if changing /8 source preparation.

### 6. Qualify one guarded Truss relationship read end to end

Component correspondence alone cannot satisfy the host-owned custody and release requirement.

- **INCOMPLETE.** FR-19–22, US-009-AC3/AC4 and CONTRACT-007 lines 1408–1420. `crates/weft-runtime/src/lib.rs:768–779` exposes candidate prepare/inspect, while `crates/weft-postgresql/tests/security_guarded_transport.rs:73,148,457` covers correspondence and scoped controls. The test at line 73 explicitly checks the absence of a release permit.
- **Assignment.** Large, needs design.
- **Completion.** With the Truss host, a separately selected `HAS_RELATED` slice matches independent result bags, preserves refusals on source/authority drift, and proves guarded release across the native transaction boundary on local PostgreSQL. Keep ordinary security admission closed until its own gates pass.
- **Coordination.** Requires owner selection and a Truss host counterpart. Independent of rank 5.

### 7. Run feature-invariant tests once in the candidate/qualified nightly matrix

Two full workspace executions repeat the slow fixed-seed properties and the same original PostgreSQL conformance cases.

- **Advisory.** Both arms at `.github/workflows/ci.yml:165–168` enable the same `conformance-original` and differ in `weft-runtime` registration. In the December 11 features log the same properties and PostgreSQL unit test binaries ran twice. See timings below.
- **Assignment.** Medium, normal.
- **Completion.** Compare both arms’ test inventories before changing scope. Run the invariant corpus once and keep runtime, wrapper, registration and conflict checks for both distinct feature selections. Demonstrate fewer repeated test executions and lower total elapsed time on a like-for-like run.
- **Coordination.** Can share a CI edit with ranks 1–3. Leave case-count changes out of the first pass.

### 8. Reuse the parsed source in generated read /8

Each bound column and each issued output codec reparses the entire UMF document. Every eligible relationship also reparses it.

- **Advisory.** `crates/weft-postgresql/src/raw_read_generated_join_v8.rs:207–223,264–271,409,678,947–956`. The number of full parses grows with columns, output slots and relationships. This is a count from the call graph. Wall-time savings require a benchmark.
- **Assignment.** Medium, normal.
- **Completion.** Pass a prepared, immutable view of the original bytes into these helpers. Show parse count independent of column count within the /8 issuer and measure a many-column/many-relationship fixture. Preserve exact emitted bytes, pins and refusal precedence, including malformed and ambiguous inputs.
- **Coordination.** Coordinate with rank 5 if it extends the same issuer.

### 9. Qualify and update the Innsigle site pin

The signed microsite checkout trails the latest stable release. Signing and verification behavior need to agree at the new commit.

- **Advisory.** `.github/workflows/pages.yml:24–38` pins `4185eb56`. [v0.8.0](https://github.com/DocumentDrivenDX/innsigle/releases/tag/v0.8.0) is [seven commits ahead](https://github.com/DocumentDrivenDX/innsigle/compare/4185eb56beb7b52beaa4a00c2fc897f93d44b939...v0.8.0) and includes updated seal handling.
- **Assignment.** Small, small and well-specified.
- **Completion.** Build the microsite locally, sign and verify with a disposable key, and pass desktop/mobile checks. Update the pinned commit only after checking receipt compatibility.
- **Coordination.** Independent of compiler work.

### 10. Trial compatible Rust dependency updates in small batches

Exact manifest pins hold portable parser, validation and embedding updates behind published versions.

- **Advisory.** `Cargo.toml:19–22`, `crates/weft-core/Cargo.toml:29` and `crates/weft-python/Cargo.toml:41`, compared with registry versions below.
- **Assignment.** Medium, normal.
- **Completion.** Begin with a serde_json patch release after checking UMF’s exact pin. For each later batch prove Rust 1.90 compatibility, golden JSON/refusal equivalence, installed-wheel and WASM parity, and review third-party notices.
- **Coordination.** Follow rank 3 for dependency-path evidence. Coordinate exact common versions with UMF to avoid duplicate shared dependencies.

## Dependency inventory

| Package or contract | Pinned or selected | Latest checked and relevance |
| --- | --- | --- |
| UMF Rust `umf-core`, `umf-codegen` | Git `umf-v0.10.11` on main | `umf-v0.10.18` stable by the CI `gh release list` selector. Updated both in this pass. The engine feature still selects the exact model/schema profile owned by its contract. |
| UMF Python `umf-access`, `umf-codegen` | Nightly installs `>=0.10.11,<0.11`, with no exact version | Both resolve to 0.10.18 on PyPI. The December 11 PostgreSQL job logs show both installed. The stale availability comment and nonblocking gate are rank 2. [Access](https://pypi.org/project/umf-access/) · [Codegen](https://pypi.org/project/umf-codegen/) |
| Innsigle | Site checkout at `4185eb56` | Latest stable `v0.8.0`, seven commits ahead of the site pin. Rank 9. |
| Truss and Ashlar | Weft selects versioned binding/layout and release-digest profiles. Examples include `crates/weft-postgresql/src/truss_runtime.rs:17–25`, `tests/truss-postgresql/upstream/source-pins.json:1` and `crates/weft-databricks/src/binding.rs:248–260`. | Latest tags are [Truss v0.0.58](https://github.com/DocumentDrivenDX/truss/releases/tag/v0.0.58) and [Ashlar v0.1.0](https://github.com/DocumentDrivenDX/ashlar/releases/tag/v0.1.0). Neither is a package pin in Weft. Truss v0.0.58 expands its installed read/runtime PostgreSQL profile to 18.6 or later in major 18, while Weft’s reviewed native evidence uses 18.6. Compatibility for other minors and current sibling installations remains unverified. |
| Weft wheel and shared workspace dependencies | 0.4.59 | Latest published [Weft release](https://github.com/DocumentDrivenDX/weft/releases/tag/v0.4.59) and [PyPI wheel](https://pypi.org/project/umf-weft/) are both 0.4.59. The latest stable entries for `weft-model`, `weft-expr`, `weft-backend` and `weft-postgresql-emit` in the crates.io sparse index are all 0.4.59. Intra-workspace pins agree. |
| Selected Rust registry pins | `serde_json 1.0.145`, `sha2 0.10.9`, `sqlparser 0.63.0`, `jsonschema 0.56.0`, `pyo3 0.27.1` | Latest non-yanked stable entries in the crates.io sparse index are respectively 1.0.157, 0.11.3, 0.64.0, 0.65.0, 0.30.1. `serde_json` and `sha2` are also pinned by UMF at the old versions. New releases require compatibility evidence before repinning. |

## Test cost and coverage

The local nightly command passed **933 tests** with zero failures or ignores in **9m 20s**, including **5m 48s** of cold compilation. The test binaries took 202.67 s in total. The seven fixed-seed qualification properties took **47.91 s**, the 75 security-admission tests **7.63 s**, and the 225 PostgreSQL library tests **136.43 s**. The exhaustive decimal-domain case was the last PostgreSQL library test to finish and triggered the harness’s 60 s notice. I used four Cargo jobs and four test threads, with CI’s optimization level 1. The first attempt exhausted the local temporary filesystem quota. The timed retry used a temporary directory on the home filesystem with debug info disabled. These are single-run measurements on a shared machine.

Bun 1.4.5 passed `specs:check` (110 schemas and 636 fixture scenarios), the 0.4 envelope and two-hop schema checks, and `modules:check` (13 workspace packages and 16 checker tests). The release version checks passed for the existing 0.4.59 version. Locked `cargo check` passed for `weft-python` with the wheel’s declared Maturin features and for `weft-wasm` targeting `wasm32-unknown-unknown` with the release workflow’s features. Both checks compiled the optional UMF path.

The December 11 features job recorded 29.05 s and 27.22 s in the identical `qualification-properties` binary, and 57.91 s and 55.13 s in the identical PostgreSQL 242-test library binary, for candidate and qualified respectively. The two redundant binary runs are therefore worth about 82 s on that runner before accounting for overhead. The first matrix arm took 9m 02s to build and the second took 28.64 s. Candidate and qualified registration itself must still run separately. The longest PostgreSQL test in both arms was `original_decimal_domains_compile_both_storage_homes` (`property_definition.rs:801–831`). It iterates all 434 admissible precision/scale pairs and repeatedly parses the entire fixture catalogue. Keep these semantic cases and try avoiding repeated setup before moving any coverage. The property tests at `tests/qualify-and-evolve/properties.rs:24–113` use fixed seeds and have thousands of cases each. [Features job log](https://github.com/DocumentDrivenDX/weft/actions/runs/48899934914/job/150388065893)

No Rust `#[ignore]` attributes were found in `crates/` or `tests/`. The skips that matter here are feature selection, schedule-only jobs, and the nonblocking native table step. In the December 7–11 scheduled runs examined, every failed job was `umf-latest`. That repeated dependency-resolution failure is deterministic for the affected tags. This sample provides no evidence of an intermittent test failure.

## Owner decisions

- **Should the standalone reliability runner and diagnostic protocol still ship?** US-008-AC4/AC5 and CONTRACT-008 still require the mutation CLI and bounded diagnostic retrieval. `git log -- tests/qualify-and-evolve/source-mutations.py scripts/reliability/retrieve.py` identifies reset commit `b4ee33ce` as their removal, and both paths are absent. I recommend retaining the bounded qualification outcomes and retiring the standalone OTel CLI protocol unless an operator still needs it. Otherwise restore only the explicitly selected runner slice with real receiver/no-leakage/timeout tests and artifact-only output.
- **Which native backend and engine profiles should the next delivery qualify?** The PRD calls for two native backends, while Ashlar release posture in this repository is compile-only. I recommend keeping the Ashlar surface experimental until a sibling owner can provision a pinned host lane. For Truss, record precisely which installed release and PostgreSQL tuple the host tests actually exercise before advertising broader support.
- **Which generated ORM and guarded security slices should Weft and its sibling projects deliver first?** Both are product requirements with substantial sibling-owned work. I recommend selecting one PostgreSQL grouped query family with UMF first, then one independently delivered guarded Truss relationship-read slice with the Truss owner. Preserve explicit candidate admission in both until consumer evidence exists.

## Limits

No deployment, publication or live database/cloud connection was made. Native Databricks/Ashlar execution and host publication controls (US-004-AC1/AC4), and native managed Delta, Unity, current Spark and Lakebase paths remain unverified. The default canary subset ran locally. The full workspace and feature matrix, installed-wheel and Chromium suites, release-platform builds, native security qualification and comprehensive execution of historical contract revisions were outside the local test run. I skipped the local PostgreSQL service scripts `tests/raw-postgresql/table-operation-native.py` and `tests/truss-postgresql/{multi-recursive-entity-native,optional-scalar-native,recursive-entity-native}.py`. Historical CI evidence above is scoped to the named run. This is a material-gap review, with representative bidirectional traces across code and tests. It does not certify every versioned schema field or validate a complete dependency update or security audit.
