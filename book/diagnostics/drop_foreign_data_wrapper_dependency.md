# drop_foreign_data_wrapper_dependency

## Code and severity

Code: `drop_foreign_data_wrapper_dependency`. Severity: Error.

## When it is reported

A dependent object, such as a foreign server, prevents dropping a foreign-data
wrapper under `RESTRICT`. An extension that owns the wrapper prevents a
direct drop under either dependency mode.

## How to address it

Remove the dependency first or specify `CASCADE` if you intend to remove the
dependent objects. For an extension member, detach it first or drop the
extension if you intend to remove it and its members.
