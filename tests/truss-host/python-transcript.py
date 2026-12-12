import json
from pathlib import Path

import weft

transcript = json.loads(Path(__file__).with_name("protocol-transcript.json").read_text())
assert weft.TRUSS_HOST_PROTOCOL == transcript["protocol"]
assert weft.TRUSS_HOST_PROTOCOL == "truss-host/0.2"
for case in transcript["cases"]:
    if case["name"] == "not_a_truss_operation":
        result = json.loads(weft.call_truss_host_json(
            case["name"], json.dumps(case["input"], separators=(",", ":"))
        ))
    elif case["name"].startswith("check_"):
        result = json.loads(getattr(weft, case["name"])(
            json.dumps(case["input"]["program"], separators=(",", ":")),
            json.dumps(case["input"]["results"], separators=(",", ":")),
        ))
    else:
        result = json.loads(getattr(weft, case["name"])(
            json.dumps(case["input"], separators=(",", ":"))
        ))
    if "programProtocol" in case:
        assert result["program"]["protocol"] == case["programProtocol"], case["id"]
        checked = json.loads(weft.check_truss_installation_inspect_json(
            json.dumps(result["program"], separators=(",", ":")),
            json.dumps({"statements": [{"rows": [["false", None, None, None, None, None, None]]}]}, separators=(",", ":")),
        ))
        assert checked["outcome"] == "ok", case["id"]
    for key, field in (("expectedOutcome", "outcome"), ("expectedCode", "code"), ("expectedClass", "class")):
        if key in case:
            assert result[field] == case[key], case["id"]
print(json.dumps({"protocol": weft.TRUSS_HOST_PROTOCOL, "cases": len(transcript["cases"])}))
