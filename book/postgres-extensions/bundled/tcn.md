# tcn

A trigger function that sends notifications for table changes.

## Bundled versions

| PostgreSQL catalog | Extension version | Offline verification |
| --- | --- | --- |
| 17.6 | 1.0 | Initializes. Example loads from project schema. |
| 18.1 | 1.0 | Initializes. Example loads from project schema. |
| 19 snapshot | 1.0 | Initializes. Example loads from project schema. |

## SQL example

Put this definition in the project schema along with its table.

```sql
CREATE TABLE items (id integer);
CREATE TRIGGER notify_item AFTER INSERT ON items
FOR EACH ROW EXECUTE FUNCTION triggered_change_notification();
```

## Analysis boundaries

Trigger analysis checks the definition and function signature. It does not
send a notification or inspect listeners.

sql-fun loads SQL declarations offline. PostgreSQL installs the extension
and runs its code. sql-fun does not load the extension binary or verify
its ABI compatibility with the server.

[PostgreSQL manual](https://www.postgresql.org/docs/19/tcn.html)
