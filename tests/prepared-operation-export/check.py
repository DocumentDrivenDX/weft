# SPDX-License-Identifier: MIT OR Apache-2.0
import hashlib
import json
import pathlib

import weft

root = pathlib.Path(__file__).resolve().parents[1]
model = (root / "raw-postgresql/table-operation-model.json").read_text()
binding = json.loads((root / "raw-postgresql/table-lifecycle-read-template.json").read_text())["binding"]
binding["modelJson"] = model
binding["modelSha256"] = hashlib.sha256(model.encode()).hexdigest()
module = weft.prepare_table_operation_module_json(
    json.dumps({"version": "weft.table-operation-module/0.1", "target": "postgresql18", "binding": binding, "module": "demo"})
)
expected = {"read_many": ["single"], "read_page": ["single", "single+after"], "create": ["single"], "create_batch": ["item", "matrix", "single"]}
for operation, shapes in expected.items():
    entry = json.loads(module.prepare(operation).export_json())
    assert sorted(entry) == ["declaration", "kind", "shapes"], entry
    assert sorted(entry["shapes"]) == shapes, (operation, sorted(entry["shapes"]))
    for program in entry["shapes"].values():
        assert "nativeInputs" not in program and "nativeLimit" not in program and "status" not in program
page = module.prepare("read_page")
bound = json.loads(page.bind_json(json.dumps({"call": {"kind": "single", "inputs": {"owner": {"string": "alice"}}, "size": 2}})))
exported = json.loads(page.export_json())["shapes"]["single"]
assert bound["dbapiSql"] == exported["dbapiSql"] and bound["nativeLimit"] == 3
print("ok")
