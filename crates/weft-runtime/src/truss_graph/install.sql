-- SPDX-License-Identifier: MIT OR Apache-2.0
DECLARE
 old_path text := pg_catalog.current_setting('search_path');
 old_zone text := pg_catalog.current_setting('TimeZone');
 old_style text := pg_catalog.current_setting('DateStyle');
 old_reuse text := coalesce(pg_catalog.current_setting('truss.install_key_reuse',true),'');
 own text := {owner};
 client text := {registrar};
 config jsonb := {settings}::jsonb;
 actor oid;
 owner_id oid;
 client_id oid;
 ns oid;
 obj record;
 old_role text;
 a timestamptz;
 b timestamptz;
 inst uuid;
 witness bytea;
 horizon json;
 candidates json;
 bounds text[];
 stamp text := 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"';
 public_calls text := {public};
 client_calls text := {client};
 admin_calls text := {admin};
BEGIN
 PERFORM pg_catalog.set_config('search_path','pg_catalog, pg_temp',true);
 SELECT oid INTO STRICT actor FROM pg_roles WHERE rolname=session_user;
 PERFORM set_config('TimeZone','UTC',true), set_config('DateStyle','ISO, MDY',true),
         set_config('truss.install_key_reuse','{reuse}',true);
 {ddl}

 ns := 'truss'::regnamespace;
 IF (SELECT value FROM truss.setting WHERE key='key_reuse') IS DISTINCT FROM '"{reuse}"'::jsonb
    OR EXISTS(SELECT FROM pg_class WHERE relnamespace=ns AND relowner<>actor)
    OR EXISTS(SELECT FROM pg_proc WHERE pronamespace=ns AND proowner<>actor)
    OR EXISTS(SELECT FROM pg_type WHERE typnamespace=ns AND typowner<>actor)
 THEN RAISE SQLSTATE 'WT006'; END IF;
 FOREACH old_role IN ARRAY ARRAY[own,client] LOOP
   EXECUTE format('CREATE ROLE %I NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS',old_role);
 END LOOP;
 SELECT oid INTO STRICT owner_id FROM pg_roles WHERE rolname=own;
 SELECT oid INTO STRICT client_id FROM pg_roles WHERE rolname=client;
 EXECUTE format('ALTER SCHEMA truss OWNER TO %I',own);
 REVOKE ALL ON SCHEMA truss FROM PUBLIC;
 FOR obj IN SELECT oid,relkind,relname FROM pg_class WHERE relnamespace=ns AND relkind NOT IN ('i','I') ORDER BY oid LOOP
   EXECUTE format('ALTER %s truss.%I OWNER TO %I',CASE WHEN obj.relkind='S' THEN 'SEQUENCE' ELSE 'TABLE' END,obj.relname,own);
   EXECUTE format('REVOKE ALL ON %s truss.%I FROM PUBLIC',CASE WHEN obj.relkind='S' THEN 'SEQUENCE' ELSE 'TABLE' END,obj.relname);
 END LOOP;
 FOR obj IN SELECT oid::regprocedure sig FROM pg_proc WHERE pronamespace=ns ORDER BY oid LOOP
   EXECUTE format('ALTER ROUTINE %s OWNER TO %I',obj.sig,own);
   EXECUTE format('REVOKE ALL ON ROUTINE %s FROM PUBLIC',obj.sig);
 END LOOP;
 FOR obj IN SELECT typname,typtype FROM pg_type WHERE typnamespace=ns AND typtype<>'b' ORDER BY oid LOOP
   IF obj.typtype IN ('d','e') THEN EXECUTE format('ALTER TYPE truss.%I OWNER TO %I',obj.typname,own); END IF;
   EXECUTE format('REVOKE ALL ON TYPE truss.%I FROM PUBLIC',obj.typname);
 END LOOP;
 EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I REVOKE ALL ON FUNCTIONS FROM PUBLIC',own);
 EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I REVOKE ALL ON TYPES FROM PUBLIC',own);
 EXECUTE format('GRANT USAGE ON SCHEMA truss TO %I',client);
 GRANT USAGE ON SCHEMA truss TO PUBLIC;
 EXECUTE 'GRANT EXECUTE ON FUNCTION '||public_calls||' TO PUBLIC';
 EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO %I',client_calls,client);
 EXECUTE 'GRANT EXECUTE ON FUNCTION '||admin_calls||' TO CURRENT_USER';
 COMMENT ON SCHEMA truss IS 'Truss installed runtime: exact active release and layout from truss.runtime_current_installation()';

 -- Compare effective native ACL entries, including grantor and grant option.
 IF EXISTS(
   WITH objects(k,id,holder,acl) AS (
     SELECT 'n'::"char",oid,nspowner,nspacl FROM pg_namespace WHERE oid=ns
     UNION ALL SELECT CASE relkind WHEN 'S' THEN 's' ELSE 'r' END::"char",oid,relowner,relacl
       FROM pg_class WHERE relnamespace=ns AND relkind NOT IN ('i','I')
     UNION ALL SELECT 'f',oid,proowner,proacl FROM pg_proc WHERE pronamespace=ns
     UNION ALL SELECT 'T',oid,typowner,typacl FROM pg_type WHERE typnamespace=ns
   ), actual AS (
     SELECT k,id,x.* FROM objects CROSS JOIN LATERAL aclexplode(coalesce(acl,acldefault(k,holder))) x
   ), expected AS (
     SELECT k,id,x.* FROM objects CROSS JOIN LATERAL aclexplode(acldefault(k,owner_id)) x
       WHERE x.grantee=owner_id OR k='T' AND acl IS NULL
     UNION ALL SELECT 'n',ns,owner_id,who,'USAGE',false FROM unnest(ARRAY[0::oid,client_id]) who
     UNION ALL SELECT 'f',sig::regprocedure::oid,owner_id,who,'EXECUTE',false
       FROM (VALUES(public_calls,0::oid),(client_calls,client_id),(admin_calls,actor)) v(sigs,who)
       CROSS JOIN LATERAL unnest(string_to_array(sigs,', ')) sig
   )
   (TABLE actual EXCEPT TABLE expected) UNION ALL (TABLE expected EXCEPT TABLE actual)
 ) OR EXISTS(SELECT FROM pg_attribute t JOIN pg_class c ON c.oid=t.attrelid
              WHERE c.relnamespace=ns AND t.attacl IS NOT NULL)
   OR EXISTS(SELECT FROM pg_class WHERE relnamespace=ns AND relowner<>owner_id)
   OR EXISTS(SELECT FROM pg_proc WHERE pronamespace=ns AND proowner<>owner_id)
   OR EXISTS(SELECT FROM pg_type WHERE typnamespace=ns AND typowner<>owner_id)
   OR (SELECT nspowner FROM pg_namespace WHERE oid=ns)<>owner_id
   OR EXISTS(SELECT FROM pg_roles WHERE oid IN (owner_id,client_id)
       AND (rolcanlogin OR rolinherit OR rolsuper OR rolcreaterole OR rolcreatedb OR rolreplication OR rolbypassrls))
   OR (SELECT count(*) FROM pg_default_acl WHERE defaclrole=owner_id AND defaclnamespace=0
       AND defaclobjtype IN ('f','T') AND NOT EXISTS (SELECT FROM aclexplode(defaclacl) x WHERE x.grantee<>owner_id))<>2
   OR pg_has_role(client_id,owner_id,'MEMBER')
 THEN RAISE SQLSTATE 'WT006'; END IF;

 INSERT INTO truss.catalog_runtime_installation(singleton,installation_id,release_id,release_sha256,
    layout_profile,preparation_configuration,owner_oid,registrar_oid,genesis_at)
 SELECT true,gen_random_uuid(),{release},current_setting('truss.runtime_digest'),config->'layoutProfile',
    config,owner_id,client_id,accepted_at FROM truss.schema_rev WHERE rev=0
 RETURNING installation_id INTO STRICT inst;

 -- One clock window in this backend, transaction and database. The two
 -- month anchors can differ when the initializer straddles midnight.
 WITH anchors AS (SELECT date_trunc('month',a) t UNION SELECT date_trunc('month',b)),
 pairs AS (SELECT l.t-interval '1 month' lo,u.t+interval '13 months' hi
           FROM anchors l JOIN anchors u ON l.t<=u.t)
 SELECT json_agg(json_build_object('lowerUtc',to_char(lo,stamp),'upperUtc',to_char(hi,stamp)) ORDER BY lo,hi),
        array_agg(format('FOR VALUES FROM (%L) TO (%L)',lo,hi))
 INTO candidates,bounds FROM pairs;
 SELECT array_to_json(ARRAY(SELECT value FROM json_each(row_to_json(r)))) INTO STRICT horizon
 FROM ({relations}) r WHERE relname='journal_runtime_horizon';
 IF b-a NOT BETWEEN interval '0' AND interval '300 seconds' OR current_setting('TimeZone')<>'UTC'
   OR json_array_length(horizon)<>11 OR (horizon->>7=ANY(bounds)) IS NOT TRUE THEN RAISE SQLSTATE 'WT006'; END IF;

 -- Only fixed ASCII keys, native IDs, hashes, timestamps and the exact
 -- horizon row occur here. Preserve spaces inside the partition literal.
 witness := convert_to(replace(replace(json_build_object(
    'backendPid',pg_backend_pid(),'candidateBoundPairs',candidates,
    'clockAfterUtc',to_char(b,stamp),'clockBeforeUtc',to_char(a,stamp),
    'databaseOid',(SELECT oid::bigint FROM pg_database WHERE datname=current_database()),
    'initializerSha256', {initializer},'installationId',inst,'installerSha256',{installer},
    'originalRelation',horizon,'ownerOid',owner_id::bigint,'profile','truss-journal-horizon-initialization/0.1',
    'runtimeManifestSha256',current_setting('truss.runtime_digest'),'timeZone','UTC','writerXid',pg_current_xact_id()::text
 )::text, ' : ', ':'), ', ', ','),'UTF8');
 INSERT INTO truss.runtime_initialization_custody(installation_id,witness_bytes) VALUES(inst,witness);
 IF NOT EXISTS(SELECT FROM ONLY truss.runtime_initialization_custody
   WHERE installation_id=inst AND witness_bytes=witness AND witness_sha256=sha256(witness))
 THEN RAISE SQLSTATE 'WT006'; END IF;
 PERFORM set_config('truss.install_key_reuse',old_reuse,true),set_config('TimeZone',old_zone,true),
         set_config('DateStyle',old_style,true);
 PERFORM set_config('search_path',old_path,true);
END
