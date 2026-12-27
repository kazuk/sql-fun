use crate::{
    catalog_objects::Table,
    context::{
        FrozenBaseContext,
        schema_file_context::dependency::{ForeignKeyIdentity, PendingSqliteForeignKeys},
    },
    names::FullName,
};
use std::collections::HashMap;

/// Local buckets shadow inherited pending references, including empty buckets.
#[derive(Clone, Debug)]
pub(super) struct PendingSqliteForeignKeyIndex {
    base: FrozenBaseContext,
    buckets: HashMap<FullName, PendingSqliteForeignKeys>,
}

impl PendingSqliteForeignKeyIndex {
    pub(super) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            base: base.clone(),
            buckets: HashMap::new(),
        }
    }

    pub(super) fn get(&self, name: &FullName) -> Option<&PendingSqliteForeignKeys> {
        match self.buckets.get(name) {
            Some(entries) => Some(entries),
            None => self.base.pending_sqlite_foreign_keys(name),
        }
    }

    pub(super) fn update(&mut self, table: &Table, add: bool) {
        for (name, identity) in ForeignKeyIdentity::pending_sqlite(table) {
            let bucket = self.buckets.entry(name.clone()).or_insert_with(|| {
                self.base
                    .pending_sqlite_foreign_keys(name)
                    .cloned()
                    .unwrap_or_default()
            });
            if add {
                bucket.entry(table.id()).or_default().insert(identity);
            } else {
                bucket.remove(&table.id());
            }
        }
    }
}
