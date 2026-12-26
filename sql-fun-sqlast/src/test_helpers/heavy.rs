//! Helpers loading real builtin metadata. Each call initializes its own catalog.

mod drop_rule;
mod drop_trigger;
#[cfg(feature = "sqlite")]
mod drop_trigger_sqlite;
mod selected_metadata;
mod selected_root;

pub(crate) use self::{
    drop_rule::catalog,
    drop_trigger::catalog as drop_trigger_catalog,
    selected_metadata::context,
    selected_root::{postgres_root, selected_families, selected_root},
};
#[cfg(feature = "sqlite")]
pub(crate) use self::{
    drop_trigger_sqlite::attached_catalog,
    drop_trigger_sqlite::catalog as drop_trigger_sqlite_catalog,
};
