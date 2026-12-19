# Text search dictionary

To find which template a PostgreSQL dictionary uses, copy its ID exactly
as listed, including any encoded punctuation.

```sh
sql-fun list-object --kind text-search-dictionary
sql-fun describe-object 'text-search-dictionary:public.My%2EWords'
```

The attributes have status `partial`. The `template` array contains the
resolved name components in order. For example, `["public", "My.Template"]`
identifies `public."My.Template"`. The `options` status is `not_retained`
even when the declaration supplied options. You cannot tell from this
output whether any options were set.

Use the template ID in dependencies to inspect the template itself.
Dependency and dependent lists can be incomplete. Dictionaries have no
child definitions. Creation locations and ALTER history are not retained.

See the [shared response](../describe-object.md#reading-a-description) for
`TextSearchDictionary` metadata states, source ranges and both relationship lists.
