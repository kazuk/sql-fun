# ALTER EVENT TRIGGER and DROP EVENT TRIGGER

## PostgreSQL

Use the exact database-wide name from [CREATE EVENT TRIGGER](create-event-trigger.md).
The search path does not affect this lookup. A rename preserves the event,
tag filter, function, mode, owner and extension membership. The old name
becomes available immediately. A missing target or an occupied destination
leaves the declaration unchanged.

```sql
ALTER EVENT TRIGGER audit_table_ddl DISABLE;
ALTER EVENT TRIGGER audit_table_ddl RENAME TO audit_ddl;
ALTER EVENT TRIGGER audit_ddl OWNER TO CURRENT_USER;
ALTER EVENT TRIGGER audit_ddl ENABLE ALWAYS;
```

New triggers start in the ordinary enabled mode. Analysis records the latest
of `ENABLE`, `ENABLE REPLICA`, `ENABLE ALWAYS` and `DISABLE`. It resolves named
owners and retains `CURRENT_ROLE`, `CURRENT_USER` and `SESSION_USER` symbolically.
PostgreSQL enforces ownership and superuser requirements. Static analysis
does not check runtime privileges or fire triggers.

Outside the owning extension's script, detach a member before dropping it.
Neither `CASCADE` nor `IF EXISTS` bypasses extension membership.

```sql
ALTER EXTENSION audit_tools DROP EVENT TRIGGER audit_ddl;
DROP EVENT TRIGGER audit_ddl RESTRICT;
```

Detaching alone preserves the trigger. Dropping it removes it from later
lookups and leaves its function available. Use `DROP EVENT TRIGGER IF EXISTS`
to tolerate an absent name.
