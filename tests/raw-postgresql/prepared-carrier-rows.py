# SPDX-License-Identifier: MIT OR Apache-2.0
import argparse
import json
import os
import pathlib

import psycopg

root = pathlib.Path(__file__).resolve().parents[1] / "vectors"
parser = argparse.ArgumentParser()
parser.add_argument("--dsn-env", required=True)
parser.add_argument("--update", action="store_true")
args = parser.parse_args()
dsn = os.environ[args.dsn_env]
vectors = json.loads((root / "prepared-carriers.json").read_text())
rows_path = root / "prepared-carriers.rows.json"

SQL_TYPES = {
    "text": "text", "int2": "int2", "int4": "int4", "int8": "int8", "boolean": "boolean",
    "uuid": "uuid", "bytea": "bytea", "date": "date", "timestamptz": "timestamptz",
}


def column_type(native):
    if native["kind"] == "varchar":
        return "varchar(%d)" % native["length"]
    if native["kind"] == "numeric":
        return "numeric(%d,%d)" % (native["precision"], native["scale"])
    return SQL_TYPES[native["kind"]]


def arguments(program, order, index=0):
    sources = {s["id"]: s["source"] for s in program["parameterSources"]}
    values = []
    for slot in order:
        source = sources[slot]
        if source["kind"] == "input":
            values.append(program["nativeInputs"][index][source["parameter"]])
        elif source["kind"] == "after":
            values.append(program["nativeAfter"][source["index"]])
        elif source["kind"] == "limit":
            values.append(program["nativeLimit"])
        else:
            values.append(source["nativeValue"])
    return tuple(values)


def matrix_arguments(program):
    sources = {s["id"]: s["source"] for s in program["parameterSources"]}
    ordered = [sources[name] for name in program["dbapiParameterOrder"]]
    inputs = [s["parameter"] for s in ordered if s["kind"] == "input"]
    literals = [s["nativeValue"] for s in ordered if s["kind"] == "literal"]
    values = {
        "nativeRows": json.dumps([[row[name] for name in inputs] for row in program["nativeInputs"]], separators=(",", ":"), sort_keys=True),
        "nativeLiterals": json.dumps(literals, separators=(",", ":"), sort_keys=True),
    }
    return tuple(values[name] for name in program["nativeBatch"]["dbapiParameterOrder"])


def run(connection, sql, params):
    try:
        with connection.transaction():
            return {"rows": [[None if c is None else str(c) for c in row] for row in connection.execute(sql, params).fetchall()]}
    except psycopg.Error as error:
        return {"error": error.sqlstate}


def execute_call(connection, call):
    bind = call["bind"]
    if call["operation"] == "create_batch_v":
        items = []
        for index in range(len(bind["nativeInputs"])):
            items.append(run(connection, bind["dbapiSql"], arguments(bind, bind["dbapiParameterOrder"], index)))
        matrix = None
        if "nativeBatch" in bind:
            matrix = run(connection, bind["nativeBatch"]["dbapiSql"], matrix_arguments(bind))
        if matrix is not None and all("rows" in item for item in items) and "rows" in matrix:
            assert [row for item in items for row in item["rows"]] == [row[1:] for row in matrix["rows"]], call["call"]
        return {"items": items, "matrix": matrix}
    return run(connection, bind["dbapiSql"], arguments(bind, bind["dbapiParameterOrder"]))


report = {}
with psycopg.connect(dsn, autocommit=True) as connection:
    for entry in vectors["entries"]:
        if "calls" not in entry:
            continue
        native = entry["nativeType"]
        for variant, model in entry["models"].items():
            nullable = variant == "nullable"
            connection.execute("DROP SCHEMA IF EXISTS plugin_demo CASCADE")
            connection.execute("CREATE SCHEMA plugin_demo")
            connection.execute("CREATE TABLE plugin_demo.notes (id text NOT NULL, owner text NOT NULL, v %s%s)" % (column_type(native), "" if nullable else " NOT NULL"))
            calls = [(i, c) for i, c in enumerate(entry["calls"]) if c["nullable"] == nullable and "bind" in c and c["bind"]["status"] == "compiled"]
            result = {}
            for i, call in calls:
                if call["operation"] in ("create_v", "create_batch_v"):
                    connection.execute("BEGIN")
                    result[str(i)] = execute_call(connection, call)
                    connection.execute("ROLLBACK")
            for i, call in calls:
                if call["operation"] == "create_v":
                    run(connection, call["bind"]["dbapiSql"], arguments(call["bind"], call["bind"]["dbapiParameterOrder"]))
            for i, call in calls:
                if call["operation"] in ("read_v", "read_page_v"):
                    result[str(i)] = execute_call(connection, call)
            report.setdefault(entry["carrier"], {})[variant] = result
    connection.execute("DROP SCHEMA IF EXISTS plugin_demo CASCADE")

text = json.dumps(report, indent=1, sort_keys=True) + "\n"
if args.update:
    rows_path.write_text(text)
assert rows_path.read_text() == text, "returned rows differ from tests/vectors/prepared-carriers.rows.json"
print("ok", sum(len(v) for v in report.values()))
