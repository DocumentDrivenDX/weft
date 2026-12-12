"""Execute Weft programs on a caller-owned psycopg 3 connection.

Start the transaction before calling execute(). The caller owns the operation's
deadline and cancellation, and commits or rolls back. Keep synchronous_commit
on through a reset commit. A changes callback sees
provisional items, which can be used only after execute() returns ok. It must
leave the connection available to the running query.
"""

import json

import psycopg
from psycopg.pq import TransactionStatus
from psycopg.rows import tuple_row

import weft


OBLIGATIONS = {
    "text_results", "transaction_setup", "operation_savepoint",
    "checked_savepoint", "stream_rows",
}
READY = {TransactionStatus.INTRANS, TransactionStatus.INERROR}


def _wire(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def _obligation(message):
    return {"outcome": "error", "class": "execution_obligation", "message": message}


def _driver_error(connection, error):
    if connection.info.transaction_status == TransactionStatus.UNKNOWN:
        return {"class": "transport_lost"}
    if error.sqlstate == "57014":
        return {"class": "cancelled"}
    if error.sqlstate:
        return {"class": "native", "sqlstate": error.sqlstate}
    return {"class": "execution_obligation", "message": "Driver could not execute the statement"}


def _driver_outcome(connection, error):
    return _statement_outcome(_driver_error(connection, error))


def _statement_outcome(failure):
    if failure["class"] == "native":
        if failure["sqlstate"] == "P1403":
            return {"outcome": "refused", "code": "authorization_denied", "detail": {}}
        return {"outcome": "error", **failure, "message": "Native database error"}
    return {"outcome": "error", "message": "Statement did not complete", **failure}


def _rollback(cursor, savepoint):
    # Only issue cleanup SQL after the driver has finished the previous command.
    if cursor.connection.info.transaction_status not in READY:
        return False
    try:
        cursor.execute(f"ROLLBACK TO SAVEPOINT {savepoint}")
        cursor.execute(f"RELEASE SAVEPOINT {savepoint}")
    except BaseException:
        return False
    return cursor.connection.info.transaction_status == TransactionStatus.INTRANS


def _with_savepoint(cursor, savepoint, work):
    """work returns (result, release). Preserve the first cause during cleanup."""
    try:
        cursor.execute(f"SAVEPOINT {savepoint}")
    except psycopg.Error as error:
        result = _driver_outcome(cursor.connection, error)
        if cursor.connection.info.transaction_status != TransactionStatus.INTRANS:
            result["transaction_unusable"] = True
        return result
    except BaseException as error:
        # A savepoint may have been created. Leave settlement to the caller.
        error.transaction_unusable = True
        raise

    try:
        result, release = work()
    except BaseException as error:
        if not _rollback(cursor, savepoint):
            error.transaction_unusable = True
        raise
    if release:
        try:
            cursor.execute(f"RELEASE SAVEPOINT {savepoint}")
            return result
        except psycopg.Error as error:
            result = _driver_outcome(cursor.connection, error)
        except BaseException as error:
            if not _rollback(cursor, savepoint):
                error.transaction_unusable = True
            raise
    if not _rollback(cursor, savepoint):
        result["transaction_unusable"] = True
    return result


def _params(statement):
    return [parameter["value"] for parameter in statement["params"]]


def _stream(cursor, program, statement, on_item):
    state = None
    rows = cursor.stream(statement["sql"], _params(statement), binary=False)
    try:
        while True:
            try:
                row = next(rows)
            except StopIteration:
                return {"stream": state}, None
            except psycopg.Error as error:
                return {"error": _driver_error(cursor.connection, error)}, None

            checked = json.loads(weft.check_truss_graph_changes_row_json(
                _wire(program), _wire(state), _wire(row),
            ))
            if "outcome" in checked:
                return None, checked
            state = checked["state"]
            for item in checked["items"]:
                on_item(item)
    finally:
        # Closing a psycopg stream cancels and drains it if it is still active.
        # _rollback also checks libpq's transaction status before issuing SQL.
        try:
            rows.close()
        except BaseException:
            # Keep the row-check outcome or caller error. Transaction status
            # determines whether the savepoint can still be cleaned up.
            pass


def _round(cursor, program, on_item):
    entries = []
    for statement in program["statements"]:
        if "stream_rows" in program["obligations"]:
            entry, failed_check = _stream(cursor, program, statement, on_item)
            if failed_check is not None:
                return failed_check, False
        else:
            try:
                cursor.execute(statement["sql"], _params(statement), binary=False)
                entry = {"rows": cursor.fetchall()}
            except psycopg.Error as error:
                entry = {"error": _driver_error(cursor.connection, error)}
        entries.append(entry)
        if "error" in entry:
            break
    return {"statements": entries}, "error" not in entries[-1]


def execute(connection, request, on_item=None):
    """Return the checked outcome without settling the caller's transaction."""
    if request["protocol"] == "truss-host/0.3" and weft.TRUSS_HOST_PROTOCOL != "truss-host/0.3":
        return {"outcome": "refused", "code": "unsupported_protocol",
                "detail": {"message": "Unsupported truss-host protocol"}}
    stem = request["operation"].replace(".", "_")
    compiled = weft.call_truss_host_json(f"compile_truss_{stem}_json", _wire(request))
    result = json.loads(compiled)
    if "outcome" in result:
        return result
    if connection.info.transaction_status != TransactionStatus.INTRANS:
        return _obligation("An active caller transaction is required")

    def check(program, results):
        return json.loads(weft.call_truss_host_json(f"check_truss_{stem}_json", _wire({
            "program": program, "results": results,
        })))

    with psycopg.RawCursor(connection, row_factory=tuple_row) as cursor:
        while "program" in result:
            program = result["program"]
            obligations = set(program["obligations"])
            if obligations - OBLIGATIONS:
                return _obligation("Unknown program obligation")
            if "stream_rows" in obligations and (connection.info.encoding != "utf-8" or on_item is None):
                return _obligation("Streaming requires UTF-8 and a provisional item callback")

            if "transaction_setup" in obligations:
                def setup():
                    statement = program["setup"]
                    try:
                        cursor.execute(statement["sql"], _params(statement), binary=False)
                    except psycopg.Error as error:
                        return _driver_outcome(connection, error), False
                    return {"outcome": "ok"}, True

                ready = _with_savepoint(cursor, "weft_setup", setup)
                if ready["outcome"] != "ok":
                    return ready

            def work():
                results, completed = _round(cursor, program, on_item)
                if "outcome" in results:
                    return results, False
                if "checked_savepoint" in obligations:
                    checked = check(program, results)
                    return checked, checked["outcome"] == "ok"
                return results, completed

            result = _with_savepoint(cursor, "weft_operation", work)
            if "statements" in result:
                unusable = result.pop("transaction_unusable", False)
                checked = check(program, result)
                if unusable:
                    if checked.get("outcome") not in {"refused", "error"}:
                        checked = _statement_outcome(result["statements"][-1]["error"])
                    checked["transaction_unusable"] = True
                    return checked
                result = checked
    return result
