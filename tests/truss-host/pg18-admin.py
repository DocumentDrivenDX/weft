"""Native parity test. Build weft-ffi, then run with Truss's native/local
environment, passing the Truss checkout, libweft_ffi shared library and
optionally the key reuse mode (default allow).
"""
import base64
import ctypes
import difflib
import json
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import tempfile
from uuid import UUID

import pgserver
import psycopg
from truss import CatalogDocument, ModuleAccessGrant, CatalogRuntimeConfiguration, adopt_psycopg_host, create_reference_assembly
from truss._initialization_custody import relation, verify_stored
from truss.catalog_runtime import _release

go = Path(sys.argv[1]) / 'hosts/go'
runtime = go / 'release/_catalog_runtime'
bin_dir = Path(pgserver.__file__).parent / 'pginstall/bin'
lib = ctypes.CDLL(sys.argv[2])
lib.weft_call.restype = ctypes.c_void_p
lib.weft_free.argtypes = [ctypes.c_void_p]


def b64(raw):
    return base64.b64encode(raw).decode()


def run(db, op, **fields):
    def call(action, obj):
        name = f"{action}_truss_{op.replace('.', '_')}_json"
        ptr = lib.weft_call(name.encode(), json.dumps(obj).encode())
        try:
            return json.loads(ctypes.string_at(ptr))
        finally:
            lib.weft_free(ptr)

    release = dict(manifest_base64=b64((runtime / 'manifest.json').read_bytes()))
    response = call('compile', dict(protocol='truss-host/0.3', operation=op,
                                    input=dict(release=release, **fields)))
    if 'program' not in response:
        return response
    program = response['program']
    assert program['obligations'] == ['text_results', 'transaction_setup', 'checked_savepoint']
    with db.transaction(), psycopg.RawCursor(db) as cur:
        with db.transaction():
            cur.execute(program['setup']['sql'], [program['setup']['params'][0]['value']])
        with db.transaction() as tx:
            while 'program' in response:
                program = response['program']
                results = []
                for s in program['statements']:
                    try:
                        cur.execute(s['sql'], [p['value'] for p in s['params']] or None, prepare=False)
                    except psycopg.Error as exc:
                        results.append(dict(error=dict(sqlstate=exc.sqlstate, **{'class': 'native'})))
                        break
                    assert len(cur.description or []) == s['columns']
                    results.append(dict(rows=cur.fetchall() if cur.description else []))
                    while cur.nextset():
                        assert not cur.description
                response = call('check', dict(program=program, results=dict(statements=results)))
            result = response
            if result['outcome'] != 'ok':
                raise psycopg.Rollback(tx)
    return result


def reference(db, action):
    db.execute('BEGIN READ WRITE')
    host = adopt_psycopg_host(db, statement_timeout_ms=30000, operation_timeout_ms=60000)
    assembly = create_reference_assembly(CatalogRuntimeConfiguration(), host).value
    value = action(assembly, host.adopt_transaction(access_mode='read_write').value)
    assert hasattr(value, 'value'), value
    value = value.value
    assert host.detach()
    db.commit()
    return value


def install(db, python):
    roles = dict(key_reuse=sys.argv[3] if len(sys.argv)>3 else 'allow', owner_role='runtime_owner', registrar_role='runtime_registrar')
    if python:
        assert reference(db, lambda a, t: a.install_in_transaction(t, **roles)).installation_id
    else:
        files = {p.name: p.read_text() for p in runtime.iterdir()
                 if p.suffix == '.sql' or p.name == 'installation.json' or p.name.endswith('person-entrypoints.json')}
        fields = dict(files=files, **roles)
        assert run(db, 'installation.install', **dict(fields, owner_role='pg_bad'))['code'] == 'invalid_roles'
        with db.transaction(force_rollback=True):
            db.execute("CREATE ROLE outsider; ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO outsider")
            refused = run(db, 'installation.install', **fields)
            assert refused['code'] == 'incompatible' and 'Python installer' in refused['detail']['message']
            assert db.execute("SELECT to_regnamespace('truss')").fetchone() == (None,)
        for setup, reason in [
            ("CREATE SCHEMA truss", "existing truss schema"),
            ("CREATE ROLE observer LOGIN; GRANT pg_read_all_data TO observer", "role membership"),
            ("""CREATE FUNCTION public.observe() RETURNS event_trigger LANGUAGE plpgsql
                AS $$ BEGIN END $$;
                CREATE EVENT TRIGGER observe ON ddl_command_end EXECUTE FUNCTION public.observe()""",
             "event trigger"),
        ]:
            with db.transaction(force_rollback=True):
                db.execute(setup)
                refused = run(db, 'installation.install', **fields)
                assert refused.get('code') == 'incompatible', (reason, refused)
                assert reason in refused['detail']['message'].lower(), (reason, refused)
                assert db.execute("SELECT to_regrole('runtime_owner')").fetchone() == (None,)
        db.execute("SET TIME ZONE 'Asia/Kathmandu'")
        db.execute("SET truss.install_key_reuse='forbid'")
        with db.transaction():
            db.execute("SET LOCAL DateStyle = 'German, DMY'; SET LOCAL IntervalStyle = 'sql_standard'; "
                       "SET LOCAL extra_float_digits = -15; SET LOCAL bytea_output = 'escape'")
            path = db.execute('SHOW search_path').fetchone()
            result = run(db, 'installation.install', **fields)
            assert result.get('value', {}).get('kind') == 'installed', result
            assert db.execute('SHOW DateStyle').fetchone() == ('German, DMY',)
            assert db.execute('SHOW TimeZone').fetchone() == ('Asia/Kathmandu',)
            assert db.execute('SHOW truss.install_key_reuse').fetchone() == ('forbid',)
            assert db.execute('SHOW search_path').fetchone() == path
        assert run(db, 'installation.install', **fields)['code'] == 'already_installed'
        db.execute("SET TIME ZONE 'UTC'")
    manifest, digest, _ = _release()
    with db.transaction(), db.cursor() as cur:
        verify_stored(cur, dict(manifest=manifest, sha256=digest), relation(cur))


def catalog(db, dsn, python, path):
    model = json.loads((go/'testdata/docs.umf.json').read_bytes())
    model['title'] = 'Ångström'
    model['vocabularies']['truss.graph'] = {'version': '0.1.0'}
    model['modules'][0]['elements'][0]['extensions']['truss.graph'] = {
        'scope': {'module': 'docs', 'element': 'Document-project'}}
    document = path/'docs.json'
    document.write_text(json.dumps(model, ensure_ascii=False) + '\r\n')
    db.execute('CREATE ROLE app_user LOGIN; CREATE ROLE app_reader; CREATE ROLE app_writer')
    db.execute('GRANT runtime_registrar TO app_user WITH SET FALSE')
    with psycopg.connect(dsn, user='app_user', autocommit=True) as person:
        if python:
            def accept(a, t):
                prepared = a.prepare_catalog((CatalogDocument('docs', 'r1', document.read_bytes()),))
                return a.accept_in_transaction(t, prepared, request_key='setup')
            reference(person, accept)
        else:
            bundle = path / 'catalog'
            subprocess.run([sys.executable, go.parents[1]/'scripts/build-go-catalog.py',
                            '--document', 'r1', document, '-o', bundle], check=True)
            raw = bundle.read_bytes()
            assert raw[16:48] == sha256((runtime/'manifest.json').read_bytes()).digest()
            end = 56 + int.from_bytes(raw[48:56], 'big')
            fields = dict(prepared_base64=b64(raw[56:end]), documents_base64=[b64(raw[end+16:-32])],
                          capability_profiles_base64=b64((runtime/'capability-profiles.json').read_bytes()),
                          request_key='setup')
            for replay in [False, True]:
                result = run(person, 'catalog.accept', **fields)
                assert result.get('value', {}).get('replayed') is replay, result
            fields['documents_base64'] = [b64(document.read_bytes()+b' ')]
            assert run(person, 'catalog.accept', **fields)['code'] == 'invalid_input'
    grant = dict(document_id='docs', module_id='docs', reader_role='app_reader', writer_role='app_writer')
    if python:
        reference(db, lambda a,t: a.configure_module_access_in_transaction(t, (ModuleAccessGrant(**grant),)))
    else:
        recipe = b64((runtime/'installation.json').read_bytes())
        def configure(*grants):
            return run(db, 'module_access.grant', grants=grants, installation_base64=recipe)
        result = configure(grant, dict(grant, writer_role='app_user'))
        assert [e['code'] for e in result['detail']['errors']] == [
            'duplicate_selection', 'duplicate_selection', 'unsafe_role'], result
        assert db.execute('SELECT count(*) FROM truss.module_access').fetchone() == (0,)
        missing = configure(dict(grant, module_id='absent', reader_role='absent'))
        assert [e['code'] for e in missing['detail']['errors']] == ['unknown_module', 'unknown_role']
        with db.transaction():
            db.execute("SET LOCAL search_path TO public")
            assert configure(grant)['value']['kind'] == 'granted'
            assert db.execute('SHOW search_path').fetchone() == ('public',)
        assert configure(grant)['value']['kind'] == 'granted'
    assert db.execute('SELECT count(*) FROM truss.module_access').fetchone() == (1,)


def snapshot(db, dsn):
    def dump(program, option):
        return subprocess.check_output([bin_dir / program, option, '--restrict-key=parity',
                                        '--dbname', dsn], text=True)
    result = {'schema': dump('pg_dump', '--schema-only'), 'roles': dump('pg_dumpall', '--roles-only')}
    # Even a rolled-back CREATE ROLE consumes an OID. Compare role identities.
    roles = dict(db.execute("SELECT oid::text,rolname FROM pg_roles"))
    for (name,) in db.execute("SELECT tablename FROM pg_tables WHERE schemaname='truss'"):
        rows = db.execute(f'SELECT to_jsonb(t) FROM ONLY truss."{name}" t').fetchall()
        for (row,) in rows:
            if name == 'runtime_initialization_custody':
                # Independently verified against this database above.
                continue
            if name == 'catalog_acceptance_report':
                raw = bytes.fromhex(row.pop('report_bytes')[2:])
                report = json.loads(raw)
                assert db.execute('SELECT report_sha256 FROM truss.catalog_registration_request').fetchone()[0] == sha256(raw).digest()
                report['actorOid'] = roles[report['actorOid']]
                for k in ('registrationId', 'installationId', 'writerXid', 'acceptedAt'):
                    del report[k]
                row['report'] = report
            if name == 'runtime_feed_transaction_configuration':
                assert row.pop('writer_xid') == db.execute('SELECT writer_xid::text FROM truss.catalog_registration_request').fetchone()[0]
            if name == 'catalog_registration_request':
                del row['report_sha256'], row['writer_xid']
            for k in ('actor_oid', 'owner_oid', 'registrar_oid'):
                if k in row:
                    row[k] = roles[row[k]]
            for k in ('registration_id', 'installation_id', 'source_epoch', 'epoch'):
                if k in row:
                    assert UUID(row.pop(k)).version == 4
            if name == 'reader_catalog_validator_secret':
                assert len(bytes.fromhex(row.pop('secret')[2:])) == 32
            for k in ('genesis_at', 'accepted_at'):
                row.pop(k, None)
            result.setdefault(name, []).append(json.dumps(row, sort_keys=True))
    for value in result.values():
        if isinstance(value, list):
            value.sort()
    return result


def cluster(path, python):
    data = path / 'data'
    subprocess.run([bin_dir/'initdb', '-U', 'postgres', '-A', 'trust', '--no-locale',
                    '-E', 'UTF8', '-D', data], check=True, stdout=subprocess.DEVNULL)
    ctl = [bin_dir/'pg_ctl', '-D', data, '-w']
    subprocess.run([*ctl, '-l', path/'log', '-o', f"-k {path} -h '' -c timezone=UTC", 'start'], check=True)
    try:
        dsn = f'host={path} user=postgres dbname=postgres options=-cstatement_timeout=30000'
        with psycopg.connect(dsn, autocommit=True) as db:
            assert db.info.server_version == 180006
            install(db, python)
            before = snapshot(db, dsn)
            catalog(db, dsn, python, path)
            return {**before, **{'after/'+k:v for k,v in snapshot(db, dsn).items()}}
    finally:
        subprocess.run([*ctl, 'stop'], check=True)


Path('.cache').mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir=Path('.cache').resolve()) as root:
    root = Path(root)
    for name in ('a', 'b'):
        (root/name).mkdir()
    expected, actual = cluster(root/'a', True), cluster(root/'b', False)
    assert expected.keys() == actual.keys()
    for key in expected:
        if expected[key] != actual[key]:
            diff = difflib.unified_diff(str(expected[key]).splitlines(), str(actual[key]).splitlines())
            raise AssertionError((key, '\n'.join(diff)[:1500]))
    print('Matched schema, ACLs, roles and stored records before and after acceptance and grants.')
