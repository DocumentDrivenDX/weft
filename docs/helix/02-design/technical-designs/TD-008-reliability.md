---
ddx:
  id: TD-008
  type: technical-design
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: US-008
      kind: informed_by
    - id: SD-004
      kind: informed_by
    - id: ADR-001
      kind: informed_by
    - id: ADR-002
      kind: informed_by
    - id: CONTRACT-003
      kind: informed_by
---

# TD-008: Reproducible compiler qualification

**Story:** [[US-008-reliability]]. **Parent solution:** [[SD-004-conformance-evolution]].

## Technical Approach

Realize US-008-AC1–AC3. US-008-AC6 and AC7 stay open: their evidence cites scripts that no longer exist, and an owner question decides whether to drop them, narrow them to checks that run, or build the scripts. The pure Rust compiler receives explicit
requests; only host tools perform IO and read environment or configuration.

## Component Changes and Boundaries

R1 bounds runtime stdin to CONTRACT-003 request bytes plus one sentinel before
UTF-8 parsing. Catalog keeps retained input and parsed meaning inseparable;
callers receive only shared input slices. Re-preparation is required after changes.
R2 adds a reviewed package/type/API/construction/integration ownership map and
checks actual Cargo dependency metadata, unknown packages/edges and cycles.
Rust visibility enforces private state. Semantic intra-crate coupling remains a
named review obligation; the package checker cannot prove semantic independence.
Local, pre-commit and CI invoke the same boundary check.

## Interfaces and Security

CONTRACT-003 owns CLI/compiler boundaries; CONTRACT-007 retains closed security
activation. Credentials/native authorization stay with separately invoked native
hosts. No new service/SLO or database provisioning is included.

## Testing

STP-008 allocates exact outcome rows. Each executable covering test must cite its
AC ID. Broken controls use the real checker, including deletion and forbidden
edges/cycles.

## Trade-offs, Migration and Rollback

Catalog encapsulation intentionally breaks mutable public-field callers; migrate
them to inputs() and explicit preparation. Runtime input growth is capped at the
contract boundary. No database migrations.
Revert a failing chunk or decline qualification; never relabel historical evidence.
B-009 defines ordered paths/commands and review gates. Platform release matrix and
native production qualification remain open questions.

## R2 implemented module ownership boundary

The repository map [module-boundaries.json](../module-boundaries.json) assigns responsibility, retained types/public declarations, construction and integration ownership to all eleven workspace packages. Core owns semantic preparation, exact literals and blocked simulation; backend packages consume core ports, runtime constructs registrations, and Python/WASM hosts call runtime. The original B001 spike and probe packages remain separate test-owned islands. The direct-edge allowlist includes external, optional and dev dependencies; unexpected edges, packages, source files or public declarations refuse. Internal workspace edges must form a DAG, even when each edge is individually allowed.

`bun run modules:check` executes the same Cargo metadata check and negative controls locally, from `.githooks/pre-commit`, and in CI. Install the hook with `git config core.hooksPath .githooks`; a checkout without that local setting still has the documented command and CI gate. Cargo is selected through an explicit executable handle (`WEFT_CARGO`). The checker consumes real manifests with locked/offline metadata. It does not infer imports from grep or claim a complete Rust type-level or intra-core architecture proof: public declaration inventory is a conservative lexical ownership check. Renames, added surface, dependencies or packages require an explicit reviewed map update.

Fifteen test cases exercise allowed edges, forbidden optional edges, unowned and missing packages, cycles with otherwise allowed edges, added/removed public types, new sources, actual file-scanner bypass forms, unsupported visibility forms, same-name source substitution through real Cargo metadata, directory symlink refusal, const-unsafe API identity and all JavaScript dependency groups. Explicit Rust #[path] references, including raw literals and comments, are lexically inventoried and must resolve inside the checkout. Canonical manifest/path ownership and direct dependency source/version/alias/target/features are checked. Browser wrapper and host-tooling entries own construction and integration with automated file inventories and explicit manual import/semantic review; generated browser dist files are excluded from source ownership. A documented map alone is insufficient evidence; the actual repository check must also pass.
