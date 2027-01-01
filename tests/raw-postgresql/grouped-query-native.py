# SPDX-License-Identifier: MIT OR Apache-2.0
import argparse,hashlib,json,os
from decimal import Decimal
from pathlib import Path
import psycopg
import weft

parser=argparse.ArgumentParser()
parser.add_argument('--dsn-env',required=True)
parser.add_argument('--report',required=True,type=Path)
args=parser.parse_args()
dsn=os.environ[args.dsn_env]
F=Path(__file__).resolve().parent
fixture=json.loads((F/'grouped-query-model.json').read_text())
cases={c['id']:c for c in json.loads((F/'grouped-query-cases.json').read_text())['operations']}

def prepare(operation):
    model=json.loads(json.dumps(fixture['model']))
    tables=model['modules'][0]['extensions']['umf.tables']
    tables['commands']=[c for c in tables['commands'] if c['id']==operation]
    text=json.dumps(model)
    binding=dict(fixture['binding'],modelJson=text,modelSha256=hashlib.sha256(text.encode()).hexdigest())
    return weft.prepare_table_query_json(json.dumps(dict(version='weft.table-query/0.1',target='postgresql18',module='demo',operation=operation,binding=binding)))

def arguments(query,inputs):
    program=json.loads(query.program_json())
    bound=json.loads(query.bind_json(json.dumps(dict(inputs=inputs))))
    sources={entry['id']:entry['source'] for entry in program['parameterSources']}
    return program,tuple(bound['nativeInputs'][0][sources[slot]['parameter']] for slot in program['dbapiParameterOrder'])

MAIN=[('n1','alice','east',2**62,'10.50'),('n2','alice','east',2**62,'0.25'),('n3','bob','east',None,None),
      ('n4','bob','west',5,'1.10'),('n5','bob','west',5,None),('n6','alice',None,7,'3.00'),
      ('n7','carol',None,None,None),('n8','carol','north',-3,'-0.01')]
SINGLE=[('s1','alice','east',1,'1.00')]
def many(count,width=0):return [(f'm{i}','alice',f'r{i:04d}'+'x'*width,i,'1.00') for i in range(count)]

def last(value):return (value is None,value or '')
def groups(rows,keys):
    out={}
    for row in rows:out.setdefault(tuple(row[k] for k in keys),[]).append(row)
    return out
def text_sum(values,scale=None):
    present=[Decimal(v) if scale else v for v in values if v is not None]
    if not present:return None
    total=sum(present)
    return f'{total:.{scale}f}' if scale else str(total)
def text(value):return None if value is None else str(value)
def profile(rows):
    out=[]
    for (region,),members in sorted(groups(rows,[2]).items(),key=lambda item:last(item[0][0])):
        qty=[m[3] for m in members];present=[q for q in qty if q is not None]
        out.append((region,str(len(members)),str(len(present)),text_sum(qty),text_sum([m[4] for m in members],2),text(min(present) if present else None),text(max(present) if present else None)))
    return out
def counts(rows):return [(r[0],r[1]) for r in profile(rows)]
def amount_sums(rows,minimum):
    return [(r[0],r[4]) for r in profile(rows) if r[4] is not None and Decimal(r[4])>=Decimal(minimum)]
def two_keys(rows):
    found=[(owner,region,str(len(m))) for (owner,region),m in groups(rows,[1,2]).items()]
    return sorted(found,key=lambda r:(-int(r[2]),r[0],last(r[1])))
def totals(rows):return [(str(len(rows)),text_sum([r[3] for r in rows]))]

SCENARIOS=[
    ('empty-table','grouped_counts',[],{},[]),
    ('empty-table','grouped_profile',[],{},[]),
    ('empty-table','whole_table_totals',[],{},totals([])),
    ('duplicates-null-keys-null-values-int8-sum-above-2^63','grouped_profile',MAIN,{},profile(MAIN)),
    ('whole-table','whole_table_totals',MAIN,{},totals(MAIN)),
    ('having-count','grouped_having_count',MAIN,{'min_rows':{'integerToken':'2'}},[r for r in counts(MAIN) if int(r[1])>=2]),
    ('having-removes-everything','grouped_having_count',MAIN,{'min_rows':{'integerToken':'100'}},[]),
    ('having-sum-decimal-scale','grouped_having_sum',MAIN,{'min_amount':{'decimalToken':'1.00'}},amount_sums(MAIN,'1.00')),
    ('ties-broken-by-key-tuple','grouped_two_keys_by_count',MAIN,{},two_keys(MAIN)),
    ('limit-one-within-bound','grouped_limit_one',SINGLE,{},counts(SINGLE)),
    ('limit-one-exceeded','grouped_limit_one',MAIN,{},counts(MAIN)[:2]),
    ('limit-1000-within-bound','grouped_counts',many(1000),{},counts(many(1000))),
    ('limit-1000-exceeded','grouped_counts',many(1001),{},counts(many(1001))[:1001]),
]

results=[]
with psycopg.connect(dsn,autocommit=True) as connection:
    server=connection.execute('SELECT version()').fetchone()[0]
    def run(rows,query,inputs):
        with connection.transaction(force_rollback=True):
            connection.execute('CREATE SCHEMA plugin_demo')
            connection.execute('CREATE TABLE plugin_demo.notes(id text PRIMARY KEY,owner text NOT NULL,region text,qty int8,amount numeric(12,2))')
            with connection.cursor() as cursor:
                cursor.executemany('INSERT INTO plugin_demo.notes VALUES (%s,%s,%s,%s,%s)',rows)
            program,values=arguments(query,inputs)
            return [tuple(r) for r in connection.execute(program['dbapiSql'],values).fetchall()],program['result']['maxRows']
    for name,operation,rows,inputs,expected in SCENARIOS:
        assert cases[operation]['expect']=='admit'
        got,max_rows=run(rows,prepare(operation),inputs)
        assert got==expected,(name,operation,got[:5],expected[:5])
        results.append(dict(scenario=name,operation=operation,rows=len(got),boundExceeded=len(got)>max_rows))
    assert [r['boundExceeded'] for r in results if 'exceeded' in r['scenario']]==[True,True]
    assert not any(r['boundExceeded'] for r in results if 'exceeded' not in r['scenario'])
    try:
        run(many(1000,9000),prepare('grouped_counts'),{})
        raise AssertionError('byte guard did not trip')
    except psycopg.Error as error:
        assert error.sqlstate=='22012',error.sqlstate
    results.append(dict(scenario='byte-guard-8MiB',operation='grouped_counts',sqlstate='22012'))
    for operation,case in cases.items():
        if case['expect']!='refuse':continue
        try:
            prepare(operation)
            raise AssertionError(f'{operation} was admitted')
        except ValueError as error:
            assert case['error'] in str(error),(operation,str(error))
        results.append(dict(scenario='refused-at-prepare',operation=operation,error=case['error']))
args.report.write_text(json.dumps(dict(scope='Grouped reads as declared weft.pg-select/0.1 queries; synthetic PostgreSQL 18 fixtures with an independent Python oracle',server=server,results=results),indent=2)+'\n')
print(f'{len(results)} grouped declared-query cases passed')
