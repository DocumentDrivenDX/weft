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

# TD-012: Go binding through cgo over the C interface

**Stack decision:** Go programs reach the one Rust core through cgo, over the C interface in `crates/weft-ffi`. WebAssembly serves only the TypeScript interface. The Go package stays labelled experimental until the plan below is complete and CI covers it on every shipped platform.

## Current State

- `crates/weft-ffi` builds as `cdylib`, `staticlib` and `rlib` from `weft-runtime` with its default features.
- `crates/weft-ffi/include/weft.h` declares five functions:
  - `weft_call(name, input)` dispatches through `weft_runtime::truss_host::call_json`.
  - `weft_free` releases a string that `weft_call` returned.
  - `weft_alloc` and `weft_dealloc` exist for hosts that cannot pass native pointers.
  - `weft_truss_host_protocol()` reports the host protocol.
- Native builds catch a panic and return an error envelope. WebAssembly builds trap instead.
- `bindings/go` does not use cgo:
  - It embeds `weft.wasm`, which `scripts/build-go-weft-wasm.sh` builds from `weft-ffi` for `wasm32-unknown-unknown`.
  - The tests run that module under wazero.
  - `weft.wasm` is ignored on `main`. A release-only commit force-adds it and is tagged `bindings/go/vX.Y.Z`.
  - `const Version` must equal the release version (`scripts/check-release-version.py`).
- CI: the `rust` job builds the module and runs `go test ./...`.
- `crates/weft-ffi/src/lib.rs` replays the shared transcript `tests/truss-host/protocol-transcript.json` through the C interface.

## What Is Built and Shipped per Platform

The shipped platforms match the Python wheel matrix in `.github/workflows/release.yml`.

| GOOS/GOARCH | Rust target | Runner |
|---|---|---|
| `linux/amd64` | `x86_64-unknown-linux-gnu` | `ubuntu-24.04` |
| `linux/arm64` | `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` |
| `darwin/arm64` | `aarch64-apple-darwin` | `macos-15` |

Each target builds `weft-ffi` as a release `staticlib`. Static linking means a Go program has no shared library to locate at run time.

The Go module ships the archives in the same release-only commit pattern it uses today for `weft.wasm`:
- The archives are ignored on `main`.
- They are force-added to a commit that is kept off `main`.
- That commit is tagged `bindings/go/vX.Y.Z`.

Layout: `bindings/go/lib/<goos>_<goarch>/libweft_ffi.a` plus a copy of `weft.h`.
- One Go file per platform carries a build constraint. Its `#cgo LDFLAGS` names that archive and the native libraries reported by `cargo rustc -p weft-ffi --crate-type staticlib -- --print native-static-libs` for that target.
- A file constrained to every other platform fails the build with a message that names the supported platforms.
- Building from source with a local Rust toolchain is not a supported path for module consumers.

Module size grows by one archive per platform. The release job records each archive's size and digest. The Go module proxy's limit is 500 MB per module zip.

## How the C Interface Is Versioned

Three layers are versioned separately:

1. **Release version.**
   - The Weft release version is `const Version` in `bindings/go/weft.go`, unchanged.
   - The Go package refuses to initialise when `weft_version()` differs from `Version`.
   - Because the archives are linked statically, this check only catches a release commit assembled from archives of the wrong build.
2. **Interface version.**
   - Add `WEFT_ABI_VERSION` (an integer, starting at 1) to `weft.h`, and `uint32_t weft_abi_version(void)` and `const char *weft_version(void)` to the library.
   - The Go package compares `weft_abi_version()` with the header macro at init and refuses to run on a mismatch.
   - Adding a function keeps the version. Changing a signature, ownership rule or envelope shape increments it.
   - The rules live in CONTRACT-019 next to the host dispatcher they expose.
3. **Operation protocol.**
   - Operations and their payloads stay versioned by the host protocol (`truss-host/0.3`, CONTRACT-019/020). It is reported by `weft_truss_host_protocol()`.
   - Requests negotiate that protocol exactly as the Python and WebAssembly interfaces do. The interface version says nothing about operations.

`weft_alloc` and `weft_dealloc` serve only callers that cannot pass native pointers, which today means the WebAssembly Go host. Once the cgo package replaces it, they are removed in the same interface version increment, so the C interface has one calling convention.

## Go Package Surface

- `Call(name, input string) (string, error)` converts to C strings, calls `weft_call`, copies the result into Go memory and calls `weft_free`.
- The returned envelope is the result. `error` is reserved for invalid Go input, such as a NUL byte, and for an interface or version mismatch at init.
- `Protocol() string` returns `weft_truss_host_protocol()`.
- `Version` stays as it is.
- The package holds no state. Execution, connections and credentials stay with the host (CONTRACT-019).
- Concurrent calls are allowed only if the shared transcript passes when replayed from many goroutines under the race detector. Until then the package documents one call at a time.

## What CI Needs

- **Pull requests (the `rust` job):**
  - Build `weft-ffi` as a `staticlib` for the runner's target.
  - Run `CGO_ENABLED=1 go test ./...` with `CGO_LDFLAGS` pointing at the archive in `target/`, so nothing generated is committed.
  - The Go tests replay `tests/truss-host/protocol-transcript.json` and compare byte for byte with `call_json`. They also check the interface version, the version check and refusal of an unknown operation name.
  - The concurrent replay runs with `-race`.
- **Release:**
  - A matrix job on the three runners builds the archive, runs the same Go tests against it, and uploads the archive with its digest.
  - A final job assembles the release-only commit and runs `scripts/check-release-version.py` and `go vet` for each `GOOS/GOARCH` with `CGO_ENABLED=1`. It then tags `bindings/go/vX.Y.Z` only after every platform's tests pass.
  - Nothing is published from a pull request.
- **Removal:** when the cgo package lands, the following go in the same change, so one Go path remains:
  - the wazero dependency in `bindings/go/go.mod`
  - `scripts/build-go-weft-wasm.sh`
  - the `wasm32-unknown-unknown` build of `weft-ffi`
  - the WebAssembly parts of `bindings/go/README.md` and `weft_test.go`

## Slices

| Slice | Builds | Proof | Size |
|---|---|---|---|
| G1 | `weft_abi_version`, `weft_version`, `WEFT_ABI_VERSION`; CONTRACT-019 interface rules | `weft-ffi` unit tests; header and library agree | S |
| G2 | cgo package and per-platform build files; PR CI on `linux/amd64`; remove the WebAssembly Go path and `weft_alloc`/`weft_dealloc` | Go transcript replay, version checks and `-race` replay pass in CI | M |
| G3 | Release matrix, archive digests, release-only commit assembly and checks | A dry run on a branch builds and tests all three platforms without tagging or publishing | M |
| G4 | PRD FR-10, FEAT-003, an ADR for the stack decision, and architecture rows | `specs:check` | S |

G1 comes first. G2 and G4 can follow in parallel. G3 follows G2. The Go package stays experimental until G3 has run for a release.
