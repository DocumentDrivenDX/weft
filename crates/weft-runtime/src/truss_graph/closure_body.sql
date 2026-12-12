-- SPDX-License-Identifier: MIT OR Apache-2.0
WITH bodies AS MATERIALIZED (
    SELECT p.prosqlbody::pg_catalog.text AS tree
    FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) p.pronamespace
    WHERE n.nspname OPERATOR(pg_catalog.=) 'truss' AND p.proname OPERATOR(pg_catalog.=) $1::pg_catalog.text
), body AS MATERIALIZED (
    SELECT tree FROM bodies WHERE (SELECT pg_catalog.count(*) FROM bodies) OPERATOR(pg_catalog.=) 1 AND tree IS NOT NULL
), references_in_body AS (
    SELECT DISTINCT m[1] AS field, a[1]::pg_catalog.oid AS oid
    FROM body,
         pg_catalog.regexp_matches(tree,
             $pattern$ :(relid|funcid|opfuncid|aggfnoid|winfnoid|opno|opnos|eqop|sortop) ([0-9]+|\(o(?: [0-9]+)+\))$pattern$,
             'g') AS match(m),
         pg_catalog.regexp_matches(m[2], '[0-9]+', 'g') AS number(a)
    WHERE a[1] OPERATOR(pg_catalog.<>) '0'
), relation_names AS (
    SELECT CASE WHEN c.oid IS NULL THEN ref.oid::pg_catalog.text
           ELSE pg_catalog.format('%s.%s', n.nspname, c.relname) END AS name
    FROM references_in_body ref
    LEFT JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) ref.oid
    LEFT JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) c.relnamespace
    WHERE ref.field OPERATOR(pg_catalog.=) 'relid'
), function_names AS (
    SELECT CASE WHEN p.oid IS NULL THEN ref.oid::pg_catalog.text ELSE
        pg_catalog.format('%s.%s(%s)', n.nspname, p.proname,
            coalesce((SELECT pg_catalog.string_agg(pg_catalog.format_type(a.t, NULL), ', ' ORDER BY a.i)
                      FROM pg_catalog.unnest(p.proargtypes::pg_catalog.oid[]) WITH ORDINALITY a(t,i)), ''))
        END AS name
    FROM references_in_body ref
    LEFT JOIN pg_catalog.pg_proc p ON p.oid OPERATOR(pg_catalog.=) ref.oid
    LEFT JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) p.pronamespace
    WHERE ref.field IN ('funcid', 'opfuncid', 'aggfnoid', 'winfnoid')
), operator_names AS (
    SELECT CASE WHEN o.oid IS NULL THEN ref.oid::pg_catalog.text ELSE
        pg_catalog.format('%s.%s(%s, %s)', n.nspname, o.oprname,
            CASE WHEN o.oprleft OPERATOR(pg_catalog.=) 0 THEN 'NONE' ELSE pg_catalog.format_type(o.oprleft, NULL) END,
            pg_catalog.format_type(o.oprright, NULL))
        END AS name
    FROM references_in_body ref
    LEFT JOIN pg_catalog.pg_operator o ON o.oid OPERATOR(pg_catalog.=) ref.oid
    LEFT JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) o.oprnamespace
    WHERE ref.field IN ('opno', 'opnos', 'eqop', 'sortop')
), tables AS (
    SELECT DISTINCT named.name, c.relkind::pg_catalog.text AS kind, coalesce(c.relrowsecurity, false) AS rls,
           (SELECT pg_catalog.count(*) FROM pg_catalog.pg_policy p WHERE p.polrelid OPERATOR(pg_catalog.=) c.oid)::pg_catalog.text AS policies,
           (SELECT pg_catalog.count(*) FROM pg_catalog.pg_rewrite r WHERE r.ev_class OPERATOR(pg_catalog.=) c.oid)::pg_catalog.text AS rules
    FROM pg_catalog.jsonb_array_elements_text($2::pg_catalog.jsonb) named(name)
    LEFT JOIN pg_catalog.pg_class c ON c.relnamespace OPERATOR(pg_catalog.=) (SELECT oid FROM pg_catalog.pg_namespace WHERE nspname OPERATOR(pg_catalog.=) 'truss')
        AND pg_catalog.format('truss.%s', c.relname) OPERATOR(pg_catalog.=) named.name
        -- Keep the declared name even when no eligible table matches.
        AND c.relowner OPERATOR(pg_catalog.=) (SELECT owner_oid FROM ONLY truss.catalog_runtime_installation)
        AND NOT EXISTS (
            SELECT 1 FROM pg_catalog.pg_inherits i
            WHERE i.inhparent OPERATOR(pg_catalog.=) c.oid OR i.inhrelid OPERATOR(pg_catalog.=) c.oid
        )
    WHERE named.name OPERATOR(pg_catalog.~~) 'truss.%'
)
SELECT pg_catalog.jsonb_build_object(
    'found', EXISTS (SELECT 1 FROM body),
    'relations', ARRAY(SELECT name FROM relation_names),
    'functions', ARRAY(SELECT name FROM function_names),
    'operators', ARRAY(SELECT name FROM operator_names),
    'tables', ARRAY(SELECT pg_catalog.jsonb_build_array(name, kind, rls, policies, rules) FROM tables)
)::pg_catalog.text
