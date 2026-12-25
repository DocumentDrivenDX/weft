// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::table_operation::{q, Lower, ParameterBind, PreparedOperationModule};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use weft_core::read_set::{self, Bind, Node, ReadSet};
use weft_core::table_operation::AdmittedOperation;

type Result<T> = std::result::Result<T, &'static str>;

const VERSION: &str = "weft.read-set/0.1";

struct Planned<'a> {
    node: &'a Node,
    path: String,
    parent: Option<usize>,
    children: Vec<usize>,
    returned: Vec<Value>,
    key: Vec<Value>,
    after: Vec<Value>,
    limit: u64,
    result: String,
}

fn canonical(value: &Value) -> String {
    weft_core::mutation::canonical(value)
}

fn flatten<'a>(
    node: &'a Node,
    prefix: &str,
    parent: Option<usize>,
    out: &mut Vec<Planned<'a>>,
) -> usize {
    let index = out.len();
    out.push(Planned {
        node,
        path: if prefix.is_empty() {
            node.name.clone()
        } else {
            format!("{prefix}/{}", node.name)
        },
        parent,
        children: vec![],
        returned: vec![],
        key: vec![],
        after: vec![],
        limit: 0,
        result: String::new(),
    });
    for child in &node.children {
        let path = out[index].path.clone();
        let child = flatten(child, &path, Some(index), out);
        out[index].children.push(child);
    }
    index
}

struct Builder<'a> {
    plan: Vec<Planned<'a>>,
    ops: &'a [AdmittedOperation],
    lower: Lower<'a>,
    schema: String,
}

fn field_name(operation: &AdmittedOperation, reference: &Value) -> Result<String> {
    let field = operation.field(reference)?;
    Ok(field.declaration["name"]
        .as_str()
        .or_else(|| reference["element"].as_str())
        .ok_or("read set output name absent")?
        .to_owned())
}

impl<'a> Builder<'a> {
    fn relation(&self, operation: &AdmittedOperation) -> Result<String> {
        Ok(format!(
            "{}.{}",
            q(&self.schema)?,
            q(&operation.table().native)?
        ))
    }

    fn parent_columns(&self, index: usize) -> Vec<Value> {
        let mut seen = BTreeMap::new();
        for child in &self.plan[index].children {
            for bind in self.plan[*child].node.bind.values() {
                if let Bind::Parent(reference) = bind {
                    seen.entry(canonical(reference))
                        .or_insert_with(|| reference.clone());
                }
            }
        }
        seen.into_values().collect()
    }

    fn child_tuple(&self, index: usize) -> Vec<Value> {
        let mut seen = BTreeMap::new();
        for bind in self.plan[index].node.bind.values() {
            if let Bind::Parent(reference) = bind {
                seen.entry(canonical(reference))
                    .or_insert_with(|| reference.clone());
            }
        }
        seen.into_values().collect()
    }

    fn set_binds(
        &mut self,
        index: usize,
        parent_alias: Option<(&str, &[Value])>,
        continuation_root: bool,
    ) -> Result<()> {
        let node = self.plan[index].node;
        let op: &'a AdmittedOperation = &self.ops[index];
        self.lower.operation = op;
        self.lower.binds.clear();
        for (id, bind) in &node.bind {
            let parameter = op.declaration()["parameters"]
                .as_array()
                .and_then(|all| all.iter().find(|p| p["id"] == id.as_str()))
                .ok_or("read set bind names no read parameter")?;
            let resolved = match bind {
                Bind::Input(input) => {
                    ParameterBind::Source(json!({"kind":"input","parameter":input}))
                }
                Bind::Literal(value) => ParameterBind::Source(json!({
                    "kind":"literal","value":value,
                    "nativeValue":op.native_value(&parameter["field"], value)?
                })),
                Bind::Parent(reference) if continuation_root => ParameterBind::Source(
                    json!({"kind":"parent","path":self.plan[index].path,"field":reference}),
                ),
                Bind::Parent(reference) => {
                    let (alias, columns) = parent_alias.ok_or("parent bind on a root node")?;
                    let position = columns
                        .iter()
                        .position(|c| c == reference)
                        .ok_or("parent bind Field is not carried")?;
                    let parent = self.plan[index]
                        .parent
                        .ok_or("parent bind on a root node")?;
                    let carrier = &self.ops[parent].field(reference)?.carrier;
                    let raw = format!("{alias}.umf_b{position}");
                    ParameterBind::Parent {
                        collated: Lower::collated_native(raw.clone(), carrier),
                        raw,
                        nullable: self.ops[parent].field(reference)?.nullable,
                    }
                }
            };
            self.lower.binds.insert(id.clone(), resolved);
        }
        Ok(())
    }

    fn keyset(&mut self, index: usize) -> Result<String> {
        let op: &'a AdmittedOperation = &self.ops[index];
        let body = op.declaration()["body"].clone();
        let order = body["orderBy"].as_array().ok_or("page order absent")?;
        if self.plan[index].key.is_empty() {
            return Err("continuation needs a page node");
        }
        let path = self.plan[index].path.clone();
        let columns = order
            .iter()
            .map(|o| self.lower.compared_column(&o["field"], true))
            .collect::<Result<Vec<_>>>()?;
        let mut values = vec![];
        for o in order {
            let field = op.field(&o["field"])?;
            values.push(self.lower.slot(
                json!({"kind":"after","path":path,"field":o["field"]}),
                field,
            ));
        }
        let ascending = order.iter().all(|o| o["direction"] == "asc");
        let descending = order.iter().all(|o| o["direction"] == "desc");
        if ascending || descending {
            let operator = if descending { "<" } else { ">" };
            return Ok(if columns.len() == 1 {
                format!("{} {operator} {}", columns[0], values[0])
            } else {
                format!(
                    "({}) {operator} ({})",
                    columns.join(", "),
                    values.join(", ")
                )
            });
        }
        Ok((0..columns.len())
            .map(|i| {
                let mut terms = (0..i)
                    .map(|j| format!("{} = {}", columns[j], values[j]))
                    .collect::<Vec<_>>();
                terms.push(format!(
                    "{} {} {}",
                    columns[i],
                    if order[i]["direction"] == "asc" {
                        ">"
                    } else {
                        "<"
                    },
                    values[i]
                ));
                format!("({})", terms.join(" AND "))
            })
            .collect::<Vec<_>>()
            .join(" OR "))
    }

    fn node_sql(
        &mut self,
        index: usize,
        parent_alias: Option<(&str, &[Value])>,
        continuation_root: bool,
    ) -> Result<String> {
        self.set_binds(index, parent_alias, continuation_root)?;
        let op: &'a AdmittedOperation = &self.ops[index];
        let body = op.declaration()["body"].clone();
        let relation = self.relation(op)?;
        let mut predicate = self.lower.predicate(&body["where"])?;
        if continuation_root {
            let after = self.keyset(index)?;
            predicate = format!("({predicate}) AND ({after})");
        }
        let order = body["orderBy"].as_array().cloned().unwrap_or_default();
        let order_sql = order
            .iter()
            .map(|o| {
                Ok(format!(
                    "{} {}",
                    self.lower.compared_column(&o["field"], true)?,
                    if o["direction"] == "asc" {
                        "ASC"
                    } else {
                        "DESC"
                    }
                ))
            })
            .collect::<Result<Vec<_>>>()?
            .join(", ");
        let alias = format!("n{index}");
        let mut select = vec![];
        let returned = self.plan[index].returned.clone();
        for (i, reference) in returned.iter().enumerate() {
            select.push(format!("{} AS umf_f{i}", self.lower.rendered(reference)?));
        }
        let carried = self.parent_columns(index);
        for (i, reference) in carried.iter().enumerate() {
            select.push(format!("{} AS umf_b{i}", self.lower.raw_column(reference)?));
        }
        let window = if order_sql.is_empty() {
            "pg_catalog.row_number() OVER ()".to_owned()
        } else {
            format!("pg_catalog.row_number() OVER (ORDER BY {order_sql})")
        };
        select.push(format!("{window} AS umf_rn"));
        let ordering = if order_sql.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {order_sql}")
        };
        let limit = self.plan[index].limit;
        let derived = format!(
            "SELECT {} FROM {relation} AS t WHERE {predicate}{ordering} LIMIT {limit}",
            select.join(", ")
        );
        let mut members = vec![];
        for (i, reference) in returned.iter().enumerate() {
            members.push(format!(
                "{alias}_t.umf_f{i} AS {}",
                q(&field_name(op, reference)?)?
            ));
        }
        let mut laterals = String::new();
        let children = self.plan[index].children.clone();
        for child in children {
            let inner = self.node_sql(child, Some((&format!("{alias}_t"), &carried)), false)?;
            laterals.push_str(&format!(" CROSS JOIN LATERAL ({inner}) AS n{child}_c"));
            members.push(format!(
                "n{child}_c.umf_node AS {}",
                q(&self.plan[child].node.name)?
            ));
        }
        Ok(format!(
            "SELECT pg_catalog.jsonb_build_object('rows', COALESCE(pg_catalog.jsonb_agg({alias}_o.umf_obj ORDER BY {alias}_o.umf_rn), '[]'::pg_catalog.jsonb)) AS umf_node FROM (SELECT {alias}_t.umf_rn, pg_catalog.to_jsonb(m) AS umf_obj FROM ({derived}) AS {alias}_t{laterals} CROSS JOIN LATERAL (SELECT {}) AS m) AS {alias}_o",
            members.join(", ")
        ))
    }

    fn parent_visible(&mut self, index: usize) -> Result<String> {
        let parent = self.plan[index]
            .parent
            .ok_or("parent check on a root node")?;
        if self.plan[parent]
            .node
            .bind
            .values()
            .any(|b| matches!(b, Bind::Parent(_)))
        {
            return Err("continuation below a derived parent is not lowered");
        }
        let tuple = self.child_tuple(index);
        self.set_binds(parent, None, false)?;
        let op: &'a AdmittedOperation = &self.ops[parent];
        let relation = self.relation(op)?;
        let predicate = self.lower.predicate(&op.declaration()["body"]["where"])?;
        let path = self.plan[index].path.clone();
        let mut terms = vec![format!("({predicate})")];
        for reference in &tuple {
            let column = self.lower.compared_column(reference, true)?;
            let field = op.field(reference)?;
            let slot = self.lower.slot(
                json!({"kind":"parent","path":path,"field":reference}),
                field,
            );
            terms.push(format!("{column} IS NOT DISTINCT FROM {slot}"));
        }
        Ok(format!(
            "EXISTS (SELECT 1 FROM {relation} AS t WHERE {})",
            terms.join(" AND ")
        ))
    }
}

fn blocked(reason: &str) -> String {
    json!({"version":VERSION,"status":"blocked","diagnostics":[{"code":reason}]}).to_string()
}

pub fn lower_json(request: &str) -> String {
    match lower(request) {
        Ok(program) => program.to_string(),
        Err(reason) => blocked(reason),
    }
}

fn lower(raw: &str) -> Result<Value> {
    if raw.len() > 4_194_304 {
        return Err("read set request capacity exceeded");
    }
    let request = weft_core::json::checked_json(raw)
        .map_err(|_| "read set request JSON invalid or duplicate")?;
    if request["version"] != VERSION {
        return Err("read set request version unsupported");
    }
    let module_name = request["module"].as_str().ok_or("read set module absent")?;
    let module = PreparedOperationModule::prepare(
        &json!({
            "version":"weft.table-operation-module/0.1",
            "target":request["target"],
            "module":request["module"],
            "binding":request["binding"],
        })
        .to_string(),
    )?;
    let schema = request["binding"]["schema"]
        .as_str()
        .ok_or("operation private schema absent")?
        .to_owned();
    let model: Value = serde_json::from_str(
        request["binding"]["modelJson"]
            .as_str()
            .ok_or("model JSON absent")?,
    )
    .map_err(|_| "model JSON refused")?;
    let id = request["readSet"]["id"]
        .as_str()
        .ok_or("read set id absent")?;
    let set: ReadSet = read_set::select(&model, module_name, id)?;

    let mut plan = vec![];
    for node in &set.nodes {
        flatten(node, "", None, &mut plan);
    }
    let mut ops = vec![];
    for planned in &mut plan {
        let op = module.template(&planned.node.read)?;
        let body = op.declaration()["body"].clone();
        if body["kind"] != "read" || op.declaration()["replay"] != "none" {
            return Err("read set node names a non-read declaration");
        }
        let result = body["result"].as_str().unwrap_or_default();
        planned.result = result.to_owned();
        planned.limit = match result {
            "page" | "many" | "one" | "optional" => planned.node.page + 1,
            _ => return Err("read set node result unsupported"),
        };
        if result == "page" {
            planned.key = op
                .key(body["cursorKey"].as_str().ok_or("page Key absent")?)?
                .to_vec();
        }
        let mut returned = planned
            .node
            .fields
            .clone()
            .unwrap_or_else(|| body["fields"].as_array().cloned().unwrap_or_default());
        let ordering: Vec<Value> = body["orderBy"]
            .as_array()
            .filter(|_| result == "page")
            .map(|order| order.iter().map(|o| o["field"].clone()).collect())
            .unwrap_or_default();
        planned.after = ordering.clone();
        for reference in &planned.key {
            if !planned.after.contains(reference) {
                planned.after.push(reference.clone());
            }
        }
        for reference in ordering.iter().chain(&planned.key) {
            if !returned.contains(reference) {
                returned.push(reference.clone());
            }
        }
        for reference in &returned {
            op.field(reference)?;
        }
        planned.returned = returned;
        ops.push(op);
    }

    let continuation = request["continue"]["path"].as_str().map(str::to_owned);
    let roots: Vec<usize> = match &continuation {
        Some(path) => vec![plan
            .iter()
            .position(|p| &p.path == path)
            .ok_or("continuation path names no node")?],
        None => (0..plan.len())
            .filter(|i| plan[*i].parent.is_none())
            .collect(),
    };
    let first = ops.first().ok_or("read set has no node")?;
    let nodes_info: Vec<Value> = plan
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let names = |refs: &[Value]| -> Result<Vec<String>> {
                refs.iter().map(|r| field_name(&ops[i], r)).collect()
            };
            Ok(json!({
                "path":p.path,"read":p.node.read,"limit":p.limit,"page":p.node.page,
                "result":p.result,
                "more":if p.result == "page" && p.node.more.as_deref() != Some("omit"){"cursor"}else{"omit"},
                "key":names(&p.key)?,"after":names(&p.after)?,"returned":names(&p.returned)?
            }))
        })
        .collect::<Result<_>>()?;
    let mut builder = Builder {
        plan,
        ops: &ops,
        lower: Lower::new(first),
        schema,
    };
    let sql = match &continuation {
        None => {
            let mut members = vec![];
            for root in &roots {
                members.push(format!(
                    "({}) AS {}",
                    builder.node_sql(*root, None, false)?,
                    q(&builder.plan[*root].node.name)?
                ));
            }
            format!(
                "SELECT pg_catalog.to_jsonb(m) AS umf_result FROM (SELECT {}) AS m",
                members.join(", ")
            )
        }
        Some(_) => {
            let root = roots[0];
            if builder.plan[root].parent.is_none() {
                format!(
                    "SELECT ({}) AS umf_result",
                    builder.node_sql(root, None, true)?
                )
            } else {
                let visible = builder.parent_visible(root)?;
                let body = builder.node_sql(root, None, true)?;
                format!(
                    "SELECT CASE WHEN {visible} THEN ({body}) ELSE pg_catalog.jsonb_build_object('rows', '[]'::pg_catalog.jsonb) END AS umf_result"
                )
            }
        }
    };
    let slots = builder.lower.slots.clone();
    let mut program = json!({
        "version":VERSION,"status":"compiled","target":request["target"],
        "module":module_name,"readSet":{"id":set.id},
        "continue":continuation,
        "statements":1,
        "sql":sql,
        "transport":{"profile":"dbapi-percent/0.1","bindEmptyParameterTuple":true},
        "parameterOrder":slots.iter().map(|s|s["id"].clone()).collect::<Vec<_>>(),
        "parameterSources":slots,
        "nodes":nodes_info,
        "result":{"kind":"raw-read-set","column":"umf_result","type":"jsonb","rows":1,"nativeReadGuard":{"profile":"pg18-read-frame/0.1","maxNativeBytes":8388608,"sqlstate":"22012","includesLookahead":true,"partialFrames":false}},
        "execution":{"readOnly":true,"runAs":"person","isolation":"repeatable read"},
        "obligations":{"nativeExecutionQualified":false,"rowPolicy":"native, per table, applied by the database to every node"}
    });
    crate::dbapi::attach(&mut program)?;
    Ok(program)
}
