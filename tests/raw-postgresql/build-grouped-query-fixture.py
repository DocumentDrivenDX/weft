# SPDX-License-Identifier: MIT OR Apache-2.0
import copy,json
from pathlib import Path
F=Path(__file__).resolve().parent
model=json.loads((F/'table-operation-model.json').read_text())
binding=json.loads((F/'table-lifecycle-read-template.json').read_text())['binding']
module=model['modules'][0];tables=module['extensions']['umf.tables']
def field(id,scalar,nullability,facets=None):
 f=dict(id=id,kind='field',scalarType=scalar,cardinality='one',nullability=nullability,extensions={})
 if facets is not None:f['facets']=facets
 return f
def ref(id):return dict(module='demo',element=id)
columns=[('region','string','absent-allowed',None,dict(kind='text')),('qty','integer','absent-allowed',{},dict(kind='int8')),('amount','decimal','absent-allowed',dict(precision=12,scale=2),dict(kind='numeric',precision=12,scale=2))]
for id,scalar,nullability,facets,native in columns:
 module['elements'].append(field(id,scalar,nullability,facets))
 next(e for e in module['elements'] if e['id']=='Note')['members'].append(ref(id))
 tables['tables'][0]['columns'].append(dict(field=ref(id),name=id,nativeType=native))
 binding['tables'][0]['columns'].append(dict(logical=id,native=id,carrier=scalar,nullable=True))
outputs=[('group_owner','string','required'),('owner_key','string','absent-allowed'),('group_region','string','absent-allowed'),('row_count','integer','required'),('qty_count','integer','required'),('qty_sum','decimal','absent-allowed'),('amount_sum','decimal','absent-allowed'),('qty_min','integer','absent-allowed'),('qty_max','integer','absent-allowed'),('required_max','integer','required')]
for id,scalar,nullability in outputs:module['elements'].append(field(id,scalar,nullability))
module['elements'].append(field('min_rows','integer','required',{}))
module['elements'].append(field('min_amount','decimal','required',dict(precision=14,scale=2)))
cases=json.loads((F/'grouped-query-cases.json').read_text())
commands=[]
for case in cases['operations']:
 commands.append(dict(version='umf.table-operation/0.1',id=case['id'],parameters=[dict(id=p,field=ref(p)) for p in case.get('parameters',[])],consistency='statement',replay='none',body=dict(kind='query',language='weft.pg-select/0.1',sql=case['sql'],outputs=[dict(name=o,field=ref(o)) for o in case['outputs']],maxRows=case['maxRows'])))
tables['commands']=commands
(F/'grouped-query-model.json').write_text(json.dumps(dict(model=model,binding=binding),indent=1,sort_keys=True)+'\n')
