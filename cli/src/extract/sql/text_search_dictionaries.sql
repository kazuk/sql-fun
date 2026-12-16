SELECT COALESCE(json_agg(json_build_object(
  'schema', n.nspname, 'name', d.dictname,
  'template_schema', tn.nspname, 'template_name', t.tmplname,
  'options', d.dictinitoption
) ORDER BY n.nspname, d.dictname), '[]'::json)
FROM pg_ts_dict d
JOIN pg_namespace n ON n.oid = d.dictnamespace
JOIN pg_ts_template t ON t.oid = d.dicttemplate
JOIN pg_namespace tn ON tn.oid = t.tmplnamespace
WHERE n.nspname = 'pg_catalog' AND d.oid < 16384;
