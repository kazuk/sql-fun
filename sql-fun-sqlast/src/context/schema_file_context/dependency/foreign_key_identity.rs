use std::collections::{HashMap, HashSet};

use crate::{
    catalog_objects::Table,
    context::dependency::DependencyIdentity,
    names::{ColumnName, ConstraintName, FullName},
    sem::TableId,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ForeignKeyIdentity {
    Table(ConstraintName),
    Inline(ConstraintName),
    InlineSlot(usize),
}

pub type PendingSqliteForeignKeys = HashMap<TableId, HashSet<ForeignKeyIdentity>>;

impl ForeignKeyIdentity {
    pub fn pending_sqlite(table: &Table) -> impl Iterator<Item = (&FullName, Self)> {
        let table_keys = table
            .pending_sqlite_foreign_keys()
            .map(|key| (key.target(), Self::Table((*key.identity()).clone())));
        let inline_keys = table.pending_sqlite_inline_foreign_keys().map(|key| {
            (
                key.target(),
                Self::from_inline_dependency(key.identity().clone()),
            )
        });
        table_keys.chain(inline_keys)
    }

    pub fn from_inline_dependency(identity: DependencyIdentity) -> Self {
        match identity {
            DependencyIdentity::Constraint(_, name) => Self::Inline(name),
            DependencyIdentity::InlineForeignKey(_, slot) => Self::InlineSlot(slot),
            _ => unreachable!("inline foreign key dependency identity"),
        }
    }

    pub fn bind_pending_sqlite(
        &self,
        child: &mut Table,
        name: &FullName,
        parent: TableId,
    ) -> Option<(usize, Option<Vec<ColumnName>>)> {
        match self {
            Self::Table(identity) => {
                child.bind_pending_sqlite_foreign_key(identity.as_str(), name, parent)
            }
            Self::Inline(_) => None,
            Self::InlineSlot(slot) => {
                child.bind_pending_sqlite_inline_foreign_key(*slot, name, parent)
            }
        }
    }

    pub fn dependency(&self, table: TableId) -> DependencyIdentity {
        match self {
            Self::Table(name) | Self::Inline(name) => {
                DependencyIdentity::Constraint(table, name.clone())
            }
            Self::InlineSlot(slot) => DependencyIdentity::InlineForeignKey(table, *slot),
        }
    }
}
