-- SPDX-License-Identifier: MIT OR Apache-2.0
DECLARE
 original text := pg_catalog.current_setting('search_path');
 matched boolean;
 db oid;
BEGIN
 PERFORM pg_catalog.set_config('search_path','pg_catalog, pg_temp',true);
 IF NOT pg_try_advisory_xact_lock(1953658227,1735549296) THEN RAISE SQLSTATE '55P03'; END IF;
 IF current_user<>session_user OR current_setting('role')<>'none'
    OR NOT (SELECT rolsuper FROM pg_roles WHERE rolname=session_user) THEN RAISE SQLSTATE 'WT001'; END IF;
 IF current_setting('transaction_read_only')='on' THEN RAISE SQLSTATE '25006'; END IF;
 IF current_setting('server_version_num')::int NOT BETWEEN {baseline} AND ({baseline}/10000+1)*10000-1
 THEN RAISE SQLSTATE 'WT002'; END IF;
 IF current_setting('transaction_isolation')<>'read committed' THEN RAISE SQLSTATE 'WT007'; END IF;
 IF to_regnamespace('truss') IS NOT NULL THEN
   IF EXISTS(SELECT 1 FROM pg_class c WHERE c.relnamespace='truss'::regnamespace
       AND c.relname='catalog_runtime_installation' AND c.relkind='r' AND c.relpersistence='p'
       AND NOT (c.relrowsecurity OR c.relforcerowsecurity OR c.relhasrules OR c.relispartition)
       AND NOT EXISTS(SELECT FROM pg_inherits WHERE inhparent=c.oid)
       AND (SELECT bool_and(attgenerated='') AND count(*) FILTER (WHERE
           (attname IN ('release_id','release_sha256') AND atttypid='text'::regtype)
           OR (attname='singleton' AND atttypid='bool'::regtype)
           OR (attname IN ('layout_profile','managed_grants') AND atttypid='jsonb'::regtype))=5
           FROM pg_attribute WHERE attrelid=c.oid AND attnum>0 AND NOT attisdropped)) THEN
     SELECT count(*)=1 AND bool_and(release_id={release} AND release_sha256=current_setting('truss.runtime_digest')
       AND layout_profile={layout}::jsonb
       AND managed_grants='{{"interfaceVersion":"truss-managed-grants/0.1","roles":[],"observations":[]}}'::jsonb)
       INTO matched FROM ONLY truss.catalog_runtime_installation WHERE singleton;
     IF matched THEN RAISE SQLSTATE 'WT004'; END IF;
   END IF;
   RAISE SQLSTATE 'WT008';
 END IF;
 IF EXISTS(SELECT FROM pg_roles WHERE rolname IN ({owner},{registrar})) THEN RAISE SQLSTATE 'WT003'; END IF;
 IF EXISTS(SELECT FROM pg_event_trigger WHERE evtenabled<>'D') THEN RAISE SQLSTATE 'WT009'; END IF;
 IF EXISTS(SELECT FROM pg_auth_members WHERE member>=16384) THEN RAISE SQLSTATE 'WT010'; END IF;
 -- Shared dependencies include ownership, ACLs, column grants and default ACLs.
 SELECT oid INTO db FROM pg_database WHERE datname=current_database();
 IF EXISTS(SELECT FROM pg_shdepend d JOIN pg_roles r ON r.oid=d.refobjid
     WHERE d.refclassid='pg_authid'::regclass AND r.oid>=16384 AND r.rolname<>session_user
       AND (d.dbid=db OR (d.classid='pg_database'::regclass AND d.objid=db)))
 THEN RAISE SQLSTATE 'WT005'; END IF;
 PERFORM set_config('search_path',original,true);
END
