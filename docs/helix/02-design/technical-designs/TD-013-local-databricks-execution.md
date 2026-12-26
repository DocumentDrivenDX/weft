---
ddx:
  id: TD-013
  type: technical-design
  activity: design
  status: draft
  authoring:
    home: repo
  links:
    - id: TD-004
      kind: informed_by
    - id: US-004
      kind: informed_by
    - id: FEAT-002
      kind: informed_by
---

# TD-013: Run the Databricks output locally (experimental)

**Owner's decision:** "Ignore it and test locally." This note reads that as:
the US-004 wording stays as written, no paid Databricks environment is built, and
the Databricks output is tested locally. That reading is the lead's, not the
owner's words.

**Conclusion.** There is an honest local way, and it is narrow. Apache Spark
4.2 in local mode with open-source Delta Lake can execute much of the SQL the
Ashlar backend emits. A run proves that the open-source engine Databricks is
derived from accepts the statement and, on deterministic queries, returns the
rows Weft's independent expected values predict. It proves nothing about the
Databricks runtime, Unity Catalog security, host publication (US-004-AC4) or
performance. Everything below is experimental until a CI job runs it.

## What Weft already has

- Local target profiles: `spark4.0.1-delta4.0.0-candidate`
  (`crates/weft-databricks/src/local_spark4.rs`) and
  `spark4.2.0-delta4.4.1-candidate` (`local_spark42.rs`, JDK 21, Delta JAR
  SHA-256 pins, ANSI on, UTC, explicit `UTF8_BINARY`). Spark-only lowering
  emits unqualified builtins; managed profiles emit `system.builtin.*`
  (`current_scalar.rs`).
- Requests captured from a local Spark 4/Delta 4 publication run outside this
  repository (`tests/engine-catalog/README.md`). Recompiling them proves
  compiler custody only.
- No CI job runs any Spark engine. The nightly `native-probes` job in
  `.github/workflows/ci.yml` runs PostgreSQL probes; it is the model to copy.

## Emitted feature classes

| Feature class (where) | Spark 4.2 + Delta 4.4 | Differs on Databricks |
| --- | --- | --- |
| `COLLATE UTF8_BINARY` (19 files) | Supported since 4.0 | Byte order, same meaning. `UTF8_LCASE` is not emitted |
| Named markers `:p1` | Supported | Same syntax. Warehouse connectors bind types differently |
| `DECIMAL(38,s)`, `try_cast`, `try_sum`, `raise_error`, ANSI | Supported, ANSI on by default | Photon overflow and error text may differ; error codes are the probe target, not messages |
| VARIANT: `parse_json`, `variant_get`, `schema_of_variant`, `is_variant_null` (`candidate.rs`) | Supported since 4.0 | Same functions. Shredding and Photon paths are Databricks-only |
| `posexplode`, `from_json`, recursive CTE with `MAX RECURSION LEVEL` (`candidate/compound.rs`) | Recursive CTE needs 4.1 or later, so 4.0 cannot run it | Same syntax. Limits and plans may differ |
| `xxhash64` (7 files name it; no emitted `xxhash64(` call) | Not exercised | The name appears only in Rust identifiers and profile strings; the xxhash64 profile compiles to the same SQL as the base profile, so nothing here needs a hash probe |
| `approx_count_distinct(x, 0.05)` (`raw_aggregates.rs`) | HyperLogLog++ | Photon has its own implementation. Only the error bound can be checked, never exact counts |
| Delta `VERSION AS OF`, `UPDATE`, `DELETE`, `INSERT` (`raw_pages.rs`, `raw_action.rs`) | Supported by OSS Delta | Managed tables, liquid clustering and deletion-vector defaults differ |
| `WITH ... UPDATE` (`raw_bulk.rs`) | Unknown; the first probe decides | Unknown |
| `system.builtin.*` names (managed profiles) | Unknown in OSS Spark; Weft already avoids it for Spark profiles | Databricks resolves it |
| Three-part names `catalog`.`schema`.`table` | Only `spark_catalog` with Delta's catalog | Unity Catalog. The probe binding names `spark_catalog`; Weft never rewrites SQL |
| Unity vector search (`unity_search.rs`), Lakebase, grants, row filters, column masks | Not available | Databricks-only. Stays unclaimed |

## What a local run proves

1. The open-source engine accepts the statement under the pinned profile and
   settings (syntax, name resolution, types, ANSI errors).
2. On deterministic queries over fixture Delta tables, rows, types and
   multiplicity match Weft's independent expected values. This is US-004-AC1's
   shape on a local engine, not on Databricks.
3. Refusals that rely on `raise_error` fire with the expected error class.

## What it cannot prove

- Databricks runtime behaviour: Photon, warehouse release, function and
  collation library versions, connector type binding.
- Unity Catalog security: grants, row filters, column masks, managed tables,
  lineage. Local fixtures are not security admission (CONTRACT-003).
- US-004-AC4: host publication, delegation and authority checks. These belong
  to the host, and no local engine stands in for them.
- Performance, concurrency and approximate-count accuracy beyond the bound.

US-004 therefore stays unmet. The local result is recorded as experimental
evidence for the open-source engine, never as Databricks qualification.

## Lighter engines considered

The owner asked: "Have we use something lighter weight than spark such as
duckdb?" The answer is no, and DuckDB would not run what Weft emits. Counts
below are text matches in the Rust sources of `crates/weft-databricks/src`,
not counts of emitted SQL statements.

DuckDB cannot run the output as emitted:

- Identifiers are backtick-quoted (`quote` in
  `crates/weft-databricks/src/binding.rs`). DuckDB quotes with double quotes.
- `COLLATE UTF8_BINARY` appears 100 times. DuckDB has no collation by that name.
- `raise_error` appears 16 times. DuckDB does not have it under that name.
  The `xxhash64` name appears only in Rust identifiers and profile strings, and
  the emitted SQL contains no `xxhash64(` call, so it is not part of this
  argument.
- `try_sum` (2), `posexplode` (1), and the VARIANT functions `parse_json` (6)
  and `variant_get` (2) have no DuckDB equivalent under these names.
- Delta `VERSION AS OF` appears 10 times, and DuckDB does not read Delta tables
  this way.
- The recursive query uses `MAX RECURSION LEVEL`, which DuckDB does not accept.

Where both engines accept a statement, ANSI arithmetic rules can still give
different results, for example on division by zero.

The other ways to use a lighter engine do not help:

- Translating the SQL into DuckDB's dialect first would test the translator, not
  Weft's output. Weft never rewrites its SQL, so that test proves little.
- A syntax-only parse with a Python SQL parser in Databricks mode adds little
  over the existing tests. It never executes, never checks results, and does not
  know every function.

Spark 4.2 in local mode stays the chosen engine. It costs a 430 MB download and
Java. If the owner later asks for a build, the first step is one by-hand run on a
developer machine. A scheduled job follows only if that run finds real
differences.

## Slices

The owner's decision on building the local Spark probe: "Design only for now".
L1 and L2 stay unbuilt until the owner asks for them. Merging this note does not
start them. If the owner asks, the first step is a by-hand run of Spark 4.2 on a
developer machine, before any CI job.

**L1, probe harness (nightly, experimental).** A new nightly job next to
`native-probes`. It pins `pyspark==4.2.0` and `delta-spark==4.4.1` with pip
hashes, uses JDK 21 from the runner, and verifies the Delta JAR hashes in
`local_spark42.rs` before running any SQL. It builds the wheel, compiles a corpus
of at most 20 existing requests (`tests/spark-pages`, the Spark 4 requests in
`tests/engine-catalog`, raw reads and actions), creates fixture Delta tables in
a temporary directory, executes each statement once, and writes a JSON receipt
to the job's temp directory. A statement fails if it does not parse, does not
resolve, or does not raise the expected error. The table above names the
statements whose outcome is unknown so that the first run decides them.

**L2, result parity.** For the deterministic L1 statements, compare result bags
with the independent expected values already in the Rust tests and fixtures.
Add the approximate-count bound check.

**Unclaimed.** Managed-profile SQL that needs `system.builtin` or Unity Catalog
names (unless L1 shows OSS Spark accepts it), vector search, Lakebase, AC4 and
all security behaviour.

## CI cost estimate

The `pyspark` 4.x distribution is about 430 MB, Delta JARs about 7 MB, and JDK
21 is already on `ubuntu-24.04` runners. A pip cache keyed on the pins avoids
repeat downloads. The wheel build takes the same 8 to 12 minutes as
`native-probes`. Session start takes under a minute, and 20 small statements
take a few minutes. Expected total: 15 to 25 minutes per night on one runner,
with a 45-minute timeout. It runs nightly only, never on pull requests, and it
generates no load beyond one local JVM.
