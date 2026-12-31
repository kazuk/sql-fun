SELECT COALESCE(json_agg(json_build_object(
  'schema', n.nspname, 'name', p.prsname,
  'start', callbacks.names[1], 'gettoken', callbacks.names[2],
  'end', callbacks.names[3], 'lextypes', callbacks.names[4],
  'headline', callbacks.names[5]
) ORDER BY n.nspname, p.prsname), '[]'::json)
FROM pg_ts_parser p
JOIN pg_namespace n ON n.oid = p.prsnamespace
CROSS JOIN LATERAL (
  SELECT array_agg(
    CASE WHEN f.oid IS NOT NULL THEN format('%I.%I', fn.nspname, f.proname) END
    ORDER BY slot.position
  ) AS names
  FROM unnest(ARRAY[p.prsstart, p.prstoken, p.prsend, p.prslextype, p.prsheadline])
    WITH ORDINALITY AS slot(callback, position)
  LEFT JOIN pg_proc f ON f.oid = slot.callback
  LEFT JOIN pg_namespace fn ON fn.oid = f.pronamespace
) callbacks
WHERE n.nspname = 'pg_catalog' AND p.oid < 16384;
