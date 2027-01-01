use crate::{
    ast::Dialect,
    catalog_objects::Table,
    context::{
        BaseParseContext, FrozenCatalogAccess, ObjectInfoRead, ParseContext,
        PendingSqliteForeignKeys, dependency::DependencyIdentity,
    },
    names::{FullName, TableName},
    sem::{
        AlterTable, AnalysisError, DropTable, PartitionIndexPlan, PreparedTableCreation, SemAst,
        TableAlterRequest, TableId, expand_relation_search_path,
    },
};

/// A borrowed set of pending SQLite foreign keys held by a frozen layer.
#[doc(hidden)]
pub struct FrozenPendingSqliteForeignKeys<'a>(&'a PendingSqliteForeignKeys);

impl<'a> FrozenPendingSqliteForeignKeys<'a> {
    pub(super) const fn new(keys: &'a PendingSqliteForeignKeys) -> Self {
        Self(keys)
    }

    pub(super) const fn keys(self) -> &'a PendingSqliteForeignKeys {
        self.0
    }
}

/// get table definition
pub trait TableInfoRead: ObjectInfoRead {
    /// Exact outgoing targets of a visible table, including its expressions and declarations.
    /// Returns None for an identity absent from this catalog layer and its parents.
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>>;

    /// Whether another relation in the same namespace has this constraint name.
    fn constraint_name_exists_in_namespace(&self, target: &FullName, name: &str) -> bool {
        let Some(ids) = self.constraint_bindings(&target.replace_local_name(name)) else {
            return false;
        };
        ids.len() > 1
            || ids.iter().any(|id| {
                self.get_table_by_id(*id)
                    .is_some_and(|(key, _)| key != target)
            })
    }

    /// Resolve an installed table using the relation search path.
    fn get_table(&self, name: &TableName) -> Option<&Table> {
        expand_relation_search_path(self, name.full_name(), |key| self.get_table_impl(key))
    }

    /// Resolve a table to the qualified catalog key that matched the search path.
    /// A stored declaration can itself have an unqualified name.
    fn resolve_table_name(&self, name: &TableName) -> Option<TableName> {
        expand_relation_search_path(self, name.full_name(), |key| {
            self.get_table_impl(key)?;
            Some(TableName::from(key.clone()))
        })
    }

    #[doc(hidden)]
    fn frozen_pending_sqlite_foreign_keys(
        &self,
        access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<FrozenPendingSqliteForeignKeys<'_>>;

    /// Direct inheritance children, excluding partition attachments.
    fn inheritance_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity];

    /// Direct partitions in the effective catalog.
    fn partition_children(&self, _parent: &DependencyIdentity) -> &[DependencyIdentity];

    /// Effective table IDs for one catalog-qualified constraint name.
    fn constraint_bindings(&self, _key: &FullName) -> Option<&std::collections::HashSet<TableId>>;

    /// Resolve a visible table identity in the effective catalog.
    fn get_table_by_id(&self, _id: TableId) -> Option<(&FullName, &Table)>;

    /// Look up an installed table by its catalog key.
    fn get_table_impl(&self, key: &FullName) -> Option<&Table>;
}

/// Successful ALTER TABLE application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlterTableApplication {
    /// The catalog and statement history were updated together.
    Applied,
    /// A legal skip left the catalog and history unchanged.
    NoOp,
}

/// Failure to apply a supported ALTER TABLE operation.
#[derive(Debug, ::thiserror::Error)]
pub enum AlterTableApplicationError {
    /// Semantic validation rejected the operation. Diagnostics use the context's reporting path.
    #[error("ALTER TABLE rejected")]
    Rejected,
    /// Catalog preparation or diagnostic delivery failed.
    #[error(transparent)]
    Fatal(#[from] AnalysisError),
}

/// table information writer
pub trait TableInfoWrite
where
    Self: Sized,
{
    /// Install a validated table, its generated objects, and their dependencies.
    ///
    /// # Errors
    /// Returns any error encountered while updating the catalog.
    fn apply_create_table(mut self, creation: &PreparedTableCreation) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let table = creation.table();
        let name = creation.name();
        self = table.apply_generated_sequences(self)?;
        self.insert_create_table(name, table);
        if self.dialect() == Dialect::postgres() {
            self.insert_table_ref_type(&TableName::from(name.clone()), table.id());
        }
        if let Some(tablespace) = table.resolved_tablespace() {
            self.register_relation_tablespace(DependencyIdentity::Table(table.id()), tablespace);
        }
        for index in creation.indexes() {
            self = self.apply_create_index(index)?;
        }
        self.register_created_table_dependencies(name, table, creation.partition_indexes())?;
        Ok(self)
    }

    /// Analyze scheduled passes in a derived catalog, publishing only when requested.
    fn execute_table_alter(
        &mut self,
        request: TableAlterRequest<'_>,
    ) -> Result<SemAst, AnalysisError>;

    /// Apply an analyzed ALTER TABLE to the current catalog.
    ///
    /// Rejection and fatal failures leave the effective catalog and history unchanged.
    /// Diagnostics are delivered through the context independently of the outcome.
    ///
    /// # Errors
    /// Returns the semantic rejection or fatal failure.
    ///
    /// # Panics
    /// Operations with unimplemented application paths can panic.
    fn apply_alter_table(
        &mut self,
        alter_table: &AlterTable,
    ) -> Result<AlterTableApplication, AlterTableApplicationError>;

    /// Apply a validated PostgreSQL table removal or record SQLite drop metadata.
    ///
    /// PostgreSQL statements with an inapplicable removal plan leave the catalog intact.
    fn apply_drop_table(self, drop_table: &DropTable) -> Result<Self, AnalysisError>;

    /// Register dependencies for the new table after its indexes become visible.
    fn register_created_table_dependencies(
        &mut self,
        _name: &FullName,
        _table: &Table,
        _partition_indexes: &PartitionIndexPlan,
    ) -> Result<(), AnalysisError>;

    /// Install a table under its resolved name.
    fn insert_create_table(&mut self, name: &FullName, create_table: &Table);
}

pub(crate) fn table_dependency_targets(
    context: &(impl BaseParseContext + ?Sized),
    id: TableId,
) -> Option<Vec<DependencyIdentity>> {
    let (_, table) = context.get_table_by_id(id)?;
    Some(table.dependency_targets(context))
}
