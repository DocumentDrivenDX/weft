import base64
import hashlib
import json
from pathlib import Path

import weft


def wire(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


transcript = json.loads(Path(__file__).with_name("protocol-transcript.json").read_text())
assert weft.TRUSS_HOST_PROTOCOL == transcript["protocol"] == "truss-host/0.3"
for case in transcript["cases"]:
    name, args = case["name"], case["input"]
    if name == "not_a_truss_operation":
        raw = weft.call_truss_host_json(name, wire(args))
    elif name == "check_truss_graph_changes_row_json":
        raw = getattr(weft, name)(wire(args["program"]), wire(args["state"]), wire(args["row"]))
    elif name.startswith("check_"):
        raw = getattr(weft, name)(wire(args["program"]), wire(args["results"]))
    else:
        raw = getattr(weft, name)(wire(args))
    result = json.loads(raw)
    if "responseSha256" in case:
        assert hashlib.sha256(raw.encode()).hexdigest() == case["responseSha256"], case["id"]
    if "programProtocol" in case:
        assert result["program"]["protocol"] == case["programProtocol"], case["id"]
        if name == "compile_truss_installation_inspect_json":
            checked = json.loads(weft.check_truss_installation_inspect_json(
                wire(result["program"]),
                wire({"statements": [{"rows": [["false", None, None, None, None, None, None]]}]}),
            ))
            assert checked["outcome"] == "ok", case["id"]
    if "expectedObligations" in case:
        assert result["program"]["obligations"] == case["expectedObligations"], case["id"]
    for key, field in (("expectedOutcome", "outcome"), ("expectedCode", "code"), ("expectedClass", "class")):
        if key in case:
            assert result[field] == case[key], case["id"]


def compile_copy(operation, **fields):
    return json.loads(weft.call_truss_host_json(
        f"compile_truss_{operation.replace('.', '_')}_json",
        wire({
            "protocol": weft.TRUSS_HOST_PROTOCOL,
            "operation": operation,
            "input": {"release": {"manifest_base64": "eyJyZWxlYXNlSWQiOiJleGFtcGxlIn0="}, **fields},
        }),
    ))["program"]


program = compile_copy("graph.changes", after=None)
state = None
node = {"type": ["docs", "docs", "Document"], "version": "1"}
for part, (path, title) in enumerate((("a.md", "A"), ("b.md", "B" * 300_000)), 1):
    item = {"node": {
        **node,
        "key": [{"kind": "string", "text": "alpha"}, {"kind": "string", "text": path}],
        "values": {"title": {"kind": "string", "text": title}},
    }}
    response = json.loads(weft.check_truss_graph_changes_row_json(
        wire(program), wire(state), wire([wire({"part": str(part), "items": [item]})]),
    ))
    assert response["items"] == [item]
    state = response["state"]
cut_off = state
state = json.loads(weft.check_truss_graph_changes_row_json(
    wire(program), wire(state), wire([wire({"position": "P", "parts": "2", "items": "2"})]),
))["state"]


def finish(entry):
    return json.loads(weft.check_truss_graph_changes_json(
        wire(program), wire({"statements": [entry]}),
    ))


assert finish({"stream": state}) == {
    "outcome": "ok", "value": {"kind": "changes", "position": "P", "parts": "2", "items": "2"},
}
assert finish({"stream": cut_off}) == {
    "outcome": "error", "class": "execution_obligation", "message": "Answer ended before its last row",
}
assert finish({"error": {"class": "transport_lost"}})["class"] == "transport_lost"
refused = json.loads(weft.call_truss_host_json("check_truss_graph_changes_row_json", wire({
    "program": program,
    "state": None,
    "row": [wire({"outcome": "refused", "reason": "start_over", "detail": "epoch"})],
})))
assert refused["items"] == []
assert finish({"stream": refused["state"]}) == {
    "outcome": "refused", "code": "start_over", "detail": {"detail": "epoch"},
}
reset = compile_copy("graph.reset_positions")
assert json.loads(weft.check_truss_graph_reset_positions_json(
    wire(reset), wire({"statements": [{"rows": [["eyJvdXRjb21lIjoicmVzZXQifQ=="]]}]}),
)) == {"outcome": "ok", "value": {"kind": "reset"}}

replacement = compile_copy("graph.replace", scopes=[], options={"allowEmpty": False, "remove": []})
replace_payload = {"outcome": "refused", "reason": "empty", "total": "0",
                   "scopes": [], "nodes": [], "links": []}
encoded = base64.b64encode(wire(replace_payload).encode()).decode()
assert json.loads(weft.check_truss_graph_replace_json(
    wire(replacement), wire({"statements": [{"rows": [[encoded]]}]}),
)) == {"outcome": "refused", "code": "empty",
       "detail": {"total": "0", "scopes": [], "nodes": [], "links": []}}

batch = compile_copy(
    "graph.apply_batch",
    putNodes=[],
    putLinks=[],
    deleteNodes=[{"type": node["type"], "key": [{"kind": "string", "text": "a.md"}]}],
    deleteLinks=[],
)
counts = {"created": "0", "changed": "0", "deleted": "1", "unchanged": "0"}
encoded = base64.b64encode(wire({"outcome": "applied", **counts}).encode()).decode()
assert json.loads(weft.check_truss_graph_apply_batch_json(
    wire(batch), wire({"statements": [{"rows": [[encoded]]}]}),
)) == {"outcome": "ok", "value": {"kind": "applied", **counts}}

print(json.dumps({"protocol": weft.TRUSS_HOST_PROTOCOL, "cases": len(transcript["cases"])}))
