"""Exercise the Weft example against a disposable PostgreSQL 18 instance.

Requires an installed Weft wheel and psycopg 3. Select the test server with the
standard libpq environment variables or WEFT_NATIVE_DSN in CI. The stand-in routines and all test data
are created inside a transaction that is rolled back.
"""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from unittest.mock import patch

import psycopg
from psycopg import sql

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples"))
import truss_host


def request(operation, **fields):
    return {
        "protocol": "truss-host/0.3", "operation": operation,
        "input": {"release": {"manifest_base64": "eyJyZWxlYXNlSWQiOiJleGFtcGxlIn0="}, **fields},
    }


def compile_program(operation, **fields):
    return json.loads(truss_host.weft.call_truss_host_json(
        f"compile_truss_{operation.replace('.', '_')}_json",
        json.dumps(request(operation, **fields)),
    ))["program"]


def one(connection, sql, params=None):
    return connection.execute(sql, params).fetchone()[0]


def execute_statement(connection, statement, prefix=""):
    with psycopg.RawCursor(connection) as cursor:
        return cursor.execute(
            prefix + statement["sql"], [p["value"] for p in statement["params"]],
        ).fetchone()[0]


def closure_checks(connection):
    connection.execute("SET LOCAL search_path TO pg_catalog, pg_temp")

    def definition(signature):
        return one(connection, "SELECT pg_get_functiondef(%s::regprocedure)", ("truss." + signature,))

    signatures = ("graph_changes(text, text, text)", "graph_changes_answer(text, oid)")
    definitions = [definition(signature) for signature in signatures]
    fixed = {
        "routine": "graph_changes_answer",
        "digests": [{"signature": signature, "sha256": hashlib.sha256(body.encode()).hexdigest()}
                    for signature, body in zip(signatures, definitions)],
        "relations": ["truss.select"], "functions": ["pg_catalog.int4eq(integer, integer)", "truss.check(integer)"],
        "operators": ["pg_catalog.=(integer, integer)", "pg_catalog.=(text, text)", "pg_catalog.<(text, text)"],
    }
    connection.execute("SET LOCAL search_path TO truss, public")
    assert definition(signatures[1]) != definitions[1]
    fields = {
        "entries": [], "baseline": {"routines": [], "implicit": [], "acl": {}},
        "reader_roles": [], "writer_roles": [], "fixed_body": fixed,
    }
    program = compile_program("graph.closure.inspect", **fields)
    assert "setup" not in program
    routine_rows = json.loads(execute_statement(connection, program["statements"][2]))
    assert {row[2]: row[3] for row in routine_rows} == {
        digest["signature"]: digest["sha256"] for digest in fixed["digests"]
    }
    assert one(connection, "SHOW search_path") == "truss, public"
    result = truss_host.execute(connection, request("graph.closure.inspect", **fields))
    assert result["value"]["passed"], result

    # The reader sees rows inherited from a table outside its fixed body.
    with connection.transaction(force_rollback=True):
        connection.execute("""
            CREATE TABLE public.extra () INHERITS (truss."select");
            INSERT INTO public.extra VALUES (1);
        """)
        assert one(connection, "SELECT * FROM truss.graph_changes_answer('', 0::oid)") == "1"
        result = truss_host.execute(connection, request("graph.closure.inspect", **fields))
        assert result["value"]["problems"] == ["truss.select: not a plain table"], result

    # Checks the catalog joins and catches different bodies, disallowed
    # references, missing tables, and RLS independently.
    connection.execute('ALTER TABLE truss."select" ENABLE ROW LEVEL SECURITY')
    connection.execute("""
        CREATE TABLE truss.other_owner (n integer);
        ALTER TABLE truss.other_owner OWNER TO pg_database_owner;
        CREATE TABLE truss.partitioned (n integer) PARTITION BY LIST (n);
        CREATE TABLE truss.leaf PARTITION OF truss.partitioned DEFAULT;
        CREATE TABLE truss.policy_only (n integer);
        CREATE POLICY probe_policy ON truss.policy_only USING (true);
        CREATE TABLE truss.rule_only (n integer);
        CREATE RULE probe_rule AS ON DELETE TO truss.rule_only DO INSTEAD NOTHING;
        CREATE VIEW truss.view_only AS SELECT n FROM truss."select";
    """)
    fixed["digests"][0]["sha256"] = "0" * 64
    fixed["relations"] = ["truss.select", "truss.missing", "truss.policy_only",
                          "truss.rule_only", "truss.view_only", "truss.other_owner",
                          "truss.partitioned", "truss.leaf"]
    fixed["operators"].remove("pg_catalog.<(text, text)")
    result = truss_host.execute(connection, request("graph.closure.inspect", **fields))
    assert result["value"]["problems"] == [
        "graph_changes(text, text, text): fixed definition differs",
        "graph_changes_answer: uses pg_catalog.<(text, text)",
        "truss.leaf: not a plain table",
        "truss.missing: not a plain table",
        "truss.other_owner: not a plain table",
        "truss.partitioned: not a plain table",
        "truss.policy_only: not a plain table",
        "truss.rule_only: not a plain table",
        "truss.select: not a plain table",
        "truss.view_only: not a plain table",
    ], result
    assert one(connection, "SHOW search_path") == "truss, public"

    connection.execute("CREATE FUNCTION truss.graph_changes_answer(text) RETURNS text LANGUAGE sql AS 'SELECT $1'")
    result = truss_host.execute(connection, request("graph.closure.inspect", **fields))
    assert "graph_changes_answer: no fixed body" in result["value"]["problems"], result


def savepoint_checks(connection):
    reset = request("graph.reset_positions")
    assert truss_host.execute(connection, reset) == {"outcome": "ok", "value": {"kind": "reset"}}
    digest = hashlib.sha256(b'{"releaseId":"example"}').hexdigest()
    assert one(connection, "SELECT current_setting('truss.runtime_digest')") == digest
    assert one(connection, "SELECT count(*) FROM truss.reset_log") == 1

    run_sql = psycopg.RawCursor.execute
    release_failed = False

    def fail_release(cursor, sql, *args, **kwargs):
        nonlocal release_failed
        if sql == "RELEASE SAVEPOINT weft_operation" and not release_failed:
            release_failed = True
            raise psycopg.errors.LockNotAvailable()
        return run_sql(cursor, sql, *args, **kwargs)

    with patch.object(psycopg.RawCursor, "execute", fail_release):
        result = truss_host.execute(connection, reset)
        assert (result["class"], result["sqlstate"]) == ("native", "55P03"), result
        assert "transaction_unusable" not in result
    assert one(connection, "SELECT count(*) FROM truss.reset_log") == 1

    cause = KeyboardInterrupt()
    def interrupt_savepoint(cursor, sql, *args, **kwargs):
        result = run_sql(cursor, sql, *args, **kwargs)
        if sql == "SAVEPOINT weft_setup":
            raise cause
        return result

    with patch.object(psycopg.RawCursor, "execute", interrupt_savepoint):
        try:
            truss_host.execute(connection, reset)
        except KeyboardInterrupt as found:
            assert found is cause and found.transaction_unusable
        else:
            raise AssertionError("SAVEPOINT interrupt was lost")

    connection.execute("SET LOCAL weft_test.reset_result = '{}'")
    result = truss_host.execute(connection, reset)
    assert result["class"] == "execution_obligation", result
    assert one(connection, "SELECT count(*) FROM truss.reset_log") == 1
    assert one(connection, "SELECT current_setting('truss.runtime_digest')") == digest

    # Fail setup after it writes its local setting. A successful rollback
    # preserves the previous value and no operation statement is executed.
    connection.execute("SET LOCAL truss.runtime_digest = 'before'")
    dispatch = truss_host.weft.call_truss_host_json

    with patch.object(truss_host.weft, "call_truss_host_json", wraps=dispatch) as binding:
        def fail_setup(name, payload):
            response = json.loads(dispatch(name, payload))
            response["program"]["setup"]["sql"] = "SELECT truss.failing_setup($1::pg_catalog.text)"
            return json.dumps(response)

        binding.side_effect = fail_setup
        result = truss_host.execute(connection, reset)
        assert (result["class"], result["sqlstate"]) == ("native", "22023"), result
        assert binding.call_count == 1
    def unknown_obligation(name, payload):
        response = json.loads(dispatch(name, payload))
        response["program"]["obligations"].append("unknown")
        return json.dumps(response)

    with patch.object(truss_host.weft, "call_truss_host_json", side_effect=unknown_obligation):
        assert truss_host.execute(connection, reset)["message"] == "Unknown program obligation"
    assert one(connection, "SELECT current_setting('truss.runtime_digest')") == "before"
    assert one(connection, "SELECT count(*) FROM truss.reset_log") == 1


def stream_checks(connection):
    program = compile_program("graph.changes", after=None)
    statement = program["statements"][0]
    plan = execute_statement(connection, statement, "EXPLAIN (FORMAT JSON, COSTS OFF) ")[0]["Plan"]
    assert plan["Node Type"] == "Function Scan" and "Plans" not in plan, plan

    received = []
    changes = request("graph.changes", after=None)
    result = truss_host.execute(connection, changes, received.append)
    assert result == {"outcome": "ok", "value": {
        "kind": "changes", "position": "P", "parts": "2", "items": "2",
    }}, result
    assert [item["node"]["key"][0]["text"] for item in received] == ["z", "a"]

    # Reject the second row while libpq still owns a live result stream.
    connection.execute("SET LOCAL weft_test.bad_row = 'on'")
    seen = []
    check_row = truss_host.weft.check_truss_graph_changes_row_json
    with patch.object(truss_host.weft, "check_truss_graph_changes_row_json", wraps=check_row) as binding:
        def observe(*args):
            assert connection.info.transaction_status == psycopg.pq.TransactionStatus.ACTIVE
            return check_row(*args)

        binding.side_effect = observe
        result = truss_host.execute(connection, changes, seen.append)
        assert result["class"] == "execution_obligation", result
        assert "transaction_unusable" not in result
        assert binding.call_count == 2 and len(seen) == 1
    assert one(connection, "SELECT 1") == 1
    connection.execute("SET LOCAL weft_test.bad_row = 'off'")

    def late_error(cursor, sql, params, **kwargs):
        yield ('{"position":"P","parts":"0","items":"0"}',)
        raise psycopg.errors.LockNotAvailable()

    with patch.object(psycopg.RawCursor, "stream", late_error):
        result = truss_host.execute(connection, changes, received.append)
        assert result == {
            "outcome": "refused", "code": "busy", "detail": {"message": "55P03"},
        }, result

    def stop(item):
        # Even if a caller raises an error from psycopg, keep that same error.
        raise cause

    cause = psycopg.ProgrammingError("stop")
    try:
        truss_host.execute(connection, changes, stop)
    except psycopg.ProgrammingError as found:
        assert found is cause and not hasattr(found, "transaction_unusable")
    else:
        raise AssertionError("Caller error was lost")
    assert one(connection, "SELECT 1") == 1

    run_sql = psycopg.RawCursor.execute

    def fail_rollback(cursor, sql, *args, **kwargs):
        if sql == "ROLLBACK TO SAVEPOINT weft_operation":
            raise psycopg.OperationalError("cleanup failed")
        return run_sql(cursor, sql, *args, **kwargs)

    with patch.object(psycopg.RawCursor, "stream", late_error), patch.object(
        psycopg.RawCursor, "execute", fail_rollback
    ):
        result = truss_host.execute(connection, changes, received.append)
        assert result == {
            "outcome": "refused", "code": "busy", "detail": {"message": "55P03"},
            "transaction_unusable": True,
        }, result


def legacy_cleanup_failure(connection):
    dispatch = truss_host.weft.call_truss_host_json
    compiled = compile_program("graph.closure.inspect", entries=[], reader_roles=[], writer_roles=[],
                               baseline={"routines": [], "implicit": [], "acl": {}})
    compiled["statements"][0]["sql"] = "SELECT 1/0"
    run_sql = psycopg.RawCursor.execute

    def binding(name, payload):
        if name.startswith("compile_"):
            return json.dumps({"program": compiled})
        return '{"program":{}}'

    def fail_rollback(cursor, sql, *args, **kwargs):
        if sql == "ROLLBACK TO SAVEPOINT weft_operation":
            raise psycopg.OperationalError("cleanup failed")
        return run_sql(cursor, sql, *args, **kwargs)

    with connection.transaction(force_rollback=True):
        with patch.object(truss_host.weft, "call_truss_host_json", binding), patch.object(
            psycopg.RawCursor, "execute", fail_rollback
        ):
            result = truss_host.execute(connection, request("graph.closure.inspect"))
            assert (result["class"], result["sqlstate"]) == ("native", "22012"), result
            assert result["transaction_unusable"]


def setup_without_transaction_id(connection):
    with connection.transaction(force_rollback=True):
        connection.execute("SET TRANSACTION READ ONLY")
        setup = compile_program("graph.changes", after=None)["setup"]
        connection.execute("SAVEPOINT setup_probe")
        digest = execute_statement(connection, setup)
        connection.execute("RELEASE SAVEPOINT setup_probe")
        connection.execute("SAVEPOINT later_probe")
        connection.execute("ROLLBACK TO SAVEPOINT later_probe")
        assert one(connection, "SELECT current_setting('truss.runtime_digest')") == digest
        assert one(connection, "SELECT pg_current_xact_id_if_assigned() IS NULL")



def records_read_checks(connection):
    def compile_read(**fields):
        return json.loads(truss_host.weft.compile_truss_records_read_json(
            json.dumps(request("records.read", **fields)),
        ))["program"]

    def read(**fields):
        program = compile_read(**fields)
        statement = program["statements"][0]
        assert statement["sql"] == prepared_sql
        assert all(param["family"] == "text" for param in statement["params"])
        execute_statement(connection, program["setup"])
        cell = one(connection, sql.SQL("EXECUTE weft_records_read ({})").format(
            sql.SQL(", ").join(sql.Literal(param["value"]) for param in statement["params"]),
        ))
        assert len(cell.encode("utf-8")) <= 8 * 1024 * 1024
        return json.loads(truss_host.weft.check_truss_records_read_json(
            json.dumps(program), json.dumps({"statements": [{"rows": [[cell]]}]}),
        ))

    def snapshot():
        connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")

    with connection.transaction():
        connection.execute("""
            CREATE SCHEMA truss;
            CREATE TABLE truss.graph_copy_item (
                kind text, type_id integer, key_bytes bytea,
                key_sha256 bytea GENERATED ALWAYS AS (sha256(key_bytes)) STORED,
                live boolean NOT NULL DEFAULT true, object_id bigint, edge_id bigint, item text,
                PRIMARY KEY (kind, type_id, key_sha256)
            );
            CREATE TABLE truss.object (
                id bigint, type_id integer, props jsonb, PRIMARY KEY (id, type_id)
            );
            CREATE TABLE truss.object_key_bucket (
                object_id bigint, type_id integer, key_num integer, key_bytes bytea,
                UNIQUE (object_id, type_id, key_num)
            );
            CREATE TABLE truss.edge (
                id bigint PRIMARY KEY, rel_type_id integer,
                source_id bigint, source_type integer, target_id bigint, target_type integer
            );
        """)
    try:
        program = compile_read()
        assert program["max_rounds"] == 2
        assert program["obligations"] == ["text_results", "transaction_setup", "operation_savepoint"]
        [statement] = program["statements"]
        prepared_sql = statement["sql"]
        types = ", ".join("text" for _ in statement["params"])
        connection.execute(f"PREPARE weft_records_read ({types}) AS {prepared_sql}")
        assert read()["code"] == "unsupported_profile"
        with connection.transaction():
            snapshot()
            assert read()["value"] == {"records": [], "continuation": None}

        connection.execute("""
            INSERT INTO truss.object VALUES (1, 7, '{}'), (2, 7, '{}'), (3, 8, '{}');
            INSERT INTO truss.object_key_bucket VALUES
                (1, 7, 1, decode('61', 'hex')), (2, 7, 1, decode('62', 'hex')), (3, 8, 1, decode('63', 'hex'));
            INSERT INTO truss.edge VALUES (10, 9, 1, 7, 2, 7);
            INSERT INTO truss.graph_copy_item (kind, type_id, key_bytes, object_id, edge_id, item) VALUES
                ('node', 7, decode('61', 'hex'), 1, NULL, '{}'),
                ('node', 7, decode('62', 'hex'), 2, NULL, '{}'),
                ('link', 9, decode('63', 'hex'), 3, 10, '{}');
            -- This tombstone sorts between the two live node keys.
            INSERT INTO truss.graph_copy_item (kind, type_id, key_bytes, live, item)
            VALUES ('node', 7, decode('65', 'hex'), false, '{}');
        """)
        with connection.transaction():
            snapshot()
            first = read(limit="1")["value"]
            assert first["records"] == [{
                "kind": "link", "typeId": "9", "itemKey": "63", "props": "{}", "item": "{}",
                "bucketKey": "63", "sourceKey": "61", "targetKey": "62",
            }]
            second = read(limit="1", continuation=first["continuation"])["value"]
            third = read(limit="1", continuation=second["continuation"])["value"]
            assert [page["records"][0]["itemKey"] for page in [second, third]] == ["62", "61"]
            assert third["continuation"] is None

        with connection.transaction():
            snapshot()
            assert read(continuation=first["continuation"])["code"] == "snapshot_changed"

        connection.execute("INSERT INTO truss.object_key_bucket VALUES (3, 8, 2, decode('64', 'hex'))")
        with connection.transaction():
            snapshot()
            assert read()["class"] == "execution_obligation"
        connection.execute("DELETE FROM truss.object_key_bucket WHERE object_id = 3")
        with connection.transaction():
            snapshot()
            assert read()["class"] == "execution_obligation"
        connection.execute("""
            INSERT INTO truss.object_key_bucket VALUES (3, 8, 1, decode('63', 'hex'));
            UPDATE truss.graph_copy_item SET item = repeat('x', 5 * 1024 * 1024)
            WHERE object_id IN (2, 3);
        """)
        with connection.transaction():
            snapshot()
            bounded = read(limit="3")["value"]
            assert [record["itemKey"] for record in bounded["records"]] == ["63"]
            assert len(bounded["records"][0]["item"]) == 5 * 1024 * 1024
            assert bounded["continuation"]
            tail = read(limit="3", continuation=bounded["continuation"])["value"]
            assert [record["itemKey"] for record in tail["records"]] == ["62", "61"]
            assert tail["continuation"] is None
        connection.execute("UPDATE truss.graph_copy_item SET item = repeat('x', 9 * 1024 * 1024) WHERE kind = 'link'")
        with connection.transaction():
            snapshot()
            assert read()["code"] == "record_too_large"
    finally:
        connection.execute("DROP SCHEMA truss CASCADE")

# --- Stored-record audit bridge (CONTRACT-020 sections 14.7 and 14.8) -------------------

# The exact UMF pin and the five engine resource paths the audit prepares against,
# mirroring weft_runtime::truss_graph::record_check::{PINNED_UMF_REV, ENGINE_RESOURCES}.
UMF_PINNED_REV = "554679eb508367c4449ff989718ee335322b27f4"
ENGINE_RESOURCES = [
    "spec/core/schema.json",
    "spec/core/semantic-type-reference.schema.json",
    "spec/core/extension-package.schema.json",
    "spec/metamodel/generated/core-constraints.json",
    "spec/metamodel/generated/domain-policy.json",
]


def umf_engine_resources():
    """The five pinned engine resource texts, resolved from cargo's own git checkout
    of the pinned revision — the same tree compiled into the wheel — with the same
    strictness as the checker's Rust tests: exactly one hit, and its HEAD is the pin
    itself. The engine digest-checks every text again at prepare time."""
    base = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo") / "git" / "checkouts"
    hits = [p for p in sorted(base.glob(f"umf-*/{UMF_PINNED_REV[:7]}")) if p.is_dir()]
    assert len(hits) == 1, f"expected exactly one cargo git checkout of umf rev {UMF_PINNED_REV} under {base}"
    root = hits[0]
    head = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True, text=True, check=True,
    ).stdout.strip()
    assert head == UMF_PINNED_REV, f"the checkout under {root} is not the pinned revision"
    return [(root / path).read_text(encoding="utf-8") for path in ENGINE_RESOURCES]


def _leb(number):
    out = bytearray()
    while True:
        byte = number & 0x7F
        number >>= 7
        out.append(byte | (0x80 if number else 0))
        if not number:
            return bytes(out)


def umf_key_hex(carriers):
    """Re-derive the UMFK1 v1 key-tuple hex the storage layer writes: prefix, LEB
    arity, then per component a tag, the LEB payload length and the payload. Only
    the carrier families this fixture's keys use are mirrored; anything else refuses
    loudly instead of guessing."""
    out = bytearray(b"UMFK1")
    out += _leb(len(carriers))
    for carrier in carriers:
        assert isinstance(carrier, dict) and len(carrier) == 1, "a carrier is exactly one typed wrapper"
        (wrapper, value), = carrier.items()
        if wrapper == "string":
            tag, payload = 4, value.encode("utf-8")
        elif wrapper == "integerToken":
            assert value == str(int(value)), "only canonical integer tokens are mirrored here"
            tag, payload = 2, str(int(value)).encode("ascii")
        elif wrapper == "boolean":
            tag, payload = 1, bytes([1 if value else 0])
        else:
            raise AssertionError(f"carrier family {wrapper} is outside this fixture's keys")
        out.append(tag)
        out += _leb(len(payload))
        out += payload
    return out.hex()


def bucket_hex(item_key_hex):
    """The transport spelling truss.object_key_bucket stores, hex-encoded. Deliberately
    not a hash: the SHA-256 of these bytes belongs to the guard column alone."""
    return ("umf-key-tuple-v1:hex:" + item_key_hex).encode("utf-8").hex()


def audit_identity_digest(kind, type_id, item_key):
    """SHA-256 over the UTF-8 bytes of kind|typeId|itemKey: the stable identity a
    finding names and the basis of sample selection. Page position never enters."""
    return hashlib.sha256(f"{kind}|{type_id}|{item_key}".encode("utf-8")).hexdigest()


# Ground truth for the four fixture identities, computed outside this file with od,
# sha256sum and plain modulo arithmetic over the ASCII preimage CONTRACT-020 §14.8
# defines — kind|typeId|itemKey, the item key in its stored UMFK1 hex spelling —
# reduced by taking the first eight digest bytes as a big-endian integer modulo
# every. Pasted as literals so the selection assertions ride values no helper here
# recomputes; the key-tuple spelling stays pinned by the known-answer vectors above.
AUDIT_SAMPLE_TRUTH = [
    {"kind": "node", "type_id": "1",
     "item_key": "554d464b3101040b66697273742d656e747279",   # note "first-entry"
     "digest": "0be8e19d373d67e931c1389425cd390623743449a8b94dd435362c354d76d7bb",
     "mod": {2: 1, 7: 6, 1_000_000: 965737}},
    {"kind": "node", "type_id": "1",
     "item_key": "554d464b3101040c7365636f6e642d656e747279",  # note "second-entry"
     "digest": "126e84a8380a503dc539c8ea80b21eeb78da8b60275da5eb1a6d51402f66652a",
     "mod": {2: 1, 7: 0, 1_000_000: 447165}},
    {"kind": "node", "type_id": "2",
     "item_key": "554d464b31010406757267656e74",             # tag "urgent"
     "digest": "851673c7983af58732dfc120dd61685654ea0813a2aa81d638c6cf76b60ede8a",
     "mod": {2: 1, 7: 2, 1_000_000: 736839}},
    {"kind": "link", "type_id": "3",
     "item_key": "554d464b310104086c696e6b2d6f6e65",          # link "link-one"
     "digest": "51543fe9e5b2d4dbb1bc91ae17443f3672124c0d0879dc4cc98eae381b4bd70c",
     "mod": {2: 1, 7: 3, 1_000_000: 490139}},
]


# Invented source document for this fixture: one ledger module holding a note record
# (required string key plus an absent-allowed body), a tag record, and a relationship
# whose association record is Relates. Structurally the shape the checker's own tests
# prove, renamed and trimmed to this fixture's needs; invented data only.
LEDGER_SOURCE_TEXT = (
    '{"umf":"0.10.0","id":"ledger-fixtures","vocabularies":{},"extensions":{},'
    '"modules":[{"id":"ledger","namespace":"ledger","extensions":{},"elements":['
    '{"id":"Note","name":"Note","kind":"record","members":[{"module":"ledger","element":"Note-title"},{"module":"ledger","element":"Note-body"}],"keys":[{"id":"note-key","name":"key","primary":true,"fields":[{"module":"ledger","element":"Note-title"}]}],"extensions":{}},'
    '{"id":"Note-title","name":"title","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},'
    '{"id":"Note-body","name":"body","kind":"field","scalarType":"string","nullability":"absent-allowed","cardinality":"one","extensions":{}},'
    '{"id":"Tag","name":"Tag","kind":"record","members":[{"module":"ledger","element":"Tag-label"}],"keys":[{"id":"tag-key","name":"key","primary":true,"fields":[{"module":"ledger","element":"Tag-label"}]}],"extensions":{}},'
    '{"id":"Tag-label","name":"label","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}},'
    '{"id":"Relates","name":"Relates","kind":"record","members":[{"module":"ledger","element":"Relates-id"}],"keys":[{"id":"relates-key","name":"key","primary":true,"fields":[{"module":"ledger","element":"Relates-id"}]}],"extensions":{}},'
    '{"id":"Relates-id","name":"id","kind":"field","scalarType":"string","nullability":"required","cardinality":"one","extensions":{}}'
    '],"relationships":[{"id":"note-tags","name":"note-tags","source":[{"module":"ledger","element":"Note"}],'
    '"target":[{"module":"ledger","element":"Tag","key":"tag-key"}],"sourceMultiplicity":{"min":0,"max":"*"},'
    '"targetMultiplicity":{"min":0,"max":"*"},"targetLifecycle":"independent","directed":true,'
    '"associationRecord":{"module":"ledger","element":"Relates"}}]}]}'
)


def ledger_context():
    """The prepared-catalog context this fixture drives: three types mapped onto the
    ledger module, one relationship pair, and the invented source document itself."""
    return {
        "types": [
            {"type_id": 1, "document_id": "ledger-docs", "module": "ledger", "element": "Note",
             "key": {"key_id": "note-key", "key_num": 1, "prop_ids": [11]},
             "props": [{"prop_id": 11, "element": "Note-title", "name": "title"},
                       {"prop_id": 12, "element": "Note-body", "name": "body"}]},
            {"type_id": 2, "document_id": "ledger-docs", "module": "ledger", "element": "Tag",
             "key": {"key_id": "tag-key", "key_num": 1, "prop_ids": [21]},
             "props": [{"prop_id": 21, "element": "Tag-label", "name": "label"}]},
            {"type_id": 3, "document_id": "ledger-docs", "module": "ledger", "element": "Relates",
             "key": {"key_id": "relates-key", "key_num": 1, "prop_ids": [31]},
             "props": [{"prop_id": 31, "element": "Relates-id", "name": "id"}]},
        ],
        "rels": [
            {"rel_type_id": 3, "document_id": "ledger-docs", "module": "ledger", "element": "Relates",
             "assoc": {"module": "ledger", "element": "Relates"},
             "endpoints": [{"source": {"module": "ledger", "element": "Note"},
                            "target": {"module": "ledger", "element": "Tag"}}]},
        ],
        "sources": {"ledger-docs": LEDGER_SOURCE_TEXT},
    }


def create_audit_store(connection):
    """The same stand-in store shape records_read_checks builds: the four tables
    records.read reads, invented rows only."""
    with connection.transaction():
        connection.execute("""
            CREATE SCHEMA truss;
            CREATE TABLE truss.graph_copy_item (
                kind text, type_id integer, key_bytes bytea,
                key_sha256 bytea GENERATED ALWAYS AS (sha256(key_bytes)) STORED,
                live boolean NOT NULL DEFAULT true, object_id bigint, edge_id bigint, item text,
                PRIMARY KEY (kind, type_id, key_sha256)
            );
            CREATE TABLE truss.object (
                id bigint, type_id integer, props jsonb, PRIMARY KEY (id, type_id)
            );
            CREATE TABLE truss.object_key_bucket (
                object_id bigint, type_id integer, key_num integer, key_bytes bytea,
                UNIQUE (object_id, type_id, key_num)
            );
            CREATE TABLE truss.edge (
                id bigint PRIMARY KEY, rel_type_id integer,
                source_id bigint, source_type integer, target_id bigint, target_type integer
            );
        """)


def insert_ledger_rows(connection, tamper_props=None, tamper_object_id=1):
    """Seed four live rows — two notes, one tag, one link between them — through the
    storage spellings the audit re-proves: UMFK1 key tuples, transport bucket bytes
    and items rendered by PostgreSQL's own jsonb. When tamper_props is given it
    rewrites the props of tamper_object_id, planting an item/props disagreement on
    that named row. Returns the derived key hexes so callers can name rows without
    recomputing them."""
    def str_cell(text):
        return {"kind": "string", "text": text}

    titles = ("first-entry", "second-entry")
    tag_label, link_id = "urgent", "link-one"
    keys = {
        "n1": umf_key_hex([{"string": titles[0]}]),
        "n2": umf_key_hex([{"string": titles[1]}]),
        "t1": umf_key_hex([{"string": tag_label}]),
        "r1": umf_key_hex([{"string": link_id}]),
    }

    def node(element, title):
        return {"node": {"type": ["ledger-docs", "ledger", element],
                         "key": [str_cell(title)], "values": {}, "version": "1"}}

    items = [
        ("node", 1, keys["n1"], 1, None, node("Note", titles[0])),
        ("node", 1, keys["n2"], 2, None, node("Note", titles[1])),
        ("node", 2, keys["t1"], 3, None, node("Tag", tag_label)),
        ("link", 3, keys["r1"], 4, 10, {"link": {
            "type": ["ledger-docs", "ledger", "Relates"],
            "key": [str_cell(link_id)], "values": {}, "version": "1",
            "source": {"type": ["ledger-docs", "ledger", "Note"], "key": [str_cell(titles[0])]},
            "target": {"type": ["ledger-docs", "ledger", "Tag"], "key": [str_cell(tag_label)]}}}),
    ]
    props = {
        1: {"11": str_cell(titles[0])},
        2: {"11": str_cell(titles[1])},
        3: {"21": str_cell(tag_label)},
        4: {"31": str_cell(link_id)},
    }
    if tamper_props is not None:
        props[tamper_object_id] = tamper_props(props[tamper_object_id])
    buckets = [(1, 1, 1, bytes.fromhex(bucket_hex(keys["n1"]))),
               (2, 1, 1, bytes.fromhex(bucket_hex(keys["n2"]))),
               (3, 2, 1, bytes.fromhex(bucket_hex(keys["t1"]))),
               (4, 3, 1, bytes.fromhex(bucket_hex(keys["r1"])))]
    with connection.transaction():
        for object_id, type_id in ((1, 1), (2, 1), (3, 2), (4, 3)):
            connection.execute("INSERT INTO truss.object VALUES (%s, %s, %s)",
                               (object_id, type_id, json.dumps(props[object_id])))
        with connection.cursor() as cursor:
            cursor.executemany("INSERT INTO truss.object_key_bucket VALUES (%s, %s, %s, %s)", buckets)
        connection.execute("INSERT INTO truss.edge VALUES (10, 3, 1, 1, 3, 2)")
        # The item text goes through PostgreSQL's own jsonb rendering, so the stored
        # text is exactly what the audit's jsonb round-trip proof expects.
        for kind, type_id, key_hex, object_id, edge_id, item in items:
            connection.execute(
                "INSERT INTO truss.graph_copy_item (kind, type_id, key_bytes, object_id, edge_id, item) "
                "VALUES (%s, %s, %s, %s, %s, (%s::jsonb)::text)",
                (kind, type_id, bytes.fromhex(key_hex), object_id, edge_id, json.dumps(item)),
            )
    return keys


_audit_read_seq = 0


def audit_read(connection, **fields):
    """Compile one records.read program, execute it over the private socket under
    the contract's repeatable-read snapshot and hand back the outcome
    records.read and its checker produced together.

    Every call prepares its own statement under a fresh name and deallocates it:
    psycopg3 deallocates every server-side prepared statement after any statement
    whose command tag starts with DROP, ALTER or ROLLBACK, so a cached PREPARE
    cannot survive the schema teardown between checks."""
    global _audit_read_seq
    program = json.loads(truss_host.weft.compile_truss_records_read_json(
        json.dumps(request("records.read", **fields)),
    ))["program"]
    [statement] = program["statements"]
    assert all(param["family"] == "text" for param in statement["params"])
    _audit_read_seq += 1
    name = f"weft_audit_records_read_{_audit_read_seq}"
    types = ", ".join("text" for _ in statement["params"])
    with connection.transaction():
        connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        execute_statement(connection, program["setup"])
        connection.execute(f"PREPARE {name} ({types}) AS {statement['sql']}")
        cell = one(connection, sql.SQL("EXECUTE " + name + " ({})").format(
            sql.SQL(", ").join(sql.Literal(param["value"]) for param in statement["params"]),
        ))
        assert len(cell.encode("utf-8")) <= 8 * 1024 * 1024
        value = json.loads(truss_host.weft.check_truss_records_read_json(
            json.dumps(program), json.dumps({"statements": [{"rows": [[cell]]}]}),
        ))
    connection.execute(f"DEALLOCATE {name}")
    return value


def audit_python_bridge_clean(connection):
    resources = umf_engine_resources()
    audit = truss_host.weft.prepare_record_audit_json(json.dumps(ledger_context()), resources)

    # The invented known answers the checker's Rust tests pin, reproduced here: the
    # key-tuple mirror, the bucket spelling and the identity digest must agree with
    # them byte for byte before any row is trusted.
    known_key = "554d464b3101040568656c6c6f"
    assert umf_key_hex([{"string": "hello"}]) == known_key
    assert bucket_hex(known_key) == \
        "756d662d6b65792d7475706c652d76313a6865783a3535346434363462333130313034303536383635366336633666"
    known_digest = audit_identity_digest("node", "1", known_key)
    assert known_digest == "1c2234fbae967cf3fe67ef919e9ac7f96f270956e6f341efc05d559d9871b714"
    assert int.from_bytes(bytes.fromhex(known_digest)[:8], "big") == 2027241037840678131

    create_audit_store(connection)
    try:
        insert_ledger_rows(connection)
        with connection.transaction():
            connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            first = audit_read(connection, limit="2")["value"]
            assert first["continuation"], "four rows must page past limit two"
            second = audit_read(connection, limit="2", continuation=first["continuation"])["value"]
            assert second["continuation"] is None
            assert len(first["records"]) == 2 and len(second["records"]) == 2

        # Full policy over the checked pages: everything proved, nothing reported.
        scan = audit.scan()
        assert json.loads(scan.policy()) == {"mode": "full"}
        scan.feed_page(json.dumps(first))
        scan.feed_page(json.dumps(second))
        report = json.loads(scan.finish())
        assert report == {
            "audit": "weft-record-audit/0.1",
            "policy": {"mode": "full"},
            "verifiedFully": True,
            "scanned": 4, "checked": 4, "skipped": 0,
            "findingsTotal": 0, "findingsOmitted": 0, "findings": [],
        }, report

        # Sample reporting rides the pasted ground truth instead of an in-file
        # mirror of the digest rule: the checker's own identities must equal the
        # literals below, and exactly the keys whose pasted modulo result is zero
        # are selected — asserted as identity sets at every rate, not just counts.
        page_identities = {(record["kind"], str(record["typeId"]), record["itemKey"])
                           for page in (first, second) for record in page["records"]}
        assert page_identities == {(row["kind"], row["type_id"], row["item_key"])
                                   for row in AUDIT_SAMPLE_TRUTH}, page_identities
        for row in AUDIT_SAMPLE_TRUTH:
            assert audit_identity_digest(row["kind"], row["type_id"], row["item_key"]) == row["digest"]
        for every in (2, 7, 1_000_000):
            selected = {(row["kind"], row["type_id"], row["item_key"])
                        for row in AUDIT_SAMPLE_TRUTH if row["mod"][every] == 0}
            sampled = audit.scan(json.dumps({"mode": "sample", "every": every}))
            sampled.feed_page(json.dumps(first))
            sampled.feed_page(json.dumps(second))
            sreport = json.loads(sampled.finish())
            assert sreport["policy"] == {"mode": "sample", "every": every}
            assert sreport["verifiedFully"] is False
            assert (sreport["scanned"], sreport["checked"], sreport["skipped"]) == (4, len(selected), 4 - len(selected))
            assert sreport["findingsTotal"] == 0 and sreport["findings"] == []

        # Option refusals happen before any row counts.
        for bad_options in ('{"mode":"sample","every":1}', '{"mode":"sample"}', '{"mode":"partial"}'):
            try:
                audit.scan(bad_options)
                raise AssertionError(f"{bad_options} must refuse")
            except ValueError as error:
                assert str(error).startswith("RECORD_AUDIT_OPTION_INVALID"), error
    finally:
        connection.execute("DROP SCHEMA truss CASCADE")


def audit_python_bridge_bad_props(connection):
    resources = umf_engine_resources()
    audit = truss_host.weft.prepare_record_audit_json(json.dumps(ledger_context()), resources)
    create_audit_store(connection)
    try:
        # The every=7 sample selects exactly one fixture row per the pasted modulo
        # results; tamper that row so the sampled finding has to name its literal
        # digest rather than any other row's.
        [selected_row] = [row for row in AUDIT_SAMPLE_TRUTH if row["mod"][7] == 0]
        assert selected_row["item_key"] == "554d464b3101040c7365636f6e642d656e747279"

        def tamper(second_note_props):
            tampered = dict(second_note_props)
            tampered["11"] = {"kind": "string", "text": "tampered-title"}
            return tampered

        insert_ledger_rows(connection, tamper_props=tamper, tamper_object_id=2)
        with connection.transaction():
            connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            page = audit_read(connection)["value"]
            assert page["continuation"] is None and len(page["records"]) == 4

        # An item and its props disagreeing is data, not an operation failure: the
        # page feeds, one bounded finding names the row, the scan keeps counting.
        scan = audit.scan()
        scan.feed_page(json.dumps(page))
        report = json.loads(scan.finish())
        assert report["scanned"] == 4 and report["checked"] == 4 and report["skipped"] == 0
        assert report["verifiedFully"] is False
        assert report["findingsTotal"] == 1 and report["findingsOmitted"] == 0
        assert len(report["findings"]) == 1
        [finding] = report["findings"]
        assert finding["code"] == "RECORD_AUDIT_RECORD_INVALID"
        assert finding["identity"] == selected_row["digest"]
        assert "props property 11 disagrees" in finding["detail"]

        # Under the every=7 sample only the tampered row is examined, and its lone
        # finding names the same pasted digest.
        sampled = audit.scan(json.dumps({"mode": "sample", "every": 7}))
        sampled.feed_page(json.dumps(page))
        sreport = json.loads(sampled.finish())
        assert sreport["policy"] == {"mode": "sample", "every": 7}
        assert sreport["verifiedFully"] is False
        assert (sreport["scanned"], sreport["checked"], sreport["skipped"]) == (4, 1, 3)
        assert sreport["findingsTotal"] == 1 and sreport["findingsOmitted"] == 0
        [sfinding] = sreport["findings"]
        assert sfinding["code"] == "RECORD_AUDIT_RECORD_INVALID"
        assert sfinding["identity"] == selected_row["digest"]
        assert "props property 11 disagrees" in sfinding["detail"]
    finally:
        connection.execute("DROP SCHEMA truss CASCADE")


def audit_python_bridge_stale_continuation(connection):
    resources = umf_engine_resources()
    audit = truss_host.weft.prepare_record_audit_json(json.dumps(ledger_context()), resources)
    create_audit_store(connection)
    try:
        insert_ledger_rows(connection)
        with connection.transaction():
            connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            first = audit_read(connection, limit="1")["value"]
            assert first["continuation"] and len(first["records"]) == 1

        # A continuation is bound to the originating transaction: resuming it from a
        # later transaction refuses operationally, not as a page or a finding.
        with connection.transaction():
            connection.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            late = audit_read(connection, limit="1", continuation=first["continuation"])
            assert late["code"] == "snapshot_changed", late

        # Feeding that operational refusal into the bridge poisons the session:
        # neither further feeds nor the report may pass it off as data.
        poisoned = audit.scan()
        try:
            poisoned.feed_page(json.dumps(late))
            raise AssertionError("the refused outcome must not feed as a page")
        except ValueError as error:
            assert str(error).startswith("RECORD_AUDIT_PAGE_INVALID"), error
        for action in (lambda: poisoned.feed_page(json.dumps({"records": [], "continuation": None})),
                       poisoned.finish):
            try:
                action()
                raise AssertionError("a poisoned session must keep refusing")
            except ValueError as error:
                assert str(error).startswith("RECORD_AUDIT_SCAN_POISONED"), error

        # A fresh session still proves the good first page, but stopping on its
        # continuation token leaves the scan partial: it cannot claim full
        # verification even though nothing was reported.
        fresh = audit.scan()
        fresh.feed_page(json.dumps(first))
        report = json.loads(fresh.finish())
        assert report["verifiedFully"] is False and report["scanned"] == 1 and report["checked"] == 1
        assert report["findingsTotal"] == 0 and report["findings"] == []
    finally:
        connection.execute("DROP SCHEMA truss CASCADE")


# The ten closed companion relations, in canonical finding order, mirrored from
# weft_runtime::truss_graph::record_check::COMPANION_RELATIONS.
STORAGE_FACT_COMPANIONS = [
    "item_without_object", "object_without_item", "object_without_bucket",
    "bucket_without_object", "bucket_without_guard", "guard_without_bucket",
    "edge_source_missing", "edge_target_missing", "link_item_without_edge",
    "edge_without_link_item",
]

# The adapter side of each relation over the stand-in tables: rows on the left whose
# counterpart on the right is missing. The two guard relations have no guard table
# in this fixture store, so the projecting adapter reports them under its assumed
# one-guard-per-bucket bijection — invented fixture behaviour, stated here rather
# than hidden inside a helper.
STORAGE_FACT_COMPANION_QUERIES = {
    "item_without_object": (
        "SELECT count(*) FROM truss.graph_copy_item i "
        "LEFT JOIN truss.object o ON o.id = i.object_id AND o.type_id = i.type_id "
        "WHERE i.live AND o.id IS NULL"),
    "object_without_item": (
        "SELECT count(*) FROM truss.object o "
        "LEFT JOIN truss.graph_copy_item i "
        "ON i.object_id = o.id AND i.type_id = o.type_id AND i.live WHERE i.kind IS NULL"),
    "object_without_bucket": (
        "SELECT count(*) FROM truss.object o "
        "LEFT JOIN truss.object_key_bucket b "
        "ON b.object_id = o.id AND b.type_id = o.type_id WHERE b.object_id IS NULL"),
    "bucket_without_object": (
        "SELECT count(*) FROM truss.object_key_bucket b "
        "LEFT JOIN truss.object o ON o.id = b.object_id AND o.type_id = b.type_id "
        "WHERE o.id IS NULL"),
    "bucket_without_guard": None,
    "guard_without_bucket": None,
    "edge_source_missing": (
        "SELECT count(*) FROM truss.edge e "
        "LEFT JOIN truss.object s ON s.id = e.source_id AND s.type_id = e.source_type "
        "WHERE s.id IS NULL"),
    "edge_target_missing": (
        "SELECT count(*) FROM truss.edge e "
        "LEFT JOIN truss.object t ON t.id = e.target_id AND t.type_id = e.target_type "
        "WHERE t.id IS NULL"),
    "link_item_without_edge": (
        "SELECT count(*) FROM truss.graph_copy_item i "
        "LEFT JOIN truss.edge e ON e.id = i.edge_id "
        "WHERE i.live AND i.kind = 'link' AND e.id IS NULL"),
    "edge_without_link_item": (
        "SELECT count(*) FROM truss.edge e "
        "LEFT JOIN truss.graph_copy_item i "
        "ON i.edge_id = e.id AND i.live AND i.kind = 'link' WHERE i.kind IS NULL"),
}


def project_storage_facts(connection, receipt=True):
    """The adapter half of section 14.9: one closed `weft-storage-facts/0.1`
    document projected from the live stand-in tables. Every count is read back with
    COUNT(*), every companion with its anti-join, and nothing else enters."""
    def count(sql):
        return str(one(connection, sql))

    items = count("SELECT count(*) FROM truss.graph_copy_item WHERE live")
    companions = {}
    for relation in STORAGE_FACT_COMPANIONS:
        query = STORAGE_FACT_COMPANION_QUERIES[relation]
        rows = "0" if query is None else count(query)
        companions[relation] = {"relation": relation, "rows": rows}
    return {
        "facts": "weft-storage-facts/0.1",
        "receipt": ({"state": "present", "recordCount": items} if receipt else {"state": "absent"}),
        "counts": {
            "objects": count("SELECT count(*) FROM truss.object"),
            "items": items,
            "nodes": count("SELECT count(*) FROM truss.graph_copy_item WHERE live AND kind = 'node'"),
            "links": count("SELECT count(*) FROM truss.graph_copy_item WHERE live AND kind = 'link'"),
            "buckets": count("SELECT count(*) FROM truss.object_key_bucket"),
            "guards": count("SELECT count(*) FROM truss.object_key_bucket"),
            "edges": count("SELECT count(*) FROM truss.edge"),
        },
        "companions": [companions[relation] for relation in STORAGE_FACT_COMPANIONS],
        "duplicates": {"bucketKeys": "0", "itemKeys": "0"},
        "guards": {"hashMismatched": "0"},
        "metadata": {"objectColumns": "0", "itemColumns": "0", "keySpellings": "0", "edgeEndTypes": "0"},
    }


def audit_python_bridge_storage_facts(connection):
    """The structural half of the audit rides the installed wheel over the private
    PG18 socket: the adapter projects one closed document from the stand-in tables,
    the pure checker verifies it, and one planted orphan turns into exactly one
    bounded finding without any new statement on the write path."""
    create_audit_store(connection)
    try:
        insert_ledger_rows(connection)

        # A clean projection proves everything and reports nothing; the receipt's
        # presence is what carries the full-verification claim.
        clean = json.loads(truss_host.weft.check_storage_facts(json.dumps(project_storage_facts(connection))))
        assert clean == {
            "audit": "weft-storage-facts/0.1",
            "verified": True,
            "receiptCoverage": "complete",
            "findingsTotal": 0,
            "findingsOmitted": 0,
            "findings": [],
        }, clean

        # Without a receipt the same clean store reports absent coverage instead of
        # claiming verification — an explicit status, never a silent pass.
        unproven = json.loads(truss_host.weft.check_storage_facts(
            json.dumps(project_storage_facts(connection, receipt=False))))
        assert unproven["receiptCoverage"] == "absent" and unproven["verified"] is False
        assert unproven["findingsTotal"] == 0, unproven

        # Plant one real defect the row pages cannot surface — object 2 deleted
        # underneath its live item — and let the adapter re-project. Its orphaned
        # item reports naming the adapter-chosen identity digest and its orphaned
        # bucket reports at group level, in canonical relation order; every pairing
        # closure still balances against them.
        connection.execute("DELETE FROM truss.object WHERE id = 2")
        orphaned = project_storage_facts(connection)
        group = next(g for g in orphaned["companions"] if g["relation"] == "item_without_object")
        assert group["rows"] == "1", group
        group["examples"] = [AUDIT_SAMPLE_TRUTH[1]["digest"][:16]]
        report = json.loads(truss_host.weft.check_storage_facts(json.dumps(orphaned)))
        assert report["verified"] is False and report["receiptCoverage"] == "complete"
        assert report["findingsTotal"] == 2 and report["findingsOmitted"] == 0, report
        findings = report["findings"]
        assert len(findings) == 2, report
        assert findings[0]["code"] == "STORAGE_FACT_ORPHAN", findings[0]
        assert findings[0]["identity"] == AUDIT_SAMPLE_TRUTH[1]["digest"][:16], findings[0]
        assert "item_without_object" in findings[0]["detail"] and len(findings[0]["detail"]) <= 256, findings[0]
        assert findings[1]["code"] == "STORAGE_FACT_ORPHAN", findings[1]
        assert findings[1]["identity"] is None and "bucket_without_object" in findings[1]["detail"], findings[1]

        # Anything outside the closed shape refuses at the bridge as an operational
        # error, not as a finding and not as a partial check.
        wrong_token = project_storage_facts(connection)
        wrong_token["facts"] = "weft-storage-facts/0.2"
        try:
            truss_host.weft.check_storage_facts(json.dumps(wrong_token))
            raise AssertionError("a drifted facts token must refuse")
        except ValueError as error:
            assert str(error).startswith("STORAGE_FACT_INPUT_INVALID"), error
        leading_zero = project_storage_facts(connection)
        leading_zero["counts"]["objects"] = "04"
        try:
            truss_host.weft.check_storage_facts(json.dumps(leading_zero))
            raise AssertionError("a non-canonical decimal must refuse")
        except ValueError as error:
            assert str(error).startswith("STORAGE_FACT_INPUT_INVALID"), error
    finally:
        connection.execute("DROP SCHEMA truss CASCADE")

dsn = os.environ.get("WEFT_NATIVE_DSN", "")
with psycopg.connect(dsn, autocommit=True) as connection:
    assert connection.info.server_version // 10_000 == 18
    if not dsn:
        assert one(connection, "SELECT inet_server_addr() IS NULL")
    setup_without_transaction_id(connection)
    with connection.transaction(force_rollback=True):
        connection.execute("""
            CREATE SCHEMA truss;
            CREATE TABLE truss.catalog_runtime_installation (owner_oid oid);
            INSERT INTO truss.catalog_runtime_installation VALUES (current_user::regrole);
            CREATE TABLE truss."select" (n integer);
            CREATE FUNCTION truss."check"(integer) RETURNS text
            LANGUAGE sql IMMUTABLE AS 'SELECT $1::text';
            CREATE FUNCTION truss.graph_changes_answer(text, oid) RETURNS SETOF text
            LANGUAGE sql STABLE BEGIN ATOMIC
            SELECT truss."check"(n) FROM truss."select" WHERE n = 1 ORDER BY 1;
            END;
            CREATE FUNCTION truss.graph_changes(text, text, text) RETURNS SETOF text
            LANGUAGE sql AS 'SELECT NULL::text WHERE false';
            CREATE TABLE truss.reset_log (digest text);
            CREATE FUNCTION truss.person_graph_reset_positions(text, text) RETURNS bytea
            LANGUAGE plpgsql AS $$
            BEGIN
                IF current_setting('truss.runtime_digest') IS DISTINCT FROM $2 THEN
                    RAISE invalid_parameter_value;
                END IF;
                INSERT INTO truss.reset_log VALUES ($2);
                RETURN convert_to(coalesce(current_setting('weft_test.reset_result', true),
                                           '{"outcome":"reset"}'), 'UTF8');
            END
            $$;
            CREATE FUNCTION truss.failing_setup(text) RETURNS text LANGUAGE plpgsql AS $$
            BEGIN
                PERFORM set_config('truss.runtime_digest', $1, true);
                RAISE invalid_parameter_value;
            END
            $$;
            CREATE FUNCTION truss.person_graph_changes(text, text, text) RETURNS SETOF text
            LANGUAGE plpgsql AS $$
            BEGIN
                RETURN NEXT '{"part":"1","items":[{"node":{"type":["d","m","n"],"key":[{"kind":"string","text":"z"}],"values":{},"version":"1"}}]}';
                IF current_setting('weft_test.bad_row', true) = 'on' THEN
                    RETURN NEXT '{}';
                END IF;
                RETURN NEXT '{"part":"2","items":[{"node":{"type":["d","m","n"],"key":[{"kind":"string","text":"a"}],"values":{},"version":"1"}}]}';
                RETURN NEXT '{"position":"P","parts":"2","items":"2"}';
            END
            $$;
        """)
        closure_checks(connection)
        savepoint_checks(connection)
        stream_checks(connection)
        legacy_cleanup_failure(connection)
    records_read_checks(connection)
    audit_python_bridge_clean(connection)
    audit_python_bridge_bad_props(connection)
    audit_python_bridge_stale_continuation(connection)
    audit_python_bridge_storage_facts(connection)
print("PostgreSQL 18 verified pinned definitions and restored search_path, setup and checked savepoints, a Function Scan with no Sort, bounded stored-record pages, the W3 audit bridge proving checked pages over invented catalog data, and the W3s storage-facts bridge projecting companion relations over the private socket")
