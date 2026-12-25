---
ddx:
  id: TD-012
  type: technical-design
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: ADR-001
      kind: informed_by
    - id: CONTRACT-019
      kind: informed_by
    - id: CONTRACT-020
      kind: informed_by
---

# TD-012: Retire Weft's Go package; Go reaches Weft through UMF's C library

**Stack decisions held to:**
- One Rust core and no parallel code paths.
- Go calls Rust through cgo over a C interface, linked as one static library.
- WebAssembly serves only the TypeScript interface.

**Governing design elsewhere:** UMF SD-039 (`docs/helix/02-design/solution-designs/SD-039-go-interface-c-abi.md` in the UMF repository, draft, read at UMF main `c09ea8f4`) under UMF ADR-010. It answers Truss ADR-015 D11, D16 and D20. SD-039 does the following:
- It ships one archive per platform, `libumf_core_c.a`.
- That archive links Weft's four published crates (`weft-model`, `weft-expr`, `weft-backend`, `weft-postgresql-emit`) through the Truss storage crate.
- It never links `weft-ffi`, and it fails CI on any exported symbol not starting with `umf_` (§4.3).
- Truss imports UMF's Go package, writes no cgo, and deletes its wazero copy of Weft (§1, §8).
- Go reaches Weft only through the Truss storage crate's operations (SD-039 question 3).

## Decision this note proposes

Weft ships no Go package. A cgo port of `bindings/go` over `libweft_ffi.a` would be a second Rust archive serving Go. A Go program that needs both UMF and Weft would then link two Rust static libraries, which is the symbol clash SD-039 exists to avoid, and the stack would have two Go paths to Weft. So this note is a retirement plan, not a port. The decision is recorded in an ADR before any code changes (slice R0).

## Who consumes the Weft Go package and C interface today

| Consumer | What it uses | Where |
|---|---|---|
| Truss Go host | `github.com/DocumentDrivenDX/weft/bindings/go` `v0.4.63`, `Bytes()` run under wazero | Truss `hosts/go/weft.go` and `hosts/go/go.mod`, on v0.3.0 and on main |
| Weft CI `rust` job | Builds `weft.wasm` (`scripts/build-go-weft-wasm.sh`) and runs `go test` in `bindings/go` | `.github/workflows/ci.yml` |
| Weft nightly `postgres` job | Builds the `weft-ffi` `cdylib` and loads `target/debug/libweft_ffi.so` through ctypes (`weft_call`, `weft_free`) | `tests/truss-host/pg18-admin.py`, `.github/workflows/ci.yml` |
| `weft-ffi` unit tests | The shared host transcript through `weft_call` | `crates/weft-ffi/src/lib.rs` |
| Release checks | `const Version` in `bindings/go/weft.go` | `scripts/check-release-version.py`, `AGENTS.md` |
| Module map | `fn:weft_alloc`, `fn:weft_dealloc`, `scripts/build-go-weft-wasm.sh`, the `bindings/go` files | `docs/helix/02-design/module-boundaries.json` |

No other consumer of the Go module is known. Its released tags are `bindings/go/v0.4.62` and `bindings/go/v0.4.63`. Both stay in the Go module proxy, so a consumer pinned to them keeps building after the source is removed.

## End state

- `bindings/go`, `scripts/build-go-weft-wasm.sh`, the `wasm32-unknown-unknown` build of `weft-ffi`, the Go step in the CI `rust` job, the Go version check in `scripts/check-release-version.py` and the Go line in `AGENTS.md` are gone.
- No new `bindings/go/v*` tag is made.
- `weft_alloc` and `weft_dealloc` are gone: they exist only for WebAssembly hosts of `weft-ffi`, and none remains.
- `weft-ffi` stays only while something in Weft needs it. Today that is the nightly `pg18-admin.py` probe, a Python test that could call the wheel's `call_truss_host_json` instead.
  - When that probe moves to the wheel, or when the Truss compile/check pairs move into the Truss storage crate (Truss ADR-015 D20), `weft-ffi` and `include/weft.h` retire too.
  - Weft then exposes Python and TypeScript only, and Go reaches Weft only through UMF's archive.
- TypeScript keeps `weft-wasm`. Nothing here touches it.

## What this removes from the earlier cgo plan

| Earlier item | Now |
|---|---|
| A `libweft_ffi.a` per platform in a release-only commit | Not shipped. No Weft archive enters a Go build, so there is no size budget to set. The 100 MB per-file push limit and the clone-growth cost do not arise for Weft (UMF SD-039 §4.5 owns them for its archive). No size was measured, because nothing will ship. |
| `weft_abi_version`, `WEFT_ABI_VERSION` | Not added. The C interface has no consumer outside Weft's own tests that would need a version. UMF's `umf_abi_version` versions the C interface Go uses. |
| A runtime `weft_version()` check at Go init | Dropped. |
| A cgo link step and per-platform `#cgo LDFLAGS` | Not written. UMF's `scripts/go-interface.sh` builds the archive into an ignored `lib/` and links it on main (SD-039 §4.4). |
| Go without cgo, glibc floor, cross-compiling | Defined once, by UMF SD-039 §4.7 for its package: `CGO_ENABLED=0` and unlisted platforms fail with a named compile error; glibc 2.34 or later (`manylinux_2_34`); macOS 11 or later; cross builds through `zig cc`; no musl or `scratch` at first. Until Truss moves, the existing wazero package keeps building with `CGO_ENABLED=0` and cross-compiling, so nothing changes for Truss in the meantime. |

## Slices

| Slice | Builds | Proof | Size | Depends on |
|---|---|---|---|---|
| R0 | ADR-003: Weft ships no Go interface; Go reaches Weft through UMF's C library per UMF SD-039; WebAssembly is for TypeScript only; `weft-ffi` is never linked into a Go binary. PRD FR-10, FEAT-003 and architecture rows updated to match | `specs:check` | S | Owner acceptance of this note |
| R1 | Freeze: `bindings/go/README.md` says the package is deprecated, names UMF's Go package as the replacement, and says no further `bindings/go/v*` tags are made | `specs:check`, comment gate | S | R0 |
| R2 | Move `tests/truss-host/pg18-admin.py` from ctypes over `libweft_ffi.so` to the installed wheel's `call_truss_host_json`, with the same cases and outputs | The nightly `postgres` job passes on a manual dispatch of the branch | S | R0 |
| R3 | Remove the Go package and its build: `bindings/go`, `scripts/build-go-weft-wasm.sh`, the CI Go step, the Go version check and its `AGENTS.md` line, the `wasm32` `weft-ffi` build, `weft_alloc`, `weft_dealloc`, and the matching `module-boundaries.json` entries (regenerated with `bun run modules:check`) | `cargo test -p weft-ffi`, `modules:check`, `check-release-version.py` | S | Truss Go host no longer imports the Weft module (Truss G12, after UMF SD-039 slice 6) |
| R4 | Retire `weft-ffi` and `include/weft.h` if nothing else in Weft needs them after R2 and R3; otherwise record what keeps it | `cargo test --workspace` for the affected crates, `modules:check` | S | R2, R3; Truss ADR-015 D20 |

R0 comes first. R1 and R2 can follow in either order. R3 waits for Truss to stop importing the module, so main never removes a package a released Truss host still builds from source. The Truss move itself, and the relocation of the Truss compile/check pairs, belong to Truss and UMF, and are named here only as dependencies.

## Open for the owner

Confirm that Weft ships no Go package and that Go reaches Weft only through UMF's C library (SD-039). Recommendation: yes. It keeps one Rust archive per Go binary and one Go path to Weft. If the owner instead keeps a Weft Go package, it must never be linked into the same binary as UMF's archive, and that rule needs its own enforcement in Truss's build. This note does not recommend that.
