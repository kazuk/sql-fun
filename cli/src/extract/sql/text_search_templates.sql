SELECT COALESCE(json_agg(json_build_object(
  'schema', n.nspname, 'name', t.tmplname,
  'init', CASE WHEN i.oid IS NOT NULL THEN format('%I.%I', ni.nspname, i.proname) END,
  'lexize', format('%I.%I', nl.nspname, l.proname)
) ORDER BY n.nspname, t.tmplname), '[]'::json)
FROM pg_ts_template t
JOIN pg_namespace n ON n.oid = t.tmplnamespace
LEFT JOIN pg_proc i ON i.oid = t.tmplinit
LEFT JOIN pg_namespace ni ON ni.oid = i.pronamespace
JOIN pg_proc l ON l.oid = t.tmpllexize
JOIN pg_namespace nl ON nl.oid = l.pronamespace
WHERE n.nspname = 'pg_catalog' AND t.oid < 16384;
