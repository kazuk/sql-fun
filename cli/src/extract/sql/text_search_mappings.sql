SELECT COALESCE(json_agg(m ORDER BY m.schema, m.name, m.token), '[]'::json)
FROM (
  SELECT n.nspname AS schema, c.cfgname AS name, tok.alias AS token,
         string_agg(format('%I.%I', dn.nspname, d.dictname), ', ' ORDER BY a.mapseqno) AS dictionaries
  FROM pg_ts_config c
  JOIN pg_namespace n ON n.oid = c.cfgnamespace
  JOIN pg_ts_config_map a ON a.mapcfg = c.oid
  JOIN LATERAL ts_token_type(c.cfgparser) tok ON tok.tokid = a.maptokentype
  JOIN pg_ts_dict d ON d.oid = a.mapdict
  JOIN pg_namespace dn ON dn.oid = d.dictnamespace
  WHERE n.nspname = 'pg_catalog' AND c.oid < 16384
  GROUP BY n.nspname, c.cfgname, tok.alias
) m;
