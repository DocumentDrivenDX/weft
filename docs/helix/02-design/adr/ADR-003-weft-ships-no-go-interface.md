---
ddx:
  id: ADR-003
  type: adr
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: TD-012
      kind: informed_by
    - id: ADR-001
      kind: informed_by
---

# ADR-003: Weft ships no Go interface

**Status:** Proposed. Awaiting the project owner's acceptance; until accepted it binds nothing. **Decider:** Project owner.

Slices R1 to R4 of [TD-012](../technical-designs/TD-012-retire-go-package.md) start only when this ADR has status accepted. Accepting it is the owner's decision, and merging this draft does not satisfy it.

## Context

The stack decisions are:
- One Rust core and no parallel code paths ([ADR-001](ADR-001-rust-and-embedding.md)).
- Go calls the native Rust core through cgo over a C ABI (the owner's decision). UMF ADR-010 and SD-039 make that one static library per platform.
- WebAssembly serves only the TypeScript interface.

UMF SD-039 ships one archive per platform, `libumf_core_c.a`. It contains Weft's four published crates (`weft-model`, `weft-expr`, `weft-backend`, `weft-postgresql-emit`) through the Truss storage crate. It never links `weft-ffi`, and CI fails on any exported symbol not starting with `umf_`.

Today the Truss Go host imports Weft's `bindings/go` module and runs `weft.wasm` under wazero. Weft's own CI, the nightly `postgres` job, the release version check, two contracts and the architecture document also name the Go package or the `weft-ffi` C interface. TD-012 lists each consumer.

## Decision

- Weft ships no Go interface. Go reaches Weft only through UMF's C library.
- `weft-ffi` is never linked into a Go binary.
- The Weft Go module stays deprecated but tagged with each Weft release until it is removed (TD-012 R1 to R3), so a pinned consumer keeps building.
- `weft-ffi` and `include/weft.h` retire when nothing in Weft needs them (TD-012 R4).

## Consequences

- Removed in order: the deprecation notice (R1), the ctypes probe over `libweft_ffi.so` (R2), then the Go package, its build, `weft_alloc` and `weft_dealloc` (R3), then `weft-ffi` itself (R4).
- R3 waits for the Truss Go host to stop importing the Weft module, so main never removes a package a released Truss host still builds from source.
- Truss must import UMF's Go package, write no cgo of its own, and delete its wazero copy of Weft. Truss and UMF own that work.
- Kept: the Python wheel and `weft-wasm` for TypeScript. Nothing here touches them.
- No Weft archive enters a Go build, so no archive size budget applies to Weft.

## Alternatives rejected

| Option | Why rejected |
| --- | --- |
| cgo port of `bindings/go` over `libweft_ffi.a` | A Go program needing UMF and Weft links two Rust static libraries, which is the symbol clash SD-039 avoids, and the stack has two Go paths to Weft. |
| Keep the wazero package | It runs WebAssembly for Go, which contradicts the stack decision that WebAssembly serves only TypeScript. |

## References

[TD-012](../technical-designs/TD-012-retire-go-package.md), [ADR-001](ADR-001-rust-and-embedding.md), UMF SD-039.
