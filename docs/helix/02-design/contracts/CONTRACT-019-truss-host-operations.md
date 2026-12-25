---
ddx:
  id: CONTRACT-019
  type: contract
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: CONTRACT-003
      kind: informed_by
    - id: weft.architecture
      kind: informed_by
---

# CONTRACT-019: Truss host operations (`truss-host/0.1`)

## Purpose

Weft provides the shared computation for Truss's thin per-platform hosts (Truss
ADR-010, Truss CONTRACT-015). Each Truss operation is a pure compile/check pair
of JSON functions. Hosts only execute the statements Weft returns on their own
PostgreSQL driver. This contract states Weft's side of that protocol.

## Scope and Boundaries

- Weft owns statement text, parameters, result-shape validation and decoding.
- Truss owns the protocol definition (its CONTRACT-015), transaction custody and
  the hosts. Weft performs no I/O and never begins, commits or retries a
  transaction.
- Slice 1 provides `installation.inspect` only. The graph operations
  (`truss-host/0.2`) are specified in CONTRACT-020 and are exposed through the
  same four exposures and `call_json`.

## Normative Surface

### Functions

| Function | Input | Output |
|---|---|---|
| `compile_truss_installation_inspect_json(request)` | `{"protocol":"truss-host/0.1","operation":"installation.inspect","input":{}}` | `{"program":…}` or a terminal `{"outcome":…}` |
| `check_truss_installation_inspect_json(program, results)` | The program as returned, and `{"statements":[{"rows":[[text|null,…]]} or {"error":{…}}]}` | A terminal `{"outcome":…}` |
| `call_json(name, input)` | An operation name above; check input is `{"program":…,"results":…}` | As the named function; an unknown name is refused `unknown_operation` |

The C ABI also exposes `weft_alloc(size)` and `weft_dealloc(ptr, size)` for
hosts such as Go that must copy NUL-terminated inputs into WebAssembly linear
memory. The host must pass the same size when releasing an allocation. The
returned `weft_call` string is released with `weft_free`.

Exposure: the `weft_runtime::truss_host` Rust module, the `weft` Python module
(`umf-weft` wheel), the `weft-wasm` package, and the `weft-ffi` C ABI
(`weft_call`, `weft_free`, `weft_truss_host_protocol`, `weft_alloc`,
`weft_dealloc`; header
`crates/weft-ffi/include/weft.h`). Every exposure returns the same JSON.
For WASM, panic-abort traps instead of returning the `catch_unwind` error
envelope; the host must close an instance after any trap. Hosts also own the
linear-memory limit and must create one instance per goroutine rather than
sharing an instance concurrently.

WASM text transport: the `weft-wasm` package exports `truss_host_protocol()`,
which returns the current protocol identifier (`truss-host/0.3`), and
`call_truss_host_json(name, input)`, which dispatches as `call_json` does. The
host export set is `call_truss_host_json` and every export whose name starts
with `compile_truss_` or `check_truss_`, except `compile_truss_runtime_json`.
Limitation: `compile_truss_runtime_json` takes a Rust `&str`, so wasm-bindgen
replaces an unpaired surrogate with U+FFFD before Weft sees the request, and
that export does not refuse it. Every string
argument of an export in the host export set must be a JavaScript string whose
UTF-16 content has no unpaired surrogate. The export refuses a violating
argument by throwing exactly
`WFT-CURRENT-QUERY-TEXT: Original Unicode text refused` before the core runs,
so no outcome envelope is returned and U+FFFD is never substituted. A
well-formed unknown operation name is not a transport refusal:
`call_truss_host_json` returns `outcome` `refused` with `code`
`unknown_operation`. `tests/truss-host/lone-surrogate-export-check.mjs`
enumerates the host export set from the built module, passes an unpaired
surrogate in each string argument of each export and asserts the exact message,
and asserts the `unknown_operation` outcome.

### Program

A program has `protocol`, `operation`, `round`, `max_rounds`, `statements`
(each with `sql`, `params` as text values, and `columns`), `obligations`
(`text_results`, `operation_savepoint`) and `digest`. The digest is
`sha256:` over the canonical JSON of the program without `digest`. Check
refuses a program whose digest or operation differs.

### Outcomes

`{"outcome":"ok","value":…}`, `{"outcome":"refused","code":…,"detail":…}` or
`{"outcome":"error","class":…,"message":…}`. A statement error with SQLSTATE
`P1403` becomes `refused` / `authorization_denied`; other native errors keep
their SQLSTATE in an `error` / `native` outcome.

## Precedence and Compatibility

Truss CONTRACT-015 governs the envelope. A change to a program's shape changes
its digest; hosts never inspect SQL.

## Error Semantics

Input over 1 MiB, malformed JSON, a changed digest, a wrong column count, a
non-text cell or an inconsistent footprint yields `error` /
`execution_obligation`, never an absent-installation value.

## Examples

See the unit tests in `crates/weft-runtime/src/truss_host.rs`.
