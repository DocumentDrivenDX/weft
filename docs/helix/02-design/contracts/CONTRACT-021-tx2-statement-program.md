---
ddx:
  id: CONTRACT-021
  type: contract
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: CONTRACT-019
      kind: informed_by
    - id: weft.architecture
      kind: informed_by
---

# CONTRACT-021: `tx/2` statement program (`weft.tx2-program/0.1`, experimental)

Weft lowers the effects of an admitted `umf.actions.tx/2` action to an ordered list of
PostgreSQL 18 statements, each returning one status row. The host runs them in its own
transaction and stops at the first status that is not `ok`. Weft owns the statements; UMF's
`actions/tx2/interpret` owns what the rows mean (UMF SD-038 B2, SD-911, CONTRACT-911
"Decision functions"). Nothing is computed between statements.

The profile lowers `insert` (`on_conflict` `reject`, `skip`, `update`), `assert` by `where`
and `limit` or by `key`, and `set` and `delete` by exact `key`. Every other effect, `merge`,
selector `set` and `delete`, `emit`, `read` and `patch` is refused. Only the PostgreSQL tests
named under "Tests" run in CI; the profile is experimental.

## Request

```json
{
  "version": "weft.tx2-program/0.1",
  "target": "postgresql18",
  "binding": {"schema": "app", "tables": [{"logical": ["entries"], "native": "entries", "key": ["id"],
    "columns": [{"logical": "id", "native": "id", "carrier": "string", "nullable": false}]}]},
  "primaryKeys": {"entries": "entries_pkey"},
  "action": {"id": "submitEntry", "effects": []}
}
```

- `action` is the `admitted` object of `actions/tx2/admit`. A record reference is a name, matched to a
  table whose `logical` is that one name, or `{module, element}`.
- `binding.tables` are the `raw_read` table bindings (logical names, native names, carriers, key).
  A `schema` qualifies every table; `null` leaves them on the search path.
- `primaryKeys` names the primary-key constraint of each table an `insert` targets. An insert
  into a table without one is refused, because Weft declares the conflict refusal for it.

A value is a scalar or `{"input": name}`. A composite key is an object of the key fields.

## Response

`{version, status: "compiled", target, action, statements, refusals}`. A refused request has
`status: "blocked"` and `diagnostics`.

- `statements[i]` is `{effect, index, kind, sql, parameters}`, in the effects' order. `sql` uses
  `$n` placeholders. Each `parameters[n-1]` is `{id, source, carrier, nullable}` with `source`
  `{kind: "input", name}` or `{kind: "literal", value}`. The statement returns one row with one
  column, `status_row`, a `jsonb` object. The host passes it to `interpret` unchanged.
- `refusals` maps each insert's primary-key constraint to `{code: "key_conflict", message}`. The
  host puts it in `failure.refusals` with the SQLSTATE and constraint name of a native failure.

## Status rows

Every row carries `effect`, the effect's `id`, and `status`.

| Effect | Row | Statement |
| --- | --- | --- |
| `insert` | `statuses: [{key, status}]` in input order; `inserted`, `exists` (`skip`), `updated` (`update`). `key` is the scalar key, or an object for a composite key | one `INSERT` in a data-modifying CTE with no `RETURNING`, so a new row that the select rule hides is still inserted; the statuses come from reading the table in the statement's snapshot |
| `assert` | `matched`, `met`; `status` is `denied` when the counts differ, `limit_exceeded` above `limit`, `expect_unmet` when `expect` fails and `on_unmet` is not `report`, otherwise `ok` (with `met: false` when reported) | one `SELECT` of at most `limit + 1` matches in key order, `FOR UPDATE`, and a plain count of the same matches (see "Row rules and refusals") |
| `set`, `delete` | `changed`, 0 or 1; `expect_unmet` when `changed` is outside `expect`, otherwise `ok` | one `UPDATE` or `DELETE` by key with `RETURNING 1` |

Row rules apply to every statement, because each runs as the caller's role. Weft does not
weaken or route around them.

## Row rules and refusals

- **Assert.** The locking `SELECT ... FOR UPDATE` (SD-911) drops a row that the select rule shows and the update rule
  hides. Each assert statement therefore also counts the rows the person can see, with the same predicate and limit.
  If the two counts differ, the statement does not answer: its row is `{effect, status: "denied", sqlstate: "42501"}`.
  SQL cannot raise a chosen SQLSTATE without creating objects, so the host turns that row into a native failure for
  that effect, `failure: {sqlstate: "42501"}`, and passes no row for it to `interpret`, which classifies it `denied`.
  An unmodified `denied` row is not a valid `interpret` status, so a host that forgets the step fails closed. The row
  leaks nothing the person cannot already see. The role needs the `UPDATE` privilege on the asserted table.
- **Insert, `skip`.** A conflict with a row the person's select rule hides is skipped and reported `inserted`. This is an
  accepted trade-off of confidentiality over accuracy: reporting `exists` or refusing would reveal a row the person
  cannot see, so the row, the outcome and the stored receipt can carry a false `inserted`.
- **Insert, `update`.** A conflict with a hidden row is refused by PostgreSQL with SQLSTATE 42501, which is `denied`.
- **Insert keys.** The key in `statuses` echoes the input: text for string, uuid, date, timestamp and bits128 carriers,
  a number for integer and decimal, a boolean for boolean.

## Known limits

- A key repeated among the rows of one `insert` with `on_conflict: update` is a native failure, SQLSTATE 21000, which
  `interpret` classifies `failed`. Weft cannot refuse it earlier because keys come from inputs. `skip` and `reject`
  handle repeats (`exists` and 23505).
- `set` and `delete` use `RETURNING 1`, which PostgreSQL checks against the select rule. Tests do not cover a
  `set` whose new row version the select rule hides.
- `on_unmet: report` is lowered for `assert` only. `set` and `delete` with it are refused.
- `assert` predicates lower `eq`, `ne`, `lt`, `lte`, `gt`, `gte`, `in`, `and`, `or`, `not`, `is_null` and
  `not_null`; `contains` and `exists` are refused. String ordering uses the `C` collation.

## Tests

`crates/weft-postgresql/tests/tx2_program.rs` checks the statements without a database.
`tests/tx2-program/check.py` runs them on PostgreSQL 18 as ordinary roles under row rules, in the
`postgres` job of `.github/workflows/ci.yml`. When `WEFT_TX2_INTERPRET` names an executable that runs
UMF's `actions/tx2/interpret` (one JSON request on standard input, one result on standard output), the
script also feeds every status-row sequence to it and checks the outcome and receipt record. CI does not
set it, so CI does not claim that check.
