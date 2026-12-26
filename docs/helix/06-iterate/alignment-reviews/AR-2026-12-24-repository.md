# Weft repository alignment review and work queue

Reviewed 2026-12-24 against origin/main `01e3aae9` (Weft 0.4.63, UMF pin `umf-v0.10.22`), with the HELIX align mode (helix plugin 0.29.0). Desired state: `docs/helix/01-frame` (PRD, FEAT-001–006, US-001–011), `docs/helix/02-design` (architecture, ADR-001/002, SD-001–004, TD-001–011, CONTRACT-001–020), `ROADMAP.md`, `AGENTS.md`. Implementation: `crates/`, `bindings/go`, `packages/weft-browser`, `tests/`, `.github/workflows`, releases, and open pull requests. Prior review: [AR-2026-12-11](AR-2026-12-11-repository.md).

In flight when this was written (not touched here): #122 read-set lowering (blocked on a UMF release), #123 `weft-core` packaging, #124 WASM `records.read` export and its transcript cases.

## Summary

1. CI is green on main, and the nightly has been green since 2026-12-21. Follow-ups 1–4 from the prior review are done. Follow-up 8 is partly done.
2. Pins: UMF trails by two releases (`umf-v0.10.22` against `umf-v0.10.24`). The nightly Python floor is `>=0.10.11`. Innsigle trails `v0.8.0`. The Truss source pin carries a machine-local path.
3. Specs trail code, and the Go binding diverges from the stack decision. The decision is that Go calls the Rust core through cgo over the C interface; `bindings/go` instead loads that interface compiled to WebAssembly under wazero, and no PRD requirement, feature, ADR or architecture row describes it. The per-language export lists are hand-maintained, with no contract table to check them against.
4. Some specified behaviour is untested, or tested only nightly:
   - `tests/truss-host/pg18-admin.py` (install, grant, accept) runs in no workflow.
   - US-010/011 scenario keys name no real test.
   - US-008-AC4/AC5 point at a runner that was removed.
   - Native Ashlar and guarded release (US-004-AC1/AC4, US-009-AC4) have component evidence only.
5. Stale documents and hygiene:
   - ROADMAP versions, and the AGENTS.md release recipe, which omits `bindings/go/weft.go`.
   - Dead `spikes/` and `weft-conformance` rows in the architecture doc, and CONTRACT-020 S9, which still says `truss-host/0.2`.
   - The comment contract has a checker that no workflow runs.
   - An unreferenced run receipt is committed.

## Findings

### Code behind specs

| # | Class | Finding | Evidence |
|---|---|---|---|
| C1 | INCOMPLETE | WASM has no `records.read` pair (CONTRACT-020 §14.7, §2.1) | `crates/weft-wasm/src/full.rs`; Python exports it at `crates/weft-python/src/lib.rs:69`. Covered by #124. |
| C2 | INCOMPLETE | The shared transcript has no `records.read` cases. CONTRACT-020 S9 requires one transcript per operation. | `tests/truss-host/protocol-transcript.json`. Covered by #124. |
| C3 | INCOMPLETE | US-008-AC4/AC5 and CONTRACT-008 require a mutation runner and diagnostic retrieval that were removed | `scripts/reliability/` is absent (removed in `b4ee33ce`). Owner question 1. |
| C4 | INCOMPLETE | Native Ashlar execution and host obligations are compile-only | US-004-AC1/AC4; `tests/ashlar-databricks/compiler.rs` only |
| C5 | INCOMPLETE | Guarded release across the native boundary is not built | US-009-AC4, FR-22; `crates/weft-postgresql/tests/security_guarded_transport.rs:73` asserts that no release permit exists |
| C6 | INCOMPLETE | Generated read algebra has no grouped or HAVING profile | PRD generated ORM boundary, CONTRACT-018; prior review follow-up 5 |

### Specs behind code

| # | Class | Finding | Evidence |
|---|---|---|---|
| S1 | DIVERGENT, UNDERSPECIFIED | The Go binding loads the C interface as WebAssembly, where the stack decision says cgo over the C interface; neither has a PRD requirement, feature, ADR or architecture row | `crates/weft-ffi`, `include/weft.h`, `bindings/go` (`weft.wasm` built from `weft-ffi` and run under wazero, `scripts/build-go-weft-wasm.sh`), CI `rust` job. FR-10 names Python and WASM only. |
| S2 | UNDERSPECIFIED | Python and WASM export lists duplicate the `PAIRS` registry by hand, and no contract says which operations each language exports | `crates/weft-runtime/src/truss_graph/mod.rs:44`, `crates/weft-python/src/lib.rs:44-75`, `crates/weft-wasm/src/full.rs:265-405`. The copy pair is WASM-only by contract; `records.read` drifted (C1). |
| S3 | UNDERSPECIFIED | The WASM lone-surrogate refusal and `call_truss_host_json` transport rule have no contract text | `crates/weft-wasm/src/full.rs:261-266`; tested by `tests/truss-host/lone-surrogate-export-check.mjs` |
| S4 | UNDERSPECIFIED | Several surfaces have contracts but no requirement or story: the Truss host and graph operations (CONTRACT-019/020), current-presence and current-query (CONTRACT-010–017), the Databricks paths, keys and native surfaces, and the signed site | `crates/weft-runtime/src/truss_host.rs`, `truss_graph/`, `tests/native-*`, `website/`, `.github/workflows/pages.yml` |

### Specified but untested

| # | Class | Finding | Evidence |
|---|---|---|---|
| T1 | INCOMPLETE | No workflow runs the Truss admin probe (install, grant, accept) | `tests/truss-host/pg18-admin.py` is absent from `.github/workflows/*`. It needs a Truss checkout (`hosts/go`), the `truss` Python package, `pgserver` and the C ABI library. |
| T2 | STALE | US-010/011 "Test Scenarios" keys match no test | `update_plan`, `bounded_syntax`, `python_no_sidecar`, and others; the real tests are in `tests/mutation/{compiler,embedding,lowering}.rs` |
| T3 | DIVERGENT | US-008-AC7 says every required job passes, but the browser, features, postgres and native jobs run only on schedule. Release calls CI through `workflow_call`, where those jobs are skipped. | `.github/workflows/ci.yml:163,221,282,324,352`, `ci.yml:9` |
| T4 | ASSERTED_UNBACKED | The security obligation model is cited as evidence (US-008-AC6), but no workflow runs it | `docs/helix/02-design/spikes/security-obligations/model.py` |

### Broken or stale

| # | Class | Finding | Evidence |
|---|---|---|---|
| B1 | STALE | The UMF pin is `umf-v0.10.22`; the latest is `umf-v0.10.24` (commit `8d71759f`) | `Cargo.toml:26-33`, `crates/weft-core/Cargo.toml:22-23`, `crates/weft-runtime/Cargo.toml:51`, `PINNED_UMF_REV` at `crates/weft-runtime/src/truss_graph/record_check.rs:18,1802`, `docs/helix/02-design/module-boundaries.json:733,745,5253` |
| B2 | STALE | The nightly installs `umf-access` and `umf-codegen` at `>=0.10.11,<0.11` | `.github/workflows/ci.yml:314` |
| B3 | STALE | The Innsigle site pin is `4185eb56`; the latest is `v0.8.0` | `.github/workflows/pages.yml:28-30` |
| B4 | STALE | The Truss upstream pin carries a machine-local `draftWorktree` path and trails Truss releases | `tests/truss-postgresql/upstream/storage-realization-pins.json` |
| B5 | STALE | ROADMAP says "0.4.59 consumes `umf-v0.10.11`" and lists the native table test as future work. Both are done or out of date. | `ROADMAP.md:5,7-8` |
| B6 | DRIFT | The AGENTS.md release recipe omits `bindings/go/weft.go`, which `scripts/check-release-version.py` checks | `AGENTS.md` Release bullet |
| B7 | STALE | The architecture doc lists a proposed `weft-conformance` crate and `spikes/b001/*` rows, and neither exists | `docs/helix/02-design/architecture.md:35,117-119` |
| B8 | STALE | CONTRACT-020 S9 says `truss-host/0.2` and version 0.4.59; the code reports 0.3 | `docs/helix/02-design/contracts/CONTRACT-020-truss-graph-operations.md:1934`, `crates/weft-runtime/src/truss_host.rs:6` |
| B9 | STALE | TD-010 cites `tests/mutation/compile.rs`, but the file is `compiler.rs`. TD-008 cites the removed `scripts/reliability/*`, which waits on owner question 1. | technical designs |
| B10 | DRIFT | No workflow runs the comment contract checker (`bun run comments:check`) | `package.json:10`, `.github/workflows/*` |
| B11 | STALE | A committed run receipt from 0.4.3 is referenced nowhere | `tests/ashlar-databricks/compatible-revisions-receipt.json` |
| B12 | DRIFT | CONTRACT-006 and CONTRACT-007 share a title, and the documents don't say which one is current | `docs/helix/02-design/contracts/CONTRACT-00{6,7}-security-compilation.md` |
| B13 | Closed | Both `features` arms once ran the same feature-invariant corpus (prior follow-up 7). `9bc306fb` already excludes the registration-independent packages from the second arm; this review misread it. | `.github/workflows/ci.yml` "Qualified registrations" step |

No parallel implementation was found. `packages/weft-browser/src/index.ts` and `bindings/go/weft.go` are transport only, and all semantics stay in the Rust core. Execution stays with the host.

## Ranked queue

Model: Sonnet does mechanical work and Opus does design-bearing work. Size: S is under half a day, M is about a day, L is several days. "Ready" means it can be built now without an owner decision.

| Rank | Slice | Closes | Proof | Size | Model | Depends on | Touches | State |
|---|---|---|---|---|---|---|---|---|
| 1 | Repin UMF to `umf-v0.10.24` | B1 | `cargo test --workspace --locked`; `raw-postgresql-reads` feature tests; `specs:check`; `modules:check`; PR CI | S | Sonnet | none (#122 and #123 will need a trivial rebase) | `Cargo.toml`, `Cargo.lock`, `crates/weft-core/Cargo.toml`, `crates/weft-runtime/Cargo.toml`, `record_check.rs`, `module-boundaries.json`, `CHANGELOG.md` | Merged in #129 |
| 2 | Run the comment gate on pull requests | B10 | Local fail on an injected comment and pass on a clean diff; the PR CI step runs | S | Sonnet | none | `.github/workflows/ci.yml` | Merged in #126 |
| 3 | Correct stale versions and paths in docs | B5, B6, B7, B8, B9 (TD-010 only) | `specs:check`, `modules:check`, release-version check, comment gate | S | Sonnet | none | `ROADMAP.md`, `AGENTS.md`, `architecture.md`, `CONTRACT-019/020`, `TD-010` | Merged in #128 |
| 4 | Point the US-010/011 scenarios at their real tests | T2 | `specs:check`; each reference resolves to an existing test | S | Sonnet | none | `US-010`, `US-011` | Merged in #127 |
| 5 | Delete the stray run receipt | B11 | Repo-wide grep shows no references; CI green | S | Sonnet | none | `tests/ashlar-databricks/compatible-revisions-receipt.json` | Merged in #137 |
| 6 | Repin Innsigle to `v0.8.0` | B3 | The pages PR job builds, signs and verifies with a disposable key; desktop and mobile checks pass | S | Sonnet | none | `.github/workflows/pages.yml` | Merged in #142 |
| 7 | Clean the Truss upstream pin | B4 | Drop `draftWorktree`. Repin only if the fixtures still verify against the newer Truss tag. | S–M | Sonnet | none | `tests/truss-postgresql/upstream/*` | Merged in #138 |
| 8 | Check per-language exports against `PAIRS` | S2, guards against C1 recurring | A Rust test fails when a `PAIRS` entry is missing from the Python or WASM list without a recorded exception; a contract table lists the exports and exceptions | M | Opus | #124 merged | `CONTRACT-020` §2, `crates/weft-python/src/lib.rs`, `crates/weft-wasm/src/full.rs`, a new test in `crates/weft-runtime` | Open in #146 |
| 9 | Contract text for the WASM transport rules | S3 | `specs:check` | S | Sonnet | none | `CONTRACT-019` | Merged in #139 |
| 10 | Run the security obligation model in CI, or relabel it | T4 | A CI step runs `model.py` and fails on a broken assertion | S | Sonnet | none | `ci.yml`, US-008 if relabelled | Open in #140 |
| 11 | Run the feature-invariant corpus once | B13 | Compare the test inventories of both arms first; fewer repeated binaries and lower elapsed time on a like-for-like run | M | Sonnet | rank 1 landed (same `ci.yml`) | `.github/workflows/ci.yml` | Closed before this review by `9bc306fb` |
| 12 | Run the Truss admin probe nightly | T1 | A nightly job with a pinned Truss checkout runs `pg18-admin.py` green, and goes red on an injected failure | M | Opus | owner question 4 (answered) | `ci.yml`, maybe `tests/truss-host/*` | Merged in #135 (nightly `postgres` job, Truss pinned to `v0.3.0`) |
| 13 | Record that Weft ships no Go interface | S1 | ADR-003 states that Weft ships no Go interface and Go reaches Weft only through UMF's C library (UMF SD-039); `specs:check` | S | Opus | TD-012 merged (#145) | `adr/ADR-003-*` | Open in #147 as a draft ADR; waits on the owner accepting it |
| 14 | Settle US-008 reliability scope | C3, B9 (TD-008), T3 | The story, contract and TD agree with the code and CI; `specs:check` | S | Opus | owner question 1 (answered: drop) | `US-008`, `CONTRACT-008`, `TD-008`, `FEAT-004`, `prd.md` | Open in #148 |
| 15 | Design local execution of the Databricks output | C4, C5, S4 | A design note naming the local engine, what it proves and what it cannot; `specs:check` | S | Opus | owner question 3 (answered) | `TD-013-*` | Open in #149 as a design note (TD-013); requirement wording left as is |
| 16 | Mark which of CONTRACT-006 and CONTRACT-007 is current | B12 | Status and supersession lines agree with the code cited | S | Opus | none | `CONTRACT-006`, `CONTRACT-007` | Merged in #141 |
| 17 | Grouped aggregate profile for generated reads (first route, withdrawn) | C6 | Prior review follow-up 5 | L | Opus | owner question 5 (answered: first) | none | Withdrawn: the review inside UMF found the route conflicts with UMF ADR-010 and SD-040; replaced by ranks 26 to 30 |
| 18 | Guarded Truss relationship read end to end | C5 | Prior review follow-up 6 | L | Opus | rank 26, Truss counterpart | security modules, runtime | After rank 26 |
| 19 | Compatible Rust dependency updates in batches | Prior follow-up 10 | Per batch: golden equivalence, wheel and WASM parity, notices | M | Sonnet | rank 1; coordinate with UMF's exact pins | `Cargo.toml`, `Cargo.lock`, `THIRD-PARTY-LICENSES.txt` | Ready, low priority |
| 20 | Retire Weft's Go package (TD-012 R1–R4) | S1, stack decision | R1 deprecation notice while tags continue; R2 `pg18-admin.py` through the wheel; R3 remove `bindings/go` once Truss stops importing it; R4 retire `weft-ffi` once Truss CONTRACT-015 drops the Weft C ABI | M per step | Opus | owner question 2 (ADR-003 accepted) | `bindings/go/*`, `crates/weft-ffi/*`, `tests/truss-host/pg18-admin.py`, `ci.yml`, `release.yml` | Waits on ADR-003 (rank 13); R3 also waits on Truss, R4 on Truss CONTRACT-015 |
| 21 | Raise the nightly Python floor to the pinned UMF release | B2 | The nightly `postgres` job installs `umf-access` and `umf-codegen` at `>=0.10.24,<0.11` and passes | S | Sonnet | #129 merged | `.github/workflows/ci.yml` | Open in #150 |
| 22 | Nightly local Spark probe of the Databricks output (TD-013 L1) | C4, S4 | A nightly job with pinned `pyspark==4.2.0` and `delta-spark==4.4.1` runs at most 20 compiled statements and fails on engine refusal | M | Opus | TD-013 accepted | `ci.yml`, `tests/ashlar-databricks/*` | Waits on TD-013 review |
| 23 | Local result parity for the Databricks output (TD-013 L2) | C4, S4 | Local results match the independent expected values | M | Opus | rank 22 | `tests/ashlar-databricks/*` | After rank 22 |
| 24 | Settle US-008-AC6/AC7 and the TD-009 R5 formal gate | C3 | Each criterion names a check that exists and runs; `specs:check` | S | Opus | owner question 6 | `US-008`, `TD-009` | Needs decision (kept open in #148) |
| 25 | Record the owner's answers in this queue | — | `specs:check` | S | Opus | none | this file | Open in #151 |
| 26 | G0: prove grouped reads as declared `weft.pg-select/0.1` queries on today's path | C6 | Weft admits GROUP BY keys, `count(*)`, `count(f)`, `sum(f::numeric)`, `sum` over a decimal, `min`, `max`, HAVING against declared parameters, ORDER BY with the key tuple as tiebreak and `maxRows` 1 to 1000; a nightly probe matches an independent oracle on PostgreSQL 18.6 | S | Opus | none | `tests/raw-postgresql/grouped-query-*`, `crates/weft-postgresql/tests/grouped_query.rs`, `ci.yml` | Open in #152 |
| 27 | SD-040 W1, then UMF U1 to U4d (prepared tables, core `bind`, absence job) | C6 | As SD-040 plans | L | Opus | UMF | prepared export | W1: #132 merged, #133 waits to merge; U1 to U4d wait on UMF |
| 28 | G1: the grouped cases in UMF's one fixture format, run in the U4d absence job | C6 | Operation cases for `bind` and decode, database cases in the one harness | M | Opus | rank 27 | UMF fixtures | Waits on UMF |
| 29 | G2: core decode for aggregate outputs | C6 | int8 `count`, exact numeric `sum` into the declared output Field with refusal above capacity, nullable `min`/`max` | M | Opus | UMF pull request 393 | core decode | Waits on UMF |
| 30 | G3: a typed grouped body in the UMF operation schema, for authoring grouped reads from the DSL | C6 | CONTRACT-081, the operation schema and a CONTRACT-071 row | L | Opus | owner, only if DSL authoring is wanted | UMF contracts | Not needed for G0's profile; no owner question asked |

Parallel lanes: ranks 13, 14, 15, 21 and 26 touch disjoint files. Rank 20 waits on rank 13, ranks 22 and 23 on the owner accepting TD-013, rank 24 on owner question 6, ranks 27 to 29 on UMF, and rank 18 on rank 26. Rank 19 can run beside any of them. Rank 25 merges last.

## Owner questions

1. **Decided: the standalone reliability runner and diagnostic retrieval are dropped from the documents.** Rank 14.
2. **Open: accept ADR-003, that Weft ships no Go interface?** The owner decided that Go reaches the Rust core through cgo over a C interface. Under UMF SD-039 that interface is UMF's C library, so TD-012 (merged) retires Weft's own Go package in steps (rank 20). ADR-003 (rank 13) records this as a draft. Recommendation: accept it.
3. **Decided: "Ignore it and test locally."** The lead reads this as: leave the Databricks requirement wording as is and build no paid environment. TD-013 (rank 15) names the local engine and its limits.
4. **Decided: nightly CI checks out a pinned Truss release to run the admin probe and publishes nothing.** Done in #135 (rank 12).
5. **Decided: the grouped generated read comes first.** Separately, the coordinator's rule is that a design asking another repository for a change is reviewed inside that repository first. That review found the first route (rank 17) conflicts with UMF ADR-010 and SD-040, so grouped reads now go as declared queries (ranks 26 to 30).
6. **Open: US-008-AC6/AC7 and the TD-009 R5 formal gate cite scripts that no longer exist. Drop them, narrow them to checks that run, or build the scripts?** #148 keeps them, marked open. Recommendation: narrow AC7 to the existing nightly parity jobs and point AC6 at the security obligation model step (#140).
