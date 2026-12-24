---
ddx:
  id: US-012
  type: user-stories
  activity: frame
  status: draft
  authoring:
    home: repo
  links:
    - id: CONTRACT-021
      kind: informed_by
    - id: weft.prd
      kind: informed_by
---

# US-012: Lower a declared read set to one statement

**Priority:** Experimental. **Status:** Draft.

## Story

As a host author, I want Weft to lower one UMF read set (a tree of declared table
reads) to one PostgreSQL statement, so that I can serve the whole tree in one read
under each table's row policy, as the signed-in person, without a statement per node.

## Context

UMF owns what a read set means (CONTRACT-090 in the UMF repository). Weft owns the
physical statement. The host owns the connection, the person's role, execution and
publication. The statement returns one `jsonb` value, the raw result, which UMF's
`readSets/decode` turns into the response.

## Acceptance Criteria

- **US-012-AC1:** Given a UMF read set and its model, when it is lowered, then the
  result is one statement whose nodes each fetch `page + 1` rows (`page` is 1 for `one` and
  `optional`, so two rows reach the decoder) in the read's declared order, with child nodes joined by lateral
  subqueries on the parent row.
- **US-012-AC2:** Given each UMF database case with a `lowered` statement, when it is lowered, then the
  statement vector matches the stored vector and every member of the entry's
  oracle is a returned Field, a cursor key Field or a child node of the lowered
  node, with no more rows than the node's limit.
- **US-012-AC3:** Given a continuation, when it is lowered, then the statement runs
  only the node at the path, after the cursor's order tuple and for the cursor's
  parent tuple, and reports `parentVisible`.
- **US-012-AC4:** Given a model with a Field Weft cannot carry, when the read set is
  lowered, then the lowering is refused and no statement is produced; `float` and `binary`
  Fields lower to lowercase hex.

## Edge Cases

A parent the person cannot see produces no children. A page read whose order is not the complete Key is refused by table-operation admission.
