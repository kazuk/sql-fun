# Method reference

The method pages in the navigation describe the server's request and result
schemas. Authenticate the connection before calling a method; see
[connection and authentication](initialize.md).

Schemas are shown as JSON Schema. Follow the links below each schema to inspect
referenced definitions. Definitions belong to their individual request or result
schema, even when names match. For a complete client workflow, including context
and collection lifetimes, see [schema context and query analysis](check-analysis-design.md).

For [schema inspection](server-api.md#browse-and-inspect-a-schema), open
`initialize_schema_context`, `list_object` and `describe_object` under
this chapter. The manual build generates their request and result schemas
from OpenRPC. Match the result's `definition.kind` to the
[object reference](../cli/describe-object.md#object-kinds) for field meanings.
