//! Target binding and relation-dependent operations for indexes.

use crate::{
    catalog_objects::{Table, View},
    context::{IndexRenameTargetUpdate, ParseContext},
    names::{ColumnName, FullName, TableName},
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, DataSource, Kind, TableId, ViewId,
        problem::{IndexProblem, IndexProblemKind},
        search_path::expand_relation_search_path,
    },
};

/// Completed relation lookup for a CREATE INDEX statement.
#[derive(Clone, Debug)]
pub struct IndexTargetBinding {
    relation: IndexRelation,
    kind: Option<Kind>,
    partitioned: bool,
}

#[derive(Clone, Debug)]
enum IndexRelation {
    Unbound(FullName),
    PendingTable(FullName),
    Table(TableId),
    View(ViewId),
}

impl IndexTargetBinding {
    pub(crate) fn table(name: &TableName, partitioned: bool) -> Self {
        Self {
            relation: IndexRelation::PendingTable(name.full_name().clone()),
            kind: Some(Kind::table()),
            partitioned,
        }
    }

    pub(crate) fn resolve(
        context: &impl ParseContext,
        requested: &FullName,
    ) -> (Self, Option<DataSource>) {
        let Some((name, kind)) = expand_relation_search_path(context, requested, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        }) else {
            return (Self::rejected(requested, None), None);
        };
        let Some(behavior) = Self::behavior(context, &name, kind) else {
            return (Self::rejected(&name, Some(kind)), None);
        };
        let alias = AliasSpec::from_local_name(&name.local_name());
        let (relation, source) = if let Some(view) = context.get_view_impl(&name) {
            (
                IndexRelation::View(view.id()),
                DataSource::bound_view(view.id(), &alias),
            )
        } else if let Some(table) = context.get_table_impl(&name) {
            (
                IndexRelation::Table(table.id()),
                DataSource::bound_table(table.id(), &alias),
            )
        } else {
            return (Self::rejected(&name, Some(kind)), None);
        };
        let target = Self {
            relation,
            kind: Some(kind),
            partitioned: behavior.is_partitioned_target(),
        };
        let source = Some(source);
        (target, source)
    }

    fn rejected(name: &FullName, kind: Option<Kind>) -> Self {
        Self {
            relation: IndexRelation::Unbound(name.clone()),
            kind,
            partitioned: false,
        }
    }

    fn behavior<'a>(
        context: &'a impl ParseContext,
        name: &FullName,
        kind: Kind,
    ) -> Option<&'a dyn IndexTargetBehavior> {
        match kind {
            Kind::Table => context
                .get_table_impl(name)
                .map(|table| table as &dyn IndexTargetBehavior),
            Kind::MaterializedView => Self::materialized_view_behavior(context, name),
            _ => None,
        }
    }

    fn materialized_view_behavior<'a>(
        context: &'a impl ParseContext,
        name: &FullName,
    ) -> Option<&'a dyn IndexTargetBehavior> {
        let view = context.get_view_impl(name)?;
        if !view.is_materialized() {
            return None;
        }
        Some(view)
    }

    pub(crate) fn report_rejection(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let IndexRelation::Unbound(name) = &self.relation else {
            return Ok(());
        };
        let problem = if self.kind.is_some() {
            AnalysisProblem::index(&IndexProblem::target(
                name,
                IndexProblemKind::invalid_create_target(),
            ))
        } else {
            AnalysisProblem::relation_not_found(&TableName::from(name.clone()))
        };
        context.report_analysis_problem(problem)
    }

    pub(crate) fn prepare_index_rename(
        &self,
        context: &impl ParseContext,
        old: &FullName,
        new: &FullName,
        constraint: Option<&str>,
    ) -> Result<Option<Box<dyn IndexRenameTargetUpdate>>, AnalysisError> {
        let Some(kind) = self.kind else {
            return AnalysisError::raise_unexpected_none("renamed index target kind");
        };
        let Some(name) = self.current_name(context) else {
            return AnalysisError::raise_unexpected_none("renamed index target name");
        };
        let Some(target) = Self::behavior(context, name, kind) else {
            return AnalysisError::raise_unexpected_none("renamed index target");
        };
        target.prepare_index_rename(old, new, constraint)
    }

    /// Kind of the relation found, including an ineligible match.
    pub const fn kind(&self) -> Option<Kind> {
        self.kind
    }

    /// Whether the target is a partitioned table.
    pub const fn is_partitioned(&self) -> bool {
        self.partitioned
    }

    /// Whether the lookup bound an eligible index target.
    pub const fn is_resolved(&self) -> bool {
        !matches!(self.relation, IndexRelation::Unbound(_))
    }

    pub(super) fn temporary_for_tablespace(&self, context: &impl ParseContext) -> Option<bool> {
        match self.relation {
            IndexRelation::Table(id) => Some(context.get_table_by_id(id)?.1.temporary()),
            IndexRelation::View(_) => Some(false),
            // A constraint on a pending table is bound with that table's definition.
            IndexRelation::PendingTable(_) | IndexRelation::Unbound(_) => None,
        }
    }

    /// Bound index target when it is a table.
    pub const fn table_id(&self) -> Option<TableId> {
        if let IndexRelation::Table(id) = self.relation {
            Some(id)
        } else {
            None
        }
    }

    /// Bound index target when it is a view.
    pub const fn view_id(&self) -> Option<ViewId> {
        if let IndexRelation::View(id) = self.relation {
            Some(id)
        } else {
            None
        }
    }

    /// Current catalog name, or the requested name on an unbound target.
    pub fn current_name<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        self.name_with_catalog_lookup(
            |id| context.get_table_by_id(id).map(|(name, _)| name),
            |id| context.get_view_by_id(id).map(|(name, _)| name),
        )
    }

    pub(crate) fn name_with_catalog_lookup<'a>(
        &'a self,
        table_name: impl FnOnce(TableId) -> Option<&'a FullName>,
        view_name: impl FnOnce(ViewId) -> Option<&'a FullName>,
    ) -> Option<&'a FullName> {
        match &self.relation {
            IndexRelation::Table(id) => table_name(*id),
            IndexRelation::View(id) => view_name(*id),
            IndexRelation::Unbound(name) | IndexRelation::PendingTable(name) => Some(name),
        }
    }

    pub(crate) fn bind_table(&mut self, id: TableId) {
        self.relation = IndexRelation::Table(id);
    }

    pub(crate) fn bind_pending_table(&mut self, context: &impl ParseContext) -> bool {
        if let IndexRelation::PendingTable(name) = &self.relation {
            let Some(table) = context.get_table_impl(name) else {
                return false;
            };
            self.bind_table(table.id());
        }
        true
    }

    pub(crate) fn move_pending_table(&mut self, name: &FullName) {
        if let IndexRelation::PendingTable(current) = &mut self.relation {
            current.clone_from(name);
        }
    }
}

pub(crate) trait IndexTargetBehavior {
    fn is_partitioned_target(&self) -> bool {
        false
    }

    /// Stage target metadata affected by renaming its index, including
    /// references from this relation to the index.
    fn prepare_index_rename(
        &self,
        _old: &FullName,
        _new: &FullName,
        _constraint: Option<&str>,
    ) -> Result<Option<Box<dyn IndexRenameTargetUpdate>>, AnalysisError> {
        Ok(None)
    }

    /// Physical relation constraint, independent of inferred query nullability.
    fn index_key_is_not_null(&self, column: &ColumnName) -> bool;
}

impl IndexTargetBehavior for Table {
    fn is_partitioned_target(&self) -> bool {
        self.is_partitioned()
    }

    fn prepare_index_rename(
        &self,
        old: &FullName,
        new: &FullName,
        constraint: Option<&str>,
    ) -> Result<Option<Box<dyn IndexRenameTargetUpdate>>, AnalysisError> {
        let mut table = self.clone();
        table.rename_owned_index(old, new, constraint)?;

        Ok(Some(Box::new(table)))
    }

    fn index_key_is_not_null(&self, column: &ColumnName) -> bool {
        self.get_column_def(column)
            .is_some_and(|definition| definition.is_not_null() == Some(true))
    }
}

impl IndexTargetBehavior for View {
    fn prepare_index_rename(
        &self,
        old: &FullName,
        new: &FullName,
        _constraint: Option<&str>,
    ) -> Result<Option<Box<dyn IndexRenameTargetUpdate>>, AnalysisError> {
        let Some(updated) = self.renamed_cluster_index(old, new) else {
            return Ok(None);
        };
        Ok(Some(Box::new(updated)))
    }

    fn index_key_is_not_null(&self, _column: &ColumnName) -> bool {
        false
    }
}
