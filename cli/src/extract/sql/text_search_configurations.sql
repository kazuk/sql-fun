SELECT COALESCE(json_agg(json_build_object(
  'schema', n.nspname, 'name', c.cfgname,
  'parser_schema', parser_namespace.nspname, 'parser_name', p.prsname
) ORDER BY n.nspname, c.cfgname), '[]'::json)
FROM pg_ts_config c
JOIN pg_namespace n ON n.oid = c.cfgnamespace
JOIN pg_ts_parser p ON p.oid = c.cfgparser
JOIN pg_namespace parser_namespace ON parser_namespace.oid = p.prsnamespace
WHERE n.nspname = 'pg_catalog' AND c.oid < 16384;
