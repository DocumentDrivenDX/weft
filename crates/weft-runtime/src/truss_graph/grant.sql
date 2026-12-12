-- SPDX-License-Identifier: MIT OR Apache-2.0
DECLARE
 old_path text := pg_catalog.current_setting('search_path');
 batch jsonb := {batch}::pg_catalog.jsonb;
 g record;
 who text;
 item record;
BEGIN
 PERFORM pg_catalog.set_config('search_path','pg_catalog, pg_temp',true);
 FOR g IN SELECT * FROM jsonb_to_recordset(batch) AS b(document_id text,module_id text,reader_role text,writer_role text) LOOP
   PERFORM FROM truss.module_access WHERE document_id=g.document_id AND module=g.module_id FOR UPDATE NOWAIT;
   INSERT INTO truss.module_access AS m(document_id,module,reader_role,writer_role)
     VALUES(g.document_id,g.module_id,g.reader_role,g.writer_role)
     ON CONFLICT(document_id,module) DO UPDATE SET reader_role=excluded.reader_role,writer_role=excluded.writer_role
     WHERE (m.reader_role,m.writer_role) IS DISTINCT FROM (excluded.reader_role,excluded.writer_role);
   FOREACH who IN ARRAY ARRAY[g.reader_role,g.writer_role] LOOP
     EXECUTE format('GRANT USAGE ON SCHEMA truss TO %I',who);
     EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO %I',{reader},who);
   END LOOP;
   EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO %I',{writer},g.writer_role);
 END LOOP;
 FOR who IN SELECT DISTINCT writer_role FROM truss.module_access LOOP
   EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO %I',{all_writers},who);
 END LOOP;
 FOR item IN SELECT p.oid::regprocedure sig,a.grantee FROM pg_proc p
   CROSS JOIN LATERAL aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a
   WHERE p.oid=ANY(string_to_array({closed},', ')::regprocedure[])
     AND a.privilege_type='EXECUTE' AND a.grantee<>p.proowner
 LOOP
   EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM %s CASCADE',item.sig,
     CASE WHEN item.grantee=0 THEN 'PUBLIC' ELSE item.grantee::regrole::text END);
 END LOOP;
 IF EXISTS(SELECT FROM jsonb_to_recordset(batch) AS b(document_id text,module_id text,reader_role text,writer_role text)
     WHERE NOT EXISTS(SELECT FROM truss.module_access m WHERE (m.document_id,m.module,m.reader_role,m.writer_role)
         =(b.document_id,b.module_id,b.reader_role,b.writer_role)))
 THEN RAISE SQLSTATE 'WT005'; END IF;
 PERFORM set_config('search_path',old_path,true);
END
