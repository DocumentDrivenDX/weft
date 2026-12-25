---
ddx:
  id: CONTRACT-008
  type: contract
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: US-008
      kind: informed_by
    - id: TD-008
      kind: informed_by
    - id: ADR-001
      kind: informed_by
---

# CONTRACT-008: Reliability runner

**Type:** Dropped interface. **Owner:** Weft owner.

## Dropped Scope

Weft has no standalone reliability runner. It also has no source-mutation
experiment CLI, no runner configuration protocol, no diagnostic event/OTLP export
format and no bounded diagnostic retrieval protocol. No Weft interface provides
any of them, and nothing in this repository may cite this contract as normative.

## Surviving Qualification

Bounded qualification outcomes are owned by their own checks: the Rust property and
resource tests under `tests/qualify-and-evolve/`, the module-boundary checks, and
CI. US-008 acceptance criteria and TD-008 name them.
