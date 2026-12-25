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
| 1 | Repin UMF to `umf-v0.10.24` | B1 | `cargo test --workspace --locked`; `raw-postgresql-reads` feature tests; `specs:check`; `modules:check`; PR CI | S | Sonnet | none (#122 and #123 will need a trivial rebase) | `Cargo.toml`, `Cargo.lock`, `crates/weft-core/Cargo.toml`, `crates/weft-runtime/Cargo.toml`, `record_check.rs`, `module-boundaries.json`, `CHANGELOG.md` | Built in #129 |
| 2 | Run the comment gate on pull requests | B10 | Local fail on an injected comment and pass on a clean diff; the PR CI step runs | S | Sonnet | none | `.github/workflows/ci.yml` | Built in #126 |
| 3 | Correct stale versions and paths in docs | B5, B6, B7, B8, B9 (TD-010 only) | `specs:check`, `modules:check`, release-version check, comment gate | S | Sonnet | none | `ROADMAP.md`, `AGENTS.md`, `architecture.md`, `CONTRACT-019/020`, `TD-010` | Built in #128 |
| 4 | Point the US-010/011 scenarios at their real tests | T2 | `specs:check`; each reference resolves to an existing test | S | Sonnet | none | `US-010`, `US-011` | Built in #127 |
| 5 | Delete the stray run receipt | B11 | Repo-wide grep shows no references; CI green | S | Sonnet | none | `tests/ashlar-databricks/compatible-revisions-receipt.json` | Built in #137 |
| 6 | Repin Innsigle to `v0.8.0` | B3 | The pages PR job builds, signs and verifies with a disposable key; desktop and mobile checks pass | S | Sonnet | none | `.github/workflows/pages.yml` | Built in #142 |
| 7 | Clean the Truss upstream pin | B4 | Drop `draftWorktree`. Repin only if the fixtures still verify against the newer Truss tag. | S–M | Sonnet | none | `tests/truss-postgresql/upstream/*` | Built in #138 |
| 8 | Check per-language exports against `PAIRS` | S2, guards against C1 recurring | A Rust test fails when a `PAIRS` entry is missing from the Python or WASM list without a recorded exception; a contract table lists the exports and exceptions | M | Opus | #124 merged | `CONTRACT-020` §2, `crates/weft-python/src/lib.rs`, `crates/weft-wasm/src/full.rs`, a new test in `crates/weft-runtime` | Built in #146 |
| 9 | Contract text for the WASM transport rules | S3 | `specs:check` | S | Sonnet | none | `CONTRACT-019` | Built in #139 |
| 10 | Run the security obligation model in CI, or relabel it | T4 | A CI step runs `model.py` and fails on a broken assertion | S | Sonnet | none | `ci.yml`, US-008 if relabelled | Built in #140 |
| 11 | Run the feature-invariant corpus once | B13 | Compare the test inventories of both arms first; fewer repeated binaries and lower elapsed time on a like-for-like run | M | Sonnet | rank 1 landed (same `ci.yml`) | `.github/workflows/ci.yml` | Closed before this review by `9bc306fb` |
| 12 | Run the Truss admin probe nightly | T1 | A nightly job with a pinned Truss checkout runs `pg18-admin.py` green, and goes red on an injected failure | M | Opus | owner question 4 | `ci.yml`, maybe `tests/truss-host/*` | Needs decision |
| 13 | Record the C ABI and Go binding in the specs | S1 | An ADR for the stack decision (Go through cgo over the C interface; WebAssembly only for TypeScript), PRD FR-10, FEAT-003 and architecture rows that keep the Go package experimental; `specs:check` | M | Opus | design note in rank 20 | `adr/ADR-003-*`, `prd.md`, `FEAT-003`, `US-005`, `architecture.md` | Ready after rank 20 |
| 14 | Settle US-008 reliability scope | C3, B9 (TD-008), T3 | The story, contract and TD agree with the code and CI; `specs:check` | S (retire) or L (restore) | Opus | owner question 1 | `US-008`, `CONTRACT-008`, `TD-008`, `FEAT-004`, `prd.md` | Needs decision |
| 15 | Label native-backend posture in the requirements | C4, C5, S4 | The PRD, FEAT-002 and US-003/004/009 say what is native-tested, nightly-only or compile-only | S | Opus | owner question 3 | `prd.md`, `FEAT-002`, `US-003`, `US-004`, `US-009` | Needs decision |
| 16 | Mark which of CONTRACT-006 and CONTRACT-007 is current | B12 | Status and supersession lines agree with the code cited | S | Opus | none | `CONTRACT-006`, `CONTRACT-007` | Built in #141 |
| 17 | Grouped aggregate profile for generated reads | C6 | Prior review follow-up 5 | L | Opus | owner question 5, UMF | `crates/weft-postgresql/src/raw_read_generated_join_v8.rs`, CONTRACT-018 | Needs decision |
| 18 | Guarded Truss relationship read end to end | C5 | Prior review follow-up 6 | L | Opus | owner question 5, Truss counterpart | security modules, runtime | Needs decision |
| 19 | Compatible Rust dependency updates in batches | Prior follow-up 10 | Per batch: golden equivalence, wheel and WASM parity, notices | M | Sonnet | rank 1; coordinate with UMF's exact pins | `Cargo.toml`, `Cargo.lock`, `THIRD-PARTY-LICENSES.txt` | Ready, low priority |
| 20 | Move `bindings/go` from the WebAssembly runtime to cgo over the C interface | S1, stack decision | First a design note (TD-012): what is built and shipped per platform, how the C interface is versioned, what CI needs. Then per slice: `go test` with `CGO_ENABLED=1` replays the shared host transcript on every shipped platform | Note S; build L | Opus | none for the note; build after the note is accepted | `docs/helix/02-design/technical-designs/TD-012-*`, later `bindings/go/*`, `crates/weft-ffi/*`, `scripts/build-go-weft-wasm.sh`, `ci.yml`, `release.yml` | Note in draft; build waits on review |
| 21 | Raise the nightly Python floor to the pinned UMF release | B2 | The nightly `postgres` job installs `umf-access` and `umf-codegen` at `>=0.10.24,<0.11` and passes | S | Sonnet | #129 merged | `.github/workflows/ci.yml` | Ready |

Parallel lanes: ranks 1, 2, 3 and 4 touch disjoint files except `ci.yml`, where ranks 1 and 2 edit different jobs. Ranks 5, 6, 7, 9, 10 and 16 are disjoint from everything else. Rank 11 waits for 1 and 2 to land, and rank 8 waits for #124.

## Owner questions

1. **Does the standalone reliability runner and diagnostic retrieval in US-008-AC4/AC5 and CONTRACT-008 still ship?** Recommendation: retire both criteria and the TD-008 runner text, and keep bounded qualification outcomes only.
2. **Decided: how Go programs call Weft.** The owner decided for this stack that Go reaches the one Rust core through cgo over the C interface, and WebAssembly serves only the TypeScript interface. The Go package stays labelled experimental. Moving `bindings/go` off the WebAssembly runtime is rank 20, starting with a design note.
3. **Which native posture should the requirements state?** Recommendation: label Ashlar as compile-only and experimental until a pinned Databricks lane exists, and Truss native results as nightly-tested on PostgreSQL 18.6.
4. **May nightly CI check out a pinned Truss release to run the admin probe?** Recommendation: yes, pin it to a Truss release tag, run it in the nightly `postgres` job, and never publish from it.
5. **Which large slice comes first: the grouped generated read or the guarded relationship read?** Recommendation: the grouped read with UMF first, because it has no host counterpart to wait on.
