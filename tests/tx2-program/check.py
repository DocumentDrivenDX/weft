# SPDX-License-Identifier: MIT OR Apache-2.0
"""Runs the weft.tx2-program/0.1 statements on PostgreSQL 18 as ordinary roles under row rules.

The host loop here is a test stand-in: it runs the statements in order inside a savepoint, stops at
the first status that is not ok and hands the rows, or the raw native failure, to UMF's
actions/tx2/interpret when WEFT_TX2_INTERPRET names an executable that reads one JSON request on
standard input and prints one JSON result.
"""
import argparse
import json
import os
import re
import subprocess
import sys

import psycopg
import weft

parser = argparse.ArgumentParser()
parser.add_argument("--dsn-env", required=True)
args = parser.parse_args()
dsn = os.environ.get(args.dsn_env)
if not dsn:
    parser.error("DSN environment variable is empty")

SCHEMA = "tx2_program_check"
ALICE, BOB = "tx2_program_alice", "tx2_program_bob"
INTERPRET = os.environ.get("WEFT_TX2_INTERPRET")
interpreted = 0


def column(name, nullable=False, carrier="string"):
    return {"logical": name, "native": name, "carrier": carrier, "nullable": nullable}


def table(name, key, *columns):
    return {"logical": [name], "native": name, "key": key, "columns": list(columns)}


BINDING = {
    "schema": SCHEMA,
    "tables": [
        table("weeks", ["id"], column("id"), column("status"), column("owner")),
        table("entries", ["id"], column("id"), column("week"), column("note", True), column("owner")),
        table("history", ["id"], column("id"), column("week"), column("owner")),
        table("teams", ["id"], column("id"), column("name")),
        table("members", ["team", "person"], column("team"), column("person")),
        table("counters", ["id"], column("id"), column("n", carrier="integer")),
        table("ledgers", ["id"], column("id"), column("owner")),
        table("stamps", ["at"], column("at", carrier="timestamp"), column("n", True)),
    ],
}
PRIMARY_KEYS = {name: f"{name}_pkey" for name in ("weeks", "entries", "history", "teams", "members", "counters", "ledgers", "stamps")}


def compile_program(effects):
    request = {
        "version": "weft.tx2-program/0.1",
        "target": "postgresql18",
        "binding": BINDING,
        "primaryKeys": PRIMARY_KEYS,
        "action": {"id": "check", "effects": effects},
    }
    program = json.loads(weft.compile_tx2_program_json(json.dumps(request)))
    return program


def native(sql, slots, inputs):
    values = {}
    for index, slot in enumerate(slots, 1):
        source = slot["source"]
        values[f"p{index}"] = inputs[source["name"]] if source["kind"] == "input" else source["value"]
    return re.sub(r"\$(\d+)", r"%(p\1)s", sql), values


def run(connection, effects, inputs, role):
    """Runs the program as role and returns (rows, failure, program); rolls the effects back on a stop."""
    program = compile_program(effects)
    assert program["status"] == "compiled", program
    assert [s["effect"] for s in program["statements"]] == [e["id"] for e in effects]
    connection.execute(f'SET ROLE "{role}"')
    connection.execute("SAVEPOINT tx2_program")
    rows, failure = [], None
    for statement in program["statements"]:
        sql, values = native(statement["sql"], statement["parameters"], inputs)
        try:
            row = connection.execute(sql, values).fetchone()[0]
        except psycopg.Error as error:
            failure = {"sqlstate": error.sqlstate, "refusals": program["refusals"]}
            if error.diag.constraint_name:
                failure["constraint"] = error.diag.constraint_name
            break
        assert row["effect"] == statement["effect"], row
        if row["status"] == "denied":
            failure = {"sqlstate": row["sqlstate"], "refusals": program["refusals"]}
            break
        rows.append(row)
        if row["status"] != "ok":
            break
    if failure or (rows and rows[-1]["status"] != "ok"):
        connection.execute("ROLLBACK TO SAVEPOINT tx2_program")
    connection.execute("RELEASE SAVEPOINT tx2_program")
    connection.execute("RESET ROLE")
    return rows, failure, program


def interpret(effects, rows, failure=None):
    global interpreted
    if not INTERPRET:
        return None
    request = {
        "effects": [{k: e[k] for k in ("id", "kind", "on_conflict", "expect") if k in e} for e in effects],
        "rows": rows,
        "receipt": {"scope_digest": "a" * 64, "binding_digest": "b" * 64, "issued_at": "2026-01-15T12:00:00Z"},
    }
    if failure:
        request["failure"] = failure
    done = subprocess.run([INTERPRET], input=json.dumps(request), capture_output=True, text=True, check=True)
    interpreted += 1
    result = json.loads(done.stdout)
    assert "diagnostics" not in result, result
    return result


def inserted(key):
    return {"key": key, "status": "inserted"}


def insert_effect(id, record, rows, on_conflict=None):
    effect = {"id": id, "kind": "insert", "record": record, "rows": rows}
    if on_conflict:
        effect["on_conflict"] = on_conflict
    return effect


def key_select(id, key, **expect):
    return {"id": id, "kind": "assert", "record": "weeks", "where": {"eq": ["id", {"input": key}]}, "limit": 1, "expect": expect}


with psycopg.connect(dsn, autocommit=True) as admin:
    admin.execute(f"DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")
    for role in (ALICE, BOB):
        admin.execute(f'DROP ROLE IF EXISTS "{role}"')
        admin.execute(f'CREATE ROLE "{role}" NOLOGIN')
    admin.execute(f"CREATE SCHEMA {SCHEMA}")
    admin.execute(f"SET search_path TO {SCHEMA}")
    for name, columns in {
        "weeks": "id text PRIMARY KEY, status text NOT NULL, owner text NOT NULL DEFAULT current_user",
        "entries": "id text PRIMARY KEY, week text NOT NULL, note text, owner text NOT NULL DEFAULT current_user",
        "history": "id text PRIMARY KEY, week text NOT NULL, owner text NOT NULL DEFAULT current_user",
        "counters": "id text PRIMARY KEY, n bigint NOT NULL",
    }.items():
        admin.execute(f"CREATE TABLE {name} ({columns})")
    admin.execute("CREATE TABLE ledgers (id text PRIMARY KEY, owner text NOT NULL DEFAULT current_user)")
    admin.execute("ALTER TABLE ledgers ENABLE ROW LEVEL SECURITY")
    admin.execute("CREATE POLICY shown ON ledgers FOR SELECT USING (true)")
    admin.execute("CREATE POLICY mine ON ledgers FOR UPDATE USING (owner = current_user)")
    admin.execute("CREATE TABLE stamps (at timestamptz PRIMARY KEY, n text)")
    admin.execute("CREATE TABLE teams (id text PRIMARY KEY, name text NOT NULL)")
    admin.execute("CREATE TABLE members (team text NOT NULL, person text NOT NULL, PRIMARY KEY (team, person))")
    for name in ("weeks", "entries", "history"):
        admin.execute(f"ALTER TABLE {name} ENABLE ROW LEVEL SECURITY")
        admin.execute(
            f"CREATE POLICY own ON {name} USING (owner = current_user) WITH CHECK (owner = current_user)"
        )
    for name in ("teams", "members"):
        admin.execute(f"ALTER TABLE {name} ENABLE ROW LEVEL SECURITY")
    admin.execute("CREATE POLICY seen ON members FOR SELECT USING (person = current_user)")
    admin.execute("CREATE POLICY joined ON members FOR INSERT WITH CHECK (person = current_user)")
    admin.execute("CREATE POLICY departed ON members FOR DELETE USING (person = current_user)")
    admin.execute("CREATE POLICY created ON teams FOR INSERT WITH CHECK (true)")
    admin.execute(
        "CREATE POLICY visible ON teams FOR SELECT USING "
        "(EXISTS (SELECT 1 FROM members m WHERE m.team = teams.id AND m.person = current_user))"
    )
    admin.execute(
        "CREATE POLICY changed ON teams FOR UPDATE USING "
        "(EXISTS (SELECT 1 FROM members m WHERE m.team = teams.id AND m.person = current_user))"
    )
    for role in (ALICE, BOB):
        admin.execute(f'GRANT USAGE ON SCHEMA {SCHEMA} TO "{role}"')
        admin.execute(f'GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {SCHEMA} TO "{role}"')

try:
    with psycopg.connect(dsn, options=f"-c search_path={SCHEMA}") as connection:
        def seed():
            connection.rollback()
            connection.execute(
                "INSERT INTO weeks (id, status, owner) VALUES ('w1','open','%s'),('w2','closed','%s'),('w3','open','%s'),('w4','open','%s')"
                % (ALICE, ALICE, ALICE, BOB)
            )

        entry = [{"id": {"input": "entry"}, "week": {"input": "week"}, "note": "first"}]
        history = [{"id": {"input": "history"}, "week": {"input": "week"}}]
        insert_assert = [
            insert_effect("add-entry", "entries", entry),
            insert_effect("add-history", "history", history, "skip"),
            {**key_select("week-open", "week", min=1, max=1), "where": {"and": [{"eq": ["id", {"input": "week"}]}, {"eq": ["status", "open"]}]}},
        ]
        inputs = {"entry": "e1", "history": "h1", "week": "w1"}

        seed()
        rows, failure, program = run(connection, insert_assert, inputs, ALICE)
        assert failure is None
        assert rows == [
            {"effect": "add-entry", "status": "ok", "statuses": [inserted("e1")]},
            {"effect": "add-history", "status": "ok", "statuses": [inserted("h1")]},
            {"effect": "week-open", "status": "ok", "matched": 1, "met": True},
        ], rows
        assert program["refusals"] == {
            "entries_pkey": {"code": "key_conflict", "message": "A row with this key already exists in entries"},
            "history_pkey": {"code": "key_conflict", "message": "A row with this key already exists in history"},
        }
        assert connection.execute("SELECT count(*) FROM entries").fetchone() == (1,)
        outcome = interpret(insert_assert, rows)
        if outcome:
            assert outcome["outcome"] == {
                "status": "committed",
                "results": [
                    {"effect": "add-entry", "statuses": [inserted("e1")]},
                    {"effect": "add-history", "statuses": [inserted("h1")]},
                ],
            }, outcome
            assert outcome["receipt"]["outcome"] == outcome["outcome"]

        print("insert, skip and assert commit with statuses")

        rows, failure, _ = run(connection, insert_assert, {"entry": "e2", "history": "h1", "week": "w1"}, ALICE)
        assert failure is None and rows[1]["statuses"] == [{"key": "h1", "status": "exists"}], rows
        outcome = interpret(insert_assert, rows)
        if outcome:
            assert outcome["outcome"]["results"][1]["statuses"] == [{"key": "h1", "status": "exists"}]
        print("skip reports exists for a stored key")

        two = [insert_effect("many", "history", [{"id": "d", "week": "w1"}, {"id": "d", "week": "w1"}, {"id": "h1", "week": "w1"}], "skip")]
        rows, failure, _ = run(connection, two, {}, ALICE)
        assert failure is None
        assert [s["status"] for s in rows[0]["statuses"]] == ["inserted", "exists", "exists"], rows
        print("skip reports exists for a key repeated in the rows")

        rows, failure, _ = run(connection, insert_assert, {"entry": "e1", "history": "h9", "week": "w1"}, ALICE)
        assert rows == [] and failure == {
            "sqlstate": "23505",
            "constraint": "entries_pkey",
            "refusals": program["refusals"],
        }, (rows, failure)
        assert connection.execute("SELECT count(*) FROM history WHERE id = 'h9'").fetchone() == (0,)
        outcome = interpret(insert_assert, rows, failure)
        if outcome:
            assert outcome["outcome"]["status"] == "rejected", outcome
            assert outcome["outcome"]["code"] == "key_conflict", outcome
            assert (outcome["outcome"]["effect"], outcome["outcome"]["index"]) == ("add-entry", 0), outcome
            assert outcome["receipt"]["outcome"] == outcome["outcome"]
        print("a duplicate key is a native failure naming the declared constraint")

        seed()
        rows, failure, _ = run(connection, insert_assert, {"entry": "e1", "history": "h1", "week": "w2"}, ALICE)
        assert failure is None and [r["status"] for r in rows] == ["ok", "ok", "expect_unmet"], rows
        assert rows[2]["matched"] == 0 and rows[2]["met"] is False, rows
        assert connection.execute("SELECT count(*) FROM entries").fetchone() == (0,), "rolled back"
        outcome = interpret(insert_assert, rows)
        if outcome:
            assert outcome["outcome"] == {"status": "rejected", "effect": "week-open", "index": 2, "code": "expect_unmet"}, outcome
            assert outcome["receipt"]["outcome"] == outcome["outcome"]
        print("an unmet assert stops the program and the effects roll back")

        seed()
        reported = [
            {**key_select("week-open", "week", min=1, max=1), "expect": {"min": 1, "max": 1, "on_unmet": "report"}},
            insert_effect("add-history", "history", history),
        ]
        rows, failure, _ = run(connection, reported, {"week": "w2", "history": "h1"}, ALICE)
        assert failure is None and [r["status"] for r in rows] == ["ok", "ok"], rows
        assert rows[0]["matched"] == 1 and rows[0]["met"] is True
        rows, failure, _ = run(connection, reported, {"week": "nope", "history": "h2"}, ALICE)
        assert failure is None and [r["status"] for r in rows] == ["ok", "ok"], rows
        assert rows[0]["matched"] == 0 and rows[0]["met"] is False
        outcome = interpret(reported, rows)
        if outcome:
            assert outcome["outcome"] == {
                "status": "committed",
                "results": [
                    {"effect": "week-open", "matched": 0, "met": False},
                    {"effect": "add-history", "statuses": [inserted("h2")]},
                ],
            }, outcome
        print("a reported assert continues with met false")

        seed()
        wide = [
            {
                "id": "open-weeks",
                "kind": "assert",
                "record": "weeks",
                "where": {"and": [{"eq": ["owner", {"input": "owner"}]}, {"in": ["status", ["open", "pending"]]}]},
                "limit": 1,
                "expect": {"min": 1},
            }
        ]
        rows, failure, _ = run(connection, wide, {"owner": ALICE}, ALICE)
        assert failure is None and rows[0]["status"] == "limit_exceeded", rows
        outcome = interpret(wide, rows)
        if outcome:
            assert outcome["outcome"] == {"status": "rejected", "effect": "open-weeks", "index": 0, "code": "limit_exceeded"}, outcome
        wide[0]["limit"] = 5
        rows, _, _ = run(connection, wide, {"owner": ALICE}, ALICE)
        assert rows[0]["status"] == "ok" and rows[0]["matched"] == 2, rows
        ranged = [{**wide[0], "id": "ranged", "where": {"not": {"or": [{"lt": ["id", "w2"]}, {"is_null": "note"}]}}}]
        assert compile_program(ranged)["status"] == "blocked"
        ranged[0]["where"] = {"and": [{"gte": ["id", {"input": "low"}]}, {"ne": ["status", "closed"]}, {"not_null": "owner"}]}
        rows, _, _ = run(connection, ranged, {"low": "w2"}, ALICE)
        assert rows[0]["status"] == "ok" and rows[0]["matched"] == 1, rows
        print("assert bounds its matches and evaluates predicates in SQL")

        seed()
        writes = [
            {"id": "close", "kind": "set", "record": "weeks", "key": {"input": "week"}, "values": {"status": "closed"}, "expect": {"min": 1, "max": 1}},
            {"id": "drop", "kind": "delete", "record": "history", "key": "h1"},
            {"id": "again", "kind": "delete", "record": "history", "key": "h1", "expect": {"max": 1}},
        ]
        connection.execute(f"INSERT INTO history (id, week, owner) VALUES ('h1','w1','{ALICE}')")
        rows, failure, _ = run(connection, writes, {"week": "w1"}, ALICE)
        assert failure is None and [(r["status"], r["changed"]) for r in rows] == [("ok", 1), ("ok", 1), ("ok", 0)], rows
        assert connection.execute("SELECT status FROM weeks WHERE id = 'w1'").fetchone() == ("closed",)
        outcome = interpret(writes, rows)
        if outcome:
            assert outcome["outcome"]["results"] == [
                {"effect": "close", "changed": 1},
                {"effect": "drop", "changed": 1},
                {"effect": "again", "changed": 0},
            ], outcome
        print("exact-key set and delete report changed")

        rows, failure, _ = run(connection, writes[:1], {"week": "missing"}, ALICE)
        assert failure is None and rows == [{"effect": "close", "status": "expect_unmet", "changed": 0}], rows
        outcome = interpret(writes[:1], rows)
        if outcome:
            assert outcome["outcome"] == {"status": "rejected", "effect": "close", "index": 0, "code": "expect_unmet"}, outcome
        print("an exact-key set with no match is expect_unmet when expect needs one")

        rows, failure, _ = run(connection, writes[:1], {"week": "w4"}, ALICE)
        assert rows[0]["status"] == "expect_unmet" and rows[0]["changed"] == 0, rows
        assert connection.execute("SELECT status FROM weeks WHERE id = 'w4'").fetchone() == ("open",)
        rows, failure, _ = run(connection, writes[:1], {"week": "w4"}, BOB)
        assert rows[0]["status"] == "ok" and rows[0]["changed"] == 1, rows
        print("row rules hide another person's row from exact-key writes and asserts")

        upsert = [insert_effect("upsert", "entries", [{"id": "e1", "week": "w1", "note": "a"}, {"id": "e2", "week": "w1", "note": "b"}], "update")]
        connection.execute(f"INSERT INTO entries (id, week, note, owner) VALUES ('e1','w1','old','{ALICE}')")
        rows, failure, _ = run(connection, upsert, {}, ALICE)
        assert failure is None and rows[0]["statuses"] == [{"key": "e1", "status": "updated"}, {"key": "e2", "status": "inserted"}], rows
        assert connection.execute("SELECT note FROM entries WHERE id = 'e1'").fetchone() == ("a",)
        outcome = interpret(upsert, rows)
        if outcome:
            assert outcome["outcome"]["results"][0]["statuses"][0] == {"key": "e1", "status": "updated"}
        print("insert with on_conflict update reports updated and inserted")

        denied = [insert_effect("join", "members", [{"team": "t", "person": "someone-else"}])]
        rows, failure, _ = run(connection, denied, {}, ALICE)
        assert rows == [] and failure["sqlstate"] == "42501", (rows, failure)
        outcome = interpret(denied, rows, failure)
        if outcome:
            assert outcome["outcome"]["status"] == "denied", outcome
            assert "receipt" not in outcome["outcome"] and outcome["receipt"] is None, outcome
        print("a row rule check on a new row is a native failure and not a recorded rejection")

        composite = [
            insert_effect("join", "members", [{"team": "t", "person": {"input": "me"}}]),
            {"id": "leave", "kind": "delete", "record": "members", "key": {"team": "t", "person": {"input": "me"}}, "expect": {"min": 1, "max": 1}},
            {"id": "leave-again", "kind": "delete", "record": "members", "key": {"team": "t", "person": {"input": "me"}}},
        ]
        rows, failure, _ = run(connection, composite, {"me": ALICE}, ALICE)
        assert failure is None, failure
        assert rows[0]["statuses"] == [inserted({"team": "t", "person": ALICE})], rows
        assert [r.get("changed") for r in rows[1:]] == [1, 0], rows
        outcome = interpret(composite, rows)
        if outcome:
            assert outcome["outcome"]["status"] == "committed", outcome
        print("composite keys are reported and addressed as objects")

        counters = [
            insert_effect("bump", "counters", [{"id": {"input": "id"}, "n": 3}]),
            {"id": "inc", "kind": "set", "record": "counters", "key": {"input": "id"}, "values": {"n": {"input": "n"}}, "expect": {"min": 1}},
        ]
        rows, failure, _ = run(connection, counters, {"id": "c", "n": 9}, ALICE)
        assert failure is None and [r["status"] for r in rows] == ["ok", "ok"], (rows, failure)
        assert connection.execute("SELECT n FROM counters WHERE id = 'c'").fetchone() == (9,)
        print("integer carriers bind as numbers")

        connection.rollback()
        connection.execute(f'GRANT INSERT ON members TO "{ALICE}"')
        team = [
            insert_effect("make-team", "teams", [{"id": {"input": "team"}, "name": "Ops"}]),
            insert_effect("join-team", "members", [{"team": {"input": "team"}, "person": {"input": "person"}}]),
            {"id": "team-exists", "kind": "assert", "record": "teams", "where": {"eq": ["id", {"input": "team"}]}, "limit": 1, "expect": {"min": 1, "max": 1}},
        ]
        connection.execute(f'SET ROLE "{ALICE}"')
        try:
            connection.execute("SAVEPOINT direct")
            connection.execute("INSERT INTO teams (id, name) VALUES ('direct','Ops') RETURNING id")
            raise SystemExit("RETURNING was expected to hit the select rule")
        except psycopg.errors.InsufficientPrivilege:
            connection.execute("ROLLBACK TO SAVEPOINT direct")
        connection.execute("RESET ROLE")
        rows, failure, program = run(connection, team, {"team": "t1", "person": ALICE}, ALICE)
        assert failure is None, failure
        assert "RETURNING" not in program["statements"][0]["sql"].split("SELECT", 1)[0].upper()
        assert [r["status"] for r in rows] == ["ok", "ok", "ok"] and rows[2]["matched"] == 1, rows
        outcome = interpret(team, rows)
        if outcome:
            assert outcome["outcome"]["status"] == "committed", outcome
        print("a team insert succeeds where RETURNING would hit the select rule")

        connection.rollback()
        connection.execute(f"INSERT INTO ledgers (id, owner) VALUES ('l1','{ALICE}')")
        ledger = lambda id, **expect: [{"id": id, "kind": "assert", "record": "ledgers", "where": {"eq": ["id", "l1"]}, "limit": 1, "expect": expect}]
        for expect in ({"max": 0}, {"min": 1}):
            asserted = ledger("seen", **expect)
            rows, failure, _ = run(connection, asserted, {}, BOB)
            assert rows == [] and failure["sqlstate"] == "42501", (expect, rows, failure)
            outcome = interpret(asserted, rows, failure)
            if outcome:
                assert outcome["outcome"]["status"] == "denied", outcome
                assert outcome["receipt"] is None, outcome
        rows, failure, _ = run(connection, ledger("seen", min=1, max=1), {}, ALICE)
        assert failure is None and rows[0]["status"] == "ok" and rows[0]["matched"] == 1, rows
        rows, failure, _ = run(connection, [{**ledger("none", max=0)[0], "where": {"eq": ["id", "zz"]}}], {}, BOB)
        assert failure is None and rows[0]["status"] == "ok" and rows[0]["matched"] == 0, rows
        print("an assert that the update rule narrows is refused as denied in both directions")

        connection.rollback()
        connection.execute(f"INSERT INTO history (id, week, owner) VALUES ('hidden','w1','{ALICE}')")
        hidden = [insert_effect("skip-hidden", "history", [{"id": "hidden", "week": "w9"}], "skip")]
        rows, failure, _ = run(connection, hidden, {}, BOB)
        assert failure is None and rows[0]["statuses"] == [inserted("hidden")], rows
        assert connection.execute("SELECT owner, week FROM history WHERE id = 'hidden'").fetchone() == (ALICE, "w1")
        connection.execute(f"INSERT INTO entries (id, week, note, owner) VALUES ('hidden','w1','x','{ALICE}')")
        rows, failure, _ = run(connection, [insert_effect("up-hidden", "entries", [{"id": "hidden", "week": "w9", "note": "y"}], "update")], {}, BOB)
        assert rows == [] and failure["sqlstate"] == "42501", (rows, failure)
        print("skip over a hidden row reports inserted and update over it is refused with 42501")

        repeated = [insert_effect("twice", "entries", [{"id": "d", "week": "w1", "note": "a"}, {"id": "d", "week": "w1", "note": "b"}], "update")]
        rows, failure, _ = run(connection, repeated, {}, ALICE)
        assert rows == [] and failure["sqlstate"] == "21000", (rows, failure)
        print("a key repeated under on_conflict update is a native failure")

        stamp = "2026-01-15T12:00:00Z"
        rows, failure, _ = run(connection, [insert_effect("stamp", "stamps", [{"at": {"input": "at"}, "n": "x"}])], {"at": stamp}, ALICE)
        assert failure is None and rows[0]["statuses"] == [inserted(stamp)], (rows, failure)
        print("a key is echoed in the form the input used")

        blocked = [
            {"id": "s", "kind": "set", "record": "weeks", "where": {"eq": ["id", "w1"]}, "limit": 2, "values": {"status": "x"}},
            {"id": "m", "kind": "insert", "record": "weeks", "rows": [{"id": "x", "status": "y"}], "on_conflict": "merge"},
            {"id": "c", "kind": "assert", "record": "weeks", "where": {"contains": ["status", "o"]}, "limit": 1, "expect": {"min": 1}},
            {"id": "k", "kind": "set", "record": "weeks", "key": "w1", "values": {"id": "z"}},
            {"id": "r", "kind": "set", "record": "weeks", "key": "w1", "values": {"status": "z"}, "expect": {"min": 1, "on_unmet": "report"}},
            {"id": "u", "kind": "insert", "record": "nowhere", "rows": [{"id": "x"}]},
        ]
        for effect in blocked:
            program = compile_program([effect])
            assert program["status"] == "blocked", (effect, program)
        print("effects outside the profile are refused")

        if INTERPRET:
            print(f"interpreted {interpreted} status-row sequences with UMF actions/tx2/interpret")
        else:
            print("WEFT_TX2_INTERPRET is unset: UMF interpret was not run")
finally:
    with psycopg.connect(dsn, autocommit=True) as admin:
        admin.execute(f"DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")
        for role in (ALICE, BOB):
            admin.execute(f'DROP ROLE IF EXISTS "{role}"')
