-- SPDX-License-Identifier: MIT OR Apache-2.0
DECLARE
 old_path text := pg_catalog.current_setting('search_path');
 marker text := 'truss.current_query_protection_marker()';
BEGIN
 PERFORM pg_catalog.set_config('search_path','pg_catalog, pg_temp',true);
 IF current_setting('transaction_isolation')<>'read committed' OR current_setting('transaction_read_only')<>'off'
 THEN RAISE SQLSTATE 'WT007'; END IF;
 IF to_regprocedure(marker) IS NOT NULL THEN RAISE SQLSTATE 'WT005'; END IF;
 LOCK TABLE ONLY truss.catalog_runtime_installation IN SHARE ROW EXCLUSIVE MODE NOWAIT;
 IF to_regprocedure(marker) IS NOT NULL THEN RAISE SQLSTATE 'WT005'; END IF;
 IF current_user<>session_user OR current_setting('role')<>'none' OR NOT EXISTS(
    SELECT FROM pg_roles r CROSS JOIN truss.catalog_runtime_installation i
    WHERE r.rolname=session_user AND (r.rolsuper OR r.rolcreaterole AND pg_has_role(r.oid,i.owner_oid,'USAGE')))
 THEN RAISE SQLSTATE 'WT001'; END IF;
 IF NOT EXISTS(SELECT FROM truss.runtime_current_installation()
               WHERE release_id={release} AND release_sha256=current_setting('truss.runtime_digest'))
   OR NOT EXISTS(SELECT FROM truss.schema_head WHERE id=1 AND rev>=1 FOR SHARE NOWAIT)
 THEN RAISE SQLSTATE 'WT005'; END IF;
 PERFORM set_config('search_path',old_path,true);
END
