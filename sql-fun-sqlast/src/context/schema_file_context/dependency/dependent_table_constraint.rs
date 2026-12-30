use std::sync::Arc;

use crate::{
    catalog_objects::{Index, Table},
    context::{
        AccessMethodInfoRead, ParseContext, SchemaFileContext, TableInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        rule_info::DependentRule,
        schema_file_context::{
            dependency::{ForeignKeyIdentity, RegisteredForeignKey},
            table_info::{DependentColumn, NamedCheck, UnnamedCheck},
            view_info::DependentView,
        },
        trigger_info::DependentTrigger,
    },
    names::{ColumnName, ConstraintName},
    sem::{
        AccessMethodKind, AnalysisError, ColumnDrop, ConstraintTarget, DropDependency,
        DropDependencyKind, IndexId, TableId,
    },
};

#[derive(Debug)]
struct DependentTableConstraint(TableId, ConstraintName);

impl CatalogDependent for DependentTableConstraint {
    fn renamed_constraint(&self, name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        Some(Arc::new(Self(self.0, name.clone())))
    }
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return Ok(());
        }
        let Some((name, table)) = context.get_table_by_id(self.0) else {
            return AnalysisError::raise_unexpected_input("dependent constraint table is missing");
        };
        let (name, mut table) = (name.clone(), table.clone());
        // Index adoption registers its edges before the table publishes the constraint.
        let Some(constraint) = table.catalog_constraint(&self.1) else {
            return AnalysisError::raise_unexpected_input("dependent table constraint is missing");
        };
        let target = ConstraintTarget::Table(Box::new(constraint.clone()));
        table.remove_constraint(&self.1, &target);
        source.record_table_history(&mut table);
        context.inner.catalog.store_table(&name, &table);
        Ok(())
    }
}

pub fn index_dependency_registration(
    index: &Index,
    ordinary_kind: DependencyKind,
) -> DependencyRegistration {
    let identity = DependencyIdentity::Index(index.id());
    match (index.target().table_id(), index.owning_constraint()) {
        (Some(id), Some(name)) => DependencyRegistration::new(
            identity,
            DependencyKind::Normal,
            Arc::new(DependentTableConstraint(id, name.into())),
        )
        .with_removal_target(DependencyIdentity::Constraint(id, name.into())),
        _ => DependencyRegistration::new(
            identity,
            ordinary_kind,
            Arc::new(OwnedIndex::new(index.id())),
        ),
    }
}

impl SchemaFileContext {
    pub(crate) fn register_index_methods(&mut self, index: &Index) {
        let normal = index_dependency_registration(index, DependencyKind::Normal);
        for dependency in self.exclusion_dependencies(index) {
            self.register_dependency(dependency, normal.clone());
        }
        for dependency in index.operator_class_dependencies() {
            self.register_dependency(dependency, normal.clone());
        }
        if let Some(method) = self.access_method(index.access_method())
            && method.kind() == AccessMethodKind::Index
        {
            self.register_dependency(
                DependencyIdentity::AccessMethod(method.name().to_owned()),
                normal,
            );
        }
    }
}

#[derive(Debug)]
pub struct OwnedIndex(IndexId);

impl OwnedIndex {
    pub const fn new(id: IndexId) -> Self {
        Self(id)
    }

    pub fn drop_registration(id: IndexId) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Index(id),
            DependencyKind::Normal,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for OwnedIndex {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_index(self.0, source)
    }
}

impl SchemaFileContext {
    pub(crate) fn plan_column_dependents(
        context: &impl ParseContext,
        target: &DependencyIdentity,
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let DependencyIdentity::TableColumn(id, column) = target else {
            return Ok(Vec::new());
        };
        let Some(change) = ColumnDrop::catalog_dependency_probe(context, *id, column)? else {
            return Ok(Vec::new());
        };
        Ok(change
            .dependencies()
            .iter()
            .filter_map(|dependent| Self::column_registration(context, *id, dependent))
            .collect())
    }

    fn column_registration(
        context: &impl ParseContext,
        id: TableId,
        dependent: &DropDependency,
    ) -> Option<DependencyRegistration> {
        let (identity, action): (_, Arc<dyn CatalogDependent>) = match dependent.kind() {
            DropDependencyKind::View => {
                let view = context.get_view_impl(dependent.relation())?;
                (
                    DependencyIdentity::View(view.id()),
                    Arc::new(DependentView::new(view.id())),
                )
            }
            DropDependencyKind::Index => {
                let index = dependent.index_id(context)?;
                (
                    DependencyIdentity::Index(index),
                    Arc::new(OwnedIndex(index)),
                )
            }
            DropDependencyKind::GeneratedColumn => {
                let column = ColumnName::from(dependent.member());
                (
                    DependencyIdentity::TableColumn(id, column.clone()),
                    Arc::new(DependentColumn::new(id, column)),
                )
            }
            DropDependencyKind::Constraint => {
                let table = context.get_table_impl(dependent.relation())?;
                let identity = dependent.constraint_identity(table.id());
                let action = Self::column_constraint_action(table, &identity)?;
                (identity, action)
            }
            DropDependencyKind::Rule => {
                let Some(DependencyIdentity::Rule(identity)) = dependent.bound_identity() else {
                    return None;
                };
                (
                    DependencyIdentity::Rule(identity.clone()),
                    Arc::new(DependentRule::new(identity.clone())),
                )
            }
            DropDependencyKind::Trigger => {
                let Some(DependencyIdentity::Trigger(identity)) = dependent.bound_identity() else {
                    return None;
                };
                (
                    DependencyIdentity::Trigger(identity.clone()),
                    Arc::new(DependentTrigger::new(identity.clone())),
                )
            }
        };
        Some(DependencyRegistration::new(
            identity,
            DependencyKind::Normal,
            action,
        ))
    }

    fn column_constraint_action(
        table: &Table,
        identity: &DependencyIdentity,
    ) -> Option<Arc<dyn CatalogDependent>> {
        let action: Arc<dyn CatalogDependent> = match identity {
            DependencyIdentity::InlineCheck(id, column, ordinal) => {
                Arc::new(UnnamedCheck::new(*id, column.clone(), *ordinal))
            }
            DependencyIdentity::Constraint(id, member) => {
                if table.catalog_constraint(member).is_some() {
                    Arc::new(DependentTableConstraint(*id, member.clone()))
                } else if table.has_named_inline_check(member) {
                    Arc::new(NamedCheck::new(*id, member.clone()))
                } else if table.has_named_inline_foreign_key(member) {
                    Arc::new(RegisteredForeignKey::new(
                        id,
                        &ForeignKeyIdentity::Inline(member.clone()),
                    ))
                } else {
                    return None;
                }
            }
            DependencyIdentity::InlineForeignKey(id, slot) => Arc::new(RegisteredForeignKey::new(
                id,
                &ForeignKeyIdentity::InlineSlot(*slot),
            )),
            // Inline keys disappear with the owning column itself.
            _ => return None,
        };
        Some(action)
    }
}
