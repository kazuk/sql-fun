# Using the Server API via `sql-fun api`

Stream JSON Lines requests to the authenticated, shared per-user
`sql-fun-server`. Install both `sql-fun-cli` and `sql-fun-server` and make the
server executable available on `PATH`, or set `SQL_FUN_SERVER` to its path.
The [method reference](methods.md) describes the server's declared request and
result schemas. For a direct connection without the CLI bridge, see
[connection and authentication](initialize.md).

```sh
printf '%s\n' '{"method":"echo","params":{"hello":[1,null,true]}}' |
  sql-fun api --user alice
```

The diagnostic `echo` method returns its object or array parameters unchanged.
It needs no datasource or schema setup. For example, stdout contains a response
like this (the client assigns the ID):

```json
{"jsonrpc":"2.0","id":1,"result":{"hello":[1,null,true]}}
```

For command syntax and options, see the [`sql-fun api` CLI reference](../cli/api.md).

## Connection and launch choices

`--user` selects the server namespace and overrides `USER`. Supply either;
a missing or invalid user is an error. The server is shared by commands using
the same user. A successful existing connection is reused without launching
another server. After the last client disconnects, the shared server retains its
cache for 180 seconds by default, then shuts down. A connection during that period
reuses the server and cancels the pending shutdown. A later command can launch a
new server after normal idle shutdown removes its registration.

To change the idle period for a newly launched server, set
`SQL_FUN_SERVER_IDLE_TIMEOUT` to a number of seconds; `0` disables automatic idle
shutdown. For example:

```sh
SQL_FUN_SERVER_IDLE_TIMEOUT=600 sql-fun api --user alice
```

This setting is read when the server starts; it does not reconfigure an already
running shared server. An open client connection prevents server idle shutdown
even when it is not sending requests. The separate connection read timeout can
still close an inactive connection.

`SQL_FUN_SERVER` names an executable path, never a shell command. Relative paths
are resolved from the caller's current working directory. If it is unset,
`sql-fun-server` is located on `PATH`. An invalid explicit setting is not replaced
with a PATH candidate.

`--server-command` overrides `SQL_FUN_SERVER_COMMAND`. This optional launch-only
command runs through `/bin/sh -c` in the caller's current working directory;
`/bin/sh` must be available when using it. The executable reference is still
required. The launch command is not executed when an existing server can be
reused. Without an override, the selected executable is launched directly.

For repository development, `.envrc` sets:

```sh
export SQL_FUN_SERVER="${GIT_ROOT}/target/debug/sql-fun-server"
export SQL_FUN_SERVER_COMMAND='cargo run -p sql-fun-server'
```

You can also supply the Cargo command explicitly:

```sh
sql-fun api --user alice --server-command 'cargo run -p sql-fun-server'
```

This requires Cargo and access to the selected project from the caller's working
directory. Startup compilation counts toward the default 40-second connection
budget. Prebuild with `cargo build -p sql-fun-server` when compilation would
exceed that budget. The Cargo command is a repository development setting;
installed CLI usage does not require Cargo. The CLI does not search for project
files or read project metadata to choose a server.

Malformed, stale, unauthenticated, or unresponsive registrations fail without
stopping the server or deleting its registration. Automatic registration
recovery is not currently supported.

## Input, output, and completion

Each input line must be a complete JSON object with a string `method` and valid
`params` for that API method. Do not supply an `id`, even `null`: the client
allocates IDs. You can omit `jsonrpc`; when supplied, it must be exactly the
string `"2.0"`. An explicitly invalid version is rejected.

`echo` requires `params` to be an object or array. Both can contain nested JSON
values, including null. Scalar or null parameters are rejected. Other accepted
method names are `initialize_schema_context`, `list_object`, `describe_object`,
`read_collection`,
`release_collection`, `tokenize_sql`, `analyze_query`, and `report_lint_expectations`,
with parameters matching their public API argument types. See the
[schema context and query analysis workflow](check-analysis-design.md) for
initialization and analysis examples.

The `describe_object` request takes `context_handle` and `resource_id`.
Initialize a PostgreSQL schema context on the same connection and copy the ID
from `list_object`. Lookup uses the effective catalog, including inherited objects
that are still visible. Each description records creation, applied ALTERs,
typed attributes and children, and direct dependencies in both directions.
The `definition` object contains `kind`, `attributes`, and `children`.
For a PostgreSQL [Rule](../cli/describe-object.md#rules), read the parent
resource ID, event, activation and action summary from `attributes.value`.
For a `Cast`, `attributes.value` contains ordered `source` and `target` type
references, the conversion `context` and the retention status and value of
`method`. See [cast descriptions](../cli/describe-object.md#casts).
For a `Function`, the signature consists of `attributes.value.qualified_name`,
ordered parameters in `children.value` and `attributes.value.return_type`.
Parameter modes are `In`, `Out`, `InOut`, `Variadic` and `Table`. A null type
means no type was retained. When available, `result_columns` lists output names
and types in order.
Partial attributes can include volatility,
parallel safety, language, owner and privilege declarations. See the
[function example](../cli/describe-object.md#functions).

For an [operator](../cli/describe-object.md#operators), the kind is
`Operator`. Read `qualified_name`, `left`, `right`, `result_type`, `strict` and
`settings` from `attributes.value`. Operand and result types use the shared
type reference. An unused operand is null. Children are absent.
Within settings, `commutator`, `negator`, `restriction` and `join` distinguish
`absent` from `not_retained`. Estimator names are ordered identifier components.
Only catalog estimators include a known arity.

For a [procedure](../cli/describe-object.md#procedures), the kind is
`Procedure`. The qualified name and ordered parameters identify the signature.
Parameters expose `name`, `mode`, `data_type` and `has_default`. There is no
function return type. Attributes include the resolved language, owner and
privilege declarations when retained. A recorded language dependency uses
the same object reference and resource ID as a listed language.

An [aggregate](../cli/describe-object.md#aggregates) has kind `Aggregate`
and uses the same signature fields as a function. When
`attributes.value.support.status` is `present`, its `value` contains
`state_type`, function resource IDs in `transition`, `final_function` and
`combine`, and the name in `sort_operator`. Optional bindings can be null.
A `partial` support record includes the available bindings. A null function
ID in that case can also mean its declaration could not be found.
A `not_retained` support record has no value.

For tables, attributes include the retained owner, partition and row security
settings, clustering, and replica identity. Children include ordered columns,
constraints, recorded privilege declarations, and links to retained indexes,
sequences, triggers, and rules. Column definitions include the retained type,
nullability, default, identity, generated expression, and collation details.
A type reference can carry the exact resource ID, array status, and ordered
type modifier arguments. The resource ID is available when the type has a
resolvable catalog identity. The dependency lists report retained catalog
relationships and may be partial. Semantic retention of modifiers such as
`NULLS NOT DISTINCT` is tracked in [#563](https://github.com/kazuk/sql-fun/issues/563).

For a [materialized view](../cli/describe-object.md#materialized-views),
`definition.kind` is `MaterializedView`. Read `if_not_exists`, `access_method`,
`owner`, `replica_identity` and `privilege_declarations` from
`definition.attributes.value`. The `children.value` object contains the
structured `query` and ordered output `columns` shared with ordinary views.

For sequences, the attributes report temporary status, role owner and privilege
declarations where retained. The attributes are partial because the sequence
value type and options are unavailable. A retained OWNED BY table association
can appear in the partial dependency list. Sequences have no child definitions.
See the [sequence description reference](../cli/describe-object.md#sequences)
for availability details.

For example, copy a table ID from `sql-fun list-object --kind table` and pass
it as the positional argument to `sql-fun describe-object` using the same
datasource and schema level.
Locations use zero-based UTF-8 byte offsets with an exclusive end.
Metadata states are `present`, `absent`, `not_retained`, and `partial`.
A `present` empty collection means the catalog recorded zero entries.
A dependency can reference a resource ID or a child key within its owner.
Only standalone resources can be described by ID.

Malformed IDs return JSON-RPC error `-32602`. A missing or masked resource
returns `-32054`, a known resource with a pending description provider returns
`-32031`, and an ambiguous catalog identity returns `-32011`. Context handles
use the existing invalid context error.

Requests can remain outstanding while subsequent lines are submitted. Slow
output applies backpressure. Stdout contains only complete JSON-RPC response
objects, one per line, including server error responses. Match responses by ID;
response order is not guaranteed to match submission order. Diagnostics and
logs go to stderr. Use `RUST_LOG=info` to enable request/response tracing.

At stdin EOF the CLI drains accepted requests and their output before exiting
successfully. A malformed or invalid line stops further input, reports its line
number on stderr, and drains preceding accepted requests before exiting with a
nonzero status. Input read failures, transport failures, and stdout write or
flush failures also produce a nonzero status. They are not synthetic server
responses. A server JSON-RPC error response by itself does not indicate a CLI
transport failure.

Draining has no implicit timeout. The command waits for outstanding responses
and output completion; keep the output consumer reading until EOF.

## SQL tokenization

`tokenize_sql` needs the original SQL string and an explicit dialect; it does
not read project files or require a schema context. For example:

```sh
printf '%s\n' \
  '{"method":"tokenize_sql","params":{"source":"BEGIN","dialect":"postgres"}}' |
  sql-fun api --user alice
```

Use `"postgres"` for PostgreSQL or `"SQLite"` when the CLI and server are built
with SQLite support. Missing or unavailable dialects are errors; the server does
not select another lexer. Invalid SQL syntax or unknown database objects do not
prevent tokenization when the selected lexer accepts the text. Lexical errors
return a JSON-RPC error with `TokenizationFailed` in its `data`.

The result is a collection page. Each item contains `kind`, `start`, and `end`;
`start` is inclusive and `end` is exclusive, measured in UTF-8 bytes from the
beginning of the original request source. Categories are `identifier`,
`constant`, `operator`, `keyword`, `comment`, `trivia`, and `delimiter`. Ordered
ranges cover all original SQL bytes, including whitespace and comments. The
response does not repeat the SQL text; retain the original source to extract
each token's spelling.

The raw API command returns pages without collecting or releasing them. Keep the
same API connection open to send `read_collection` requests using the returned
`handle` and successive `start_offset` values until `total_length` items have
been read. If `require_release` is true, send `release_collection` with that
`collection_handle`, including for an empty collection or after the last page.
Handles belong to that connection and cannot be reused by a later CLI
invocation.

Rust callers preparing diagnostics can instead use
`TcpJsonRpcClientAsync::tokenize_sql(source, dialect)`. This explicitly requests
all pages and releases the retained collection before returning a validated core
`TokenStream`. A read, decode, release, or invalid-range failure returns an
error rather than a partial stream. CLI diagnostic preparation awaits this
operation; rendering and highlighting remain synchronous.

## Response size and memory use

Authenticated JSON-RPC response frames have a default receive limit of
**4 MiB (4,194,304 bytes)**. Set `SQL_FUN_MAX_RESPONSE_BYTES` to an integer byte
count, or use `sql-fun api --max-response-bytes <BYTES>` to override that environment
value. The environment setting also applies to `check`, `analyze`, and `test`;
those commands do not have a corresponding command-specific option. An omitted
setting uses the default. Empty, malformed, negative, or overflowing values are
configuration errors.

The permitted range is 0 through 4,294,967,295 bytes (`u32::MAX`), including values
below the default. Zero rejects every nonempty authenticated response; it does
not disable the cap. The size includes the entire serialized JSON-RPC envelope,
metadata, diagnostics, executable SQL, JSON escaping, and the terminating newline.
It counts wire bytes rather than Unicode characters. Authentication retains its
independent 8,192-byte response bound.

If a response exceeds the cap, the command exits with a transport receive-size
error reporting the configured limit and at least how many bytes were observed.
The connection closes and cannot be reused. For a valid large analysis response,
explicitly raise the cap and start a new invocation, without changing the SQL:

```sh
sql-fun api --user alice --max-response-bytes 8388608
# Or apply an 8 MiB cap to a SQL command:
SQL_FUN_MAX_RESPONSE_BYTES=8388608 sql-fun analyze 'SELECT 1'
```

Buffers grow with received data; the configured maximum is not preallocated.
The client still buffers complete responses, so higher limits permit larger
allocations. Decoding, concurrent/queued responses, and complete collection
materialization add memory use beyond one frame. This setting is a per-response
resource bound, not a total-process memory budget.

### Listing schema objects

Send `list_object` with the `context_handle` returned by schema initialization
on the same connection. This searches the selected layer's definitions.
Catalog updates can copy inherited overloads into that layer. Such overloads
can appear in results, for example after a table rename affects a sibling
function overload.
Specify `object_kinds` to match any of those concrete kinds. Omit it or send
an empty array to match every supported kind. Use `name_prefix`,
`name_contains`, and `schema` for literal, case-sensitive filters. Every
supplied name or schema filter must match.
Use `Language` (CLI `--kind language`) to list procedural languages. Their
names are unqualified, so a schema filter excludes them. For example,
`plpgsql` has the resource ID `language:plpgsql`.

The result is a collection. Use its handle to read further pages and release
the collection when finished. Each item has `qualified_name`, `display_hint`,
and `resource_id`. The latter is the exact identity in the selected context.
Keep the entire identifier, including its percent escapes, when storing it
or passing it between API operations. The display fields are intended for
human readers.

A resource ID starts with the concrete kind followed by a colon. A named
object uses its qualified name, for example `table:public.orders`. Literal
delimiters inside components use uppercase UTF-8 percent escapes, so a table
named `order.items` in `public` is `table:public.order%2Eitems`. Routine,
operator, and parent-scoped IDs carry additional identity fields. Clients can
use the returned string as-is, including for overloaded objects.
