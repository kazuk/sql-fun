# Operator class

PostgreSQL can use the same class name for different index access methods.
Keep the method suffix when copying the ID.

```sh
sql-fun list-object --schema-level builtin --kind operator-class
sql-fun describe-object --schema-level builtin 'operator-class:pg_catalog.int4_ops:btree'
```

The attributes include the qualified name, access method, family resource ID,
input type and default flag. A null `storage` means no separate storage type
was recorded.

Children list strategy operators and support functions owned by this class.
Each entry gives the member name, number and left and right slot types.
These types describe the slot and may differ from the function arguments.
An ordering operator can also specify an ordering family. Members shared by
the family or owned by another class are excluded. If ownership information
is incomplete, the list is marked `partial` or `not_retained`.

The `name` components and `access_method` identify the object.
Each child gives its `kind` (Operator or Function), strategy or support
`number`, slot type references `left` and `right`, member `name` components
and optional `order_family` ID for ordering operators.

Follow `family` to the parent. Both `input_type` and optional `storage`
use name components. The `default` flag identifies a default class.
CREATE and ALTER locations are unavailable. Both directions of direct
relationships can be incomplete.

See the [shared response](../describe-object.md#reading-a-description) for
`OperatorClass` metadata states, source ranges and both relationship lists.
