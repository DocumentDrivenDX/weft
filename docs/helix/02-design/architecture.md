---
ddx:
  id: weft.architecture
  type: architecture
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: weft.prd
      kind: informed_by
---

# Weft architecture

## Scope

Weft owns a universal UMF-powered SQL dialect, a typed logical intermediate
representation (IR), capability checks, compiled artifacts and language bindings.
It is an independent UMF consumer. First targets: Ashlar/Databricks and
Truss/PostgreSQL. A third synthetic backend is required to prove extensibility.

## System Context

| Participant | Responsibility |
| --- | --- |
| UMF | Versioned metamodel, identity/type/relationship meaning, schemas and conformance fixtures |
| Weft frontend | Source dialect, name/type resolution, typed relational meaning and diagnostics |
| Backend plugin | Physical bindings, capability/domain checks, target AST/SQL, decoder/host obligations |
| Host | Trusted plugin registration, model/binding provision, policy/publication enforcement and execution |
| Python / TypeScript callers | Thin bindings to the same compiler; no independent query semantics |

## Containers and Components

Crates: `weft-model`, `weft-expr`, `weft-backend`, `weft-postgresql-emit`, `weft-core`,
`weft-databricks`, `weft-postgresql`, `weft-runtime`, `weft-python`, `weft-wasm`, `weft-ffi`.
Backend-author packages implement CONTRACT-002; Weft integration fixtures/test
harnesses belong here, while storage ownership stays in the sibling repositories.
Initial backend distribution location is an open packaging decision; compiler
core must not import Truss/Ashlar storage implementations.

```mermaid
flowchart LR
  Q[Weft SQL] --> P[Parser and dialect gate]
  M[Supplied pinned UMF modules] --> R[Identity and type resolution]
  P --> R
  R --> L[Typed logical IR]
  L --> C[Capabilities and semantic obligations]
  B[Pinned physical binding] --> C
  C --> T[Registered backend]
  T --> A[SQL, parameters, result contract and diagnostics]
  A --> H[Host execution]
```

Model preparation validates exact input bytes/digest, core schema and selected
meaning; compilation resolves queryable record/field names from those supplied modules. The
logical IR contains UMF identities and scalar/presence domains, never physical
SQL names. Backends consume it and the separately pinned binding. Frontend code
has no switch over backend IDs or target dialects. Equivalent plans may have
different SQL; source AST spelling is not the conformance oracle.

## Trust, State and Resource Boundary

Core operations are deterministic for identical bytes/profiles/plugins. They
perform no network/database/filesystem I/O and retain exact source bytes plus
unknown extension trees. Plugins are trusted executable host code, not a sandbox.
WASM distribution selects linked/host-registered implementations; arbitrary
native shared libraries cannot be loaded by a browser. Manifests are inert data.

Compiler state is immutable prepared input and per-request work. No result cache,
server, connections, secrets or policy decision engine is required. Outputs
name host obligations without claiming they were enforced. Limits and cross-host
transport are defined by CONTRACT-003.

## Fidelity and Evolution

UMF version, dialect version, IR version, backend ABI/profile version, binding
revision and build version are separate. Unknown source content is retained;
unknown selected meaning blocks. No scalar family alone proves native domain
compatibility. Stored values must meet explicit backend input obligations.
Module bundles pin their owning document bytes. Combining query sources across
documents does not invent cross-document UMF reference semantics.

## External Dependencies and Risks

Rust/PyO3/maturin/WASM are proposed by ADR-001. Parser selection is spike-gated.
Use UMF schemas and shared validation corpus rather than a new semantic worldview.
A JSON schema check is not full UMF semantic validation. The reader must agree
on identity, members, facets and reference guards before language compilation.
Backend production layouts and engine profiles remain unselected; contracts
name those dependencies rather than hardcoding local experiment tables.

## Validation

TP-001 requires shared independent result fixtures, native execution for each
claimed backend profile, Python/browser parity, resource refusal and independent
plugin registration. Plans and generated SQL are observable; SQL equality alone
never establishes semantic conformance.

## Module Boundaries

**Source Applicability**: source; handwritten Rust compiler, target adapters and embedding entrypoints require one owned meaning boundary. The map covers all Cargo workspace packages, including historical spike and conformance packages; it excludes no workspace member.

| Module | Responsibility / Owned Types | Public API | Allowed Dependencies | Forbidden Dependencies |
| --- | --- | --- | --- | --- |
| `crates/weft-model` | UMF 0.10 document preparation, identity resolution, logical types and family sets, exact literals and instants (published to crates.io at the release version; [README](../../../crates/weft-model/README.md)) | `Catalog`, `Admission`, `LogicalType<F>`, `check_literal` | Locked serialization, digest and schema libraries; no workspace imports | weft-core, other compilers (Fireweed) |
| `crates/weft-expr` | Typed Field/Value operands, comparisons, exact arithmetic domains, `weft.update-selection/1` codec (published to crates.io at the release version; [README](../../../crates/weft-expr/README.md)) | `operand`, `compare`, `arithmetic`, `selection` | `weft-model`; locked serialization libraries | weft-core, backends, other compilers (Fireweed) |
| `crates/weft-backend` | CONTRACT-002 manifests, `Frontend`/`Backend<F>`/`TargetArtifact` traits, checked compile pipeline, registry, SQL emission carrier (published to crates.io at the release version; [README](../../../crates/weft-backend/README.md)) | `manifest`, `boundary`, `sql` | `weft-model`; locked serialization libraries | weft-core, other compilers (Fireweed) |
| `crates/weft-postgresql-emit` | PostgreSQL identifier quoting, parameter slots, string literals, typed casts, `C` collation, result decoders (published to crates.io at the release version; [README](../../../crates/weft-postgresql-emit/README.md)) | `Identifier`, `Parameters`, `typed`, `decoder` | `weft-model`, `weft-backend`; locked encoding libraries | weft-postgresql, other compilers' PostgreSQL bindings (Fireweed) |
| `crates/weft-core` | Dialect parsing, logical AST/IR, capability gates and compile protocol; re-exports weft-model under its historical module paths | Compiler/Registry, CONTRACT-001–003 | `weft-model`, `weft-expr`, `weft-backend`; locked external compiler and UMF semantic libraries | Backend crates, embedding crates, storage/host implementations |
| `crates/weft-databricks` | Target binding, finite native representation, SQL/decoder obligations; `count_having` and `left_join` own their separate explicit profiles | Backend implementations of CONTRACT-002 | `weft-core`; locked serialization dependencies | Runtime/wrappers, PostgreSQL adapter, live storage clients |
| `crates/weft-postgresql` | PostgreSQL target meanings and SQL/obligations | Backend implementations of CONTRACT-002; the Truss storage layout | `weft-core`, `weft-expr`, `weft-postgresql-emit`; locked target dependencies | Runtime/wrappers, Databricks adapter, live storage clients |
| `tests/register-backend/probe` | Independent conformance backend | Registered test Backend | `weft-core` | Concrete production adapters/runtime |
| `tests/frontend/wasm-probe` | Browser core probe entrypoint | WASM probe exports | `weft-core` | Target adapters/runtime |
| `crates/weft-runtime` | Explicit feature-selected compiler composition and portable entrypoint | `compile_json`; explicit `implicit_arithmetic::compile_json` | `weft-core`, Databricks/PostgreSQL adapters, backend probe | Python/WASM wrappers, storage/host implementations |
| `crates/weft-python` | Thin native Python translation | Python `compile_json`; explicitly built `compile_paths_keys_json` and `compile_implicit_arithmetic_json` | `weft-runtime`; locked PyO3 | Direct core/adapters, browser wrapper, storage |
| `crates/weft-wasm` | Thin browser/WASM translation | WASM `compile_json`; explicitly built `compile_paths_keys_json` and `compile_implicit_arithmetic_json` | `weft-runtime`; locked wasm-bindgen | Direct core/adapters, Python wrapper, storage |
| `crates/weft-ffi` | C ABI translation over `weft-runtime`; header at `crates/weft-ffi/include/weft.h` | C exports `weft_call`, `weft_free`, `weft_alloc`, `weft_dealloc`, `weft_truss_host_protocol` | `weft-runtime` | Direct core/adapters, storage |
| `bindings/go` | Experimental Go binding that loads the `weft-ffi` module built for wasm32 under wazero (`scripts/build-go-weft-wasm.sh`; tested in CI) | Go package `weft` | `weft-ffi` wasm module | Direct core/adapters, storage |

For the separately selected CONTRACT-005 paths-keys profile, core Plan04 and
Backend03 own immutable logical views and exact descriptor/obligation admission;
`weft-databricks::paths_keys` owns its manifest, required-root RelatedKeys domain
and native collection lowering; private relationship/prefix helpers stay in that
crate. `weft-runtime::paths_keys` and `weft-paths-keys` own explicit feature-selected
construction. Their dependencies remain core <- adapter <- runtime; core never
imports adapter/host/native clients, and wrappers never register a profile by SQL
content. Host source/schema/ACK checks and release are external integration
ownership. Existing paths registration is independent. Cargo direction/private
visibility checks apply unchanged; exact per-profile inventory, prefix overflow
and native correspondence require semantic review and tests under CONTRACT-005.

The explicitly selected temporal candidate follows
[weft.typed-sdk-engine-catalog](contracts/typed-sdk-engine-catalog.md#explicit-guarded-truss-temporal-engine--freeze1).
`weft-core::application_temporal` owns the closed request and logical plan for
`umf.weft-binding-temporal/0.2`; its private `inspection` module calls the pinned
canonical UMF inspector and temporal oracle using retained trusted resources.
UMF retains metamodel meaning. The optional `engine-temporal` feature declares
these external semantic-library dependencies; it adds no core-to-backend edge.
`weft-postgresql::truss_runtime::temporal` owns ABI1.3 source-guard requirements,
SQL lowering and decoder/page metadata. `weft-runtime::engine_temporal` owns
whole-program correspondence and current parameter custody for explicit
`weft.engine-read/0.4` and `weft.engine-page/0.4` selection. The existing
`raw-postgresql-reads` feature composes these modules.

The thin Python and WASM hosts export
`check_engine_temporal_read_shape_json`,
`check_engine_temporal_page_shape_json`, `check_engine_temporal_read_json` and
`check_engine_temporal_page_json`; their signatures and result rules belong to
that contract. Both hosts call the same runtime checker. Ordinary ABI1.2
admission remains under its original profile, and WASM retains its independent
transport bound. Compiler source-guard metadata and buffered SQL express host
obligations; native full-source validation, snapshot/security behavior and
execution authority remain Truss/host responsibilities. Module-map adoption
establishes source ownership and lexical inventory, not native, feature-union,
package or release qualification.

**Integration Owners**: UMF document interpretation -> `weft-model` owning-version reader, consumed through `weft-core`; Databricks physical translation -> `weft-databricks`; PostgreSQL physical translation -> `weft-postgresql`; Python/browser translation -> their thin wrappers. External execution, original public UMF receipts, native source guards and authority/ACK admission belong to the caller host, not these compiler packages.

**Construction Policy**: `weft-runtime` registers explicitly compiled features; request backend ID/version/profile selects registered code. A SQL expression MUST NOT choose or silently switch a backend. Existing library consumers may construct their own Registry through CONTRACT-002.

**Boundary Check**: `python3 scripts/checks/check-module-boundaries.py`; its actual `cargo metadata --locked --offline --no-deps` graph MUST match every named workspace member, permitted workspace edges and exact manifest paths, refuse unknown local dependencies and cycles. Use this command locally, in `.githooks/pre-commit` (opt-in installation with `git config core.hooksPath .githooks`) and CI. `python3 tests/module-boundaries/check.py` MUST demonstrate a real allowed Cargo edge, a real forbidden core-to-adapter edge and Rust compiler refusal of private symbol access. Rust visibility owns symbol access; this checker does not claim AST-level within-crate responsibility checks. Such checks, target semantics and external dependency behavior remain explicit semantic review obligations. New workspace edges/members require reviewed map changes, not an expanded debt baseline.


## Conditional result-refinement boundary

CONTRACT-010 defines an optional pure conformance checker over the actual typed
CQP and independently captured host values. The core owns relational semantics
and conditional result comparison; backend adapters provide only their actual
validated per-use column selections. No imported plan or generated SQL supplies
the reference computation. The helper performs no database/network I/O or policy
evaluation and grants no native authority. Native hosts still own source/caller/
current-cut admission, genuine and complete input custody, statement/result
capture, retention and guarded release. This adds a conformance consumer within
the existing pure-core/host boundary, not a connection or public query executor.

## Generated ORM build/execution separation

Weft's compiler composition, currently named `weft-runtime`, is a tooling library;
its name does not make it part of a generated ORM deployment. The build consumes
pinned UMF/bindings and emits target-specific executable programs, closed
composition templates, exact codecs and ABI/provenance metadata. UMF composes
those outputs with its generated API; Batten hosts execute through public ports.

Deployed generated execution MUST NOT import/link compiler frontend, model
resolution, generic backend SQL lowering or compiler-backed prepared operations.
A qualified generated executor may select/compose build-generated fragments and
bind inputs within the admitted algebra; no wrapper may duplicate handwritten SQL
semantics or disguise the general compiler as a binder. The generated algebra
retains dynamic typed expression composition without a manually captured query set.

Artifact/runtime ABI is independent of compiler embedding and hosting identity.
Local macOS/Linux, Databricks Apps and Workers share operation meaning but qualify
their own driver/ABI, native custody and resource budgets. No full compiler
PyEmscripten port is a prerequisite for the ordinary ORM Workers profile.
An explicit new-model upload/authoring capability may carry the compiler; it
verifies and admits new output before execution and is never a runtime fallback.
