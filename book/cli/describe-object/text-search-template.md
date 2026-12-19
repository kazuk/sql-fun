# Text search template

For a PostgreSQL template named `public."My.Template"`, copy the ID with the
encoded dot intact.

```sh
sql-fun list-object --kind text-search-template
sql-fun describe-object 'text-search-template:public.My%2ETemplate'
```

Under `definition.attributes.value`, `init` identifies the function that
initializes a dictionary and `lexize` identifies the function that converts
tokens to lexemes. Each resolved name is an array of identifier components.
If the template omits `INIT`, `init` is `null`.

Use dependencies to find the exact callback overloads and dependents to find
dictionaries using the template. These lists can be partial. Templates have
no child definitions. CREATE locations and ALTER history are not retained.

See the [shared response](../describe-object.md#reading-a-description) for
`TextSearchTemplate` metadata states, source ranges and both relationship lists.
