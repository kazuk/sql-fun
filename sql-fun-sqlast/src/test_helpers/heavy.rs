//! Helpers loading real builtin metadata. Each call initializes its own catalog.

mod drop_rule;
mod drop_trigger;
#[cfg(feature = "sqlite")]
mod drop_trigger_sqlite;
#[cfg(feature = "sqlite")]
mod selected_metadata;
mod selected_root;
use crate::context::SchemaFileContext;

pub(crate) use self::{
    drop_rule::catalog,
    drop_trigger::catalog as drop_trigger_catalog,
    selected_root::{postgres_root, selected_families, selected_root},
};
#[cfg(feature = "sqlite")]
pub(crate) use self::{
    drop_trigger_sqlite::attached_catalog,
    drop_trigger_sqlite::catalog as drop_trigger_sqlite_catalog, selected_metadata::context,
};

/// Load PostgreSQL 18 to exercise real B-tree registrations and the exclusion
/// constraint that depends on the custom operator.
pub(crate) fn exclusion_operator_catalog() -> Result<SchemaFileContext, Box<dyn std::error::Error>>
{
    use crate::{context::ParseContext, test_helpers};
    let mut catalog =
        test_helpers::schema_creation_child(test_helpers::heavy::postgres_root("18")?);
    catalog.enter_builtin_snapshot();
    let catalog = test_helpers::apply(
        catalog,
        "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler",
    )?;
    let base = test_helpers::apply(
        test_helpers::schema_creation_child(catalog.freeze()),
        "CREATE SCHEMA ops;
             CREATE OPERATOR ops.=== (LEFTARG=integer, RIGHTARG=integer,
                 FUNCTION=pg_catalog.int4eq, COMMUTATOR=OPERATOR(ops.===));
             CREATE OPERATOR CLASS custom_ops FOR TYPE integer USING btree AS
                 OPERATOR 3 ops.===, FUNCTION 1 pg_catalog.btint4cmp(integer,integer);
             CREATE TABLE t(a integer);
             ALTER TABLE t ADD CONSTRAINT ex EXCLUDE (a custom_ops WITH OPERATOR(ops.===));",
    )?;
    assert!(base.problems().is_empty(), "{:?}", base.problems());
    Ok(base)
}
