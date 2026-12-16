"""Exercise the Weft example against a disposable PostgreSQL 18 instance.

Requires an installed Weft wheel and psycopg 3. Select the test server with the
standard libpq environment variables or WEFT_NATIVE_DSN in CI. The stand-in routines and all test data
are created inside a transaction that is rolled back.
"""

import hashlib
import json
import os
from pathlib import Path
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
print("PostgreSQL 18 verified pinned definitions and restored search_path, setup and checked savepoints, a Function Scan with no Sort, and bounded stored-record pages")
