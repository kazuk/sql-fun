//! Target binding and relation-dependent operations for indexes.

use crate::sem::ViewId;
use crate::sem::ViewLike;
use crate::{
    context::{IndexRenameTargetUpdate, ParseContext},
    names::{ColumnName, FullName, TableName},
    sem::{
        AliasSpec, AnalysisError, AnalysisProblem, CreateTable, CreateTableAs, DataSource, Kind,
        problem::{IndexProblem, IndexProblemKind},
        search_path::expand_relation_search_path,
    },
};

/// Completed relation lookup for a CREATE INDEX statement.
#[derive(Clone, Debug)]
pub struct IndexTargetBinding {
    name: FullName,
    kind: Option<Kind>,
    view: Option<ViewId>,
    partitioned: bool,
    resolved: bool,
}

impl IndexTargetBinding {
    pub(crate) fn table(name: &TableName, partitioned: bool) -> Self {
        Self {
            name: name.full_name().clone(),
            kind: Some(Kind::table()),
            view: None,
            partitioned,
            resolved: true,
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
        let view = context.get_view_impl(&name).map(ViewLike::id);
        let target = Self {
            name,
            kind: Some(kind),
            view,
            partitioned: behavior.is_partitioned_target(),
            resolved: true,
        };
        let source = if let Some(id) = view {
            Some(DataSource::bound_view(id, &alias))
        } else {
            Some(DataSource::bound_table(
                &TableName::from(target.name().clone()),
                &alias,
            ))
        };
        (target, source)
    }

    fn rejected(name: &FullName, kind: Option<Kind>) -> Self {
        Self {
            name: name.clone(),
            kind,
            view: None,
            partitioned: false,
            resolved: false,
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
            Kind::MaterializedView => {
                let view = context.get_view_impl(name)?.materialized_definition()?;
                Some(view)
            }
            _ => None,
        }
    }

    pub(crate) fn report_rejection(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let problem = if self.kind.is_some() {
            AnalysisProblem::index(&IndexProblem::target(
                self.name(),
                IndexProblemKind::invalid_create_target(),
            ))
        } else {
            AnalysisProblem::relation_not_found(&TableName::from(self.name.clone()))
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

    /// Canonical name when found, or the requested name after a failed lookup.
    pub const fn name(&self) -> &FullName {
        &self.name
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
        self.resolved
    }

    pub(crate) const fn is_table(&self) -> bool {
        matches!(self.kind, Some(Kind::Table)) && self.resolved
    }

    pub(crate) const fn view_id(&self) -> Option<ViewId> {
        self.view
    }

    pub(crate) fn current_name<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> Option<&'a FullName> {
        match self.view {
            Some(id) => Some(context.get_view_by_id(id)?.0),
            None => Some(&self.name),
        }
    }

    pub(crate) fn set_name(&mut self, name: &FullName) {
        self.name = name.clone();
    }

    pub(crate) fn rename_table(&mut self, old: &TableName, new: &TableName) {
        if self.is_table() && self.name() == old.full_name() {
            self.set_name(new.full_name());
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

impl IndexTargetBehavior for CreateTable {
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
        table.rename_supporting_index(old, new);
        Ok(Some(Box::new(table)))
    }

    fn index_key_is_not_null(&self, column: &ColumnName) -> bool {
        self.get_column_def(column)
            .is_some_and(|definition| definition.is_not_null() == Some(true))
    }
}

impl IndexTargetBehavior for CreateTableAs {
    fn index_key_is_not_null(&self, _column: &ColumnName) -> bool {
        false
    }
}
