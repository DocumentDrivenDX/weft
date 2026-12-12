-- SPDX-License-Identifier: MIT OR Apache-2.0
WITH RECURSIVE batch AS (
 SELECT n-1 idx, item->>'document_id' doc, item->>'module_id' module,
   item->>'reader_role' reader, item->>'writer_role' writer
 FROM pg_catalog.jsonb_array_elements($1::pg_catalog.jsonb) WITH ORDINALITY b(item,n)
), requested AS (
 SELECT idx,pg_catalog.unnest(ARRAY[reader,writer]) role_name FROM batch
), memberships(role_name,id) AS (
 SELECT role_name,r.oid FROM requested JOIN pg_catalog.pg_roles r ON r.rolname=role_name
 UNION SELECT m.role_name,a.roleid FROM memberships m JOIN pg_catalog.pg_auth_members a ON a.member=m.id
), unsafe AS (
 SELECT DISTINCT role_name FROM memberships m JOIN pg_catalog.pg_roles r ON m.id=r.oid
 CROSS JOIN truss.catalog_runtime_installation i
 WHERE r.rolcanlogin OR r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls
   OR r.oid IN (i.owner_oid,i.registrar_oid)
   OR r.rolname IN ('pg_read_server_files','pg_write_server_files','pg_execute_server_program')
   OR pg_catalog.has_schema_privilege(r.oid,'truss','CREATE')
   OR EXISTS(SELECT FROM pg_catalog.pg_class c WHERE c.relnamespace='truss'::pg_catalog.regnamespace AND (
     (c.relkind IN ('r','p') AND
       (pg_catalog.has_table_privilege(r.oid,c.oid,'SELECT,INSERT,UPDATE,DELETE,TRUNCATE,REFERENCES,TRIGGER,MAINTAIN')
        OR pg_catalog.has_any_column_privilege(r.oid,c.oid,'SELECT,INSERT,UPDATE,REFERENCES')))
     OR (c.relkind='S' AND pg_catalog.has_sequence_privilege(r.oid,c.oid,'USAGE,SELECT,UPDATE'))))
), problems AS (
 SELECT idx,'duplicate_selection' code FROM batch JOIN
   (SELECT doc,module FROM batch GROUP BY doc,module HAVING count(*)>1) d USING(doc,module)
 UNION ALL SELECT idx,'unknown_module' FROM batch b WHERE NOT EXISTS(
   SELECT FROM truss.schema_doc d CROSS JOIN LATERAL pg_catalog.jsonb_array_elements(d.document::pg_catalog.jsonb->'modules') m
   WHERE d.doc_id=b.doc AND d.rev=(SELECT max(rev) FROM truss.schema_doc WHERE doc_id=b.doc) AND m->>'id'=b.module)
 UNION ALL SELECT idx,'unknown_role' FROM requested q WHERE NOT EXISTS(SELECT FROM memberships m WHERE m.role_name=q.role_name)
 UNION ALL SELECT idx,'unsafe_role' FROM requested JOIN unsafe USING(role_name)
)
SELECT coalesce(pg_catalog.json_agg(pg_catalog.json_build_object('index',idx::pg_catalog.text,'code',code)
 ORDER BY idx,code)::pg_catalog.text,'[]') FROM problems
