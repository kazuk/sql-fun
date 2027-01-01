#[cfg(test)]
use crate::sem::ViewDropCause;
use crate::{
    catalog_objects::{TablespaceId, View},
    context::{
        ObjectInfoRead,
        dependency::{DependencyIdentity, DependencyRegistration},
    },
    names::{FullName, ViewName},
    sem::{
        AlterView, AnalysisError, CreateRule, CreateTableAs, CreateView, DropView,
        ViewDeleteSupport, ViewId, ViewInsertSupport, ViewMergeSupport, ViewUpdateSupport,
        expand_relation_search_path,
    },
};

/// Recorded view dependents of a relation.
#[derive(Default)]
pub struct ViewDependents {
    /// Views whose defining queries depend on the relation.
    queries: Vec<FullName>,
    /// Views with column defaults that depend on the relation.
    defaults: Vec<FullName>,
}

impl ViewDependents {
    pub(super) fn collect_edges<'a>(
        &mut self,
        catalog: &impl ViewInfoRead,
        edges: impl IntoIterator<Item = &'a DependencyRegistration>,
    ) {
        for edge in edges {
            let (id, names) = match edge.dependent() {
                DependencyIdentity::View(id) => (id, &mut self.queries),
                DependencyIdentity::ViewColumnDefault(id, _) => (id, &mut self.defaults),
                _ => continue,
            };
            if let Some((name, _)) = catalog.get_view_by_id(*id)
                && !names.contains(name)
            {
                names.push(name.clone());
            }
        }
    }

    /// Construct the dependencies reported by a catalog.
    #[must_use]
    pub const fn new(queries: Vec<FullName>, defaults: Vec<FullName>) -> Self {
        Self { queries, defaults }
    }

    /// Views whose defining queries depend on the relation.
    #[must_use]
    pub const fn queries(&self) -> &[FullName] {
        self.queries.as_slice()
    }

    /// Views whose column defaults depend on the relation.
    #[must_use]
    pub const fn defaults(&self) -> &[FullName] {
        self.defaults.as_slice()
    }
}

/// get view definition
pub trait ViewInfoRead: ObjectInfoRead {
    /// get `CREATE VIEW` statement by view name
    fn get_view(&self, key: &ViewName) -> Option<&View> {
        expand_relation_search_path(self, key.full_name(), |key| self.get_view_impl(key))
    }

    /// Inspect retained deletion evidence in catalog tests.
    #[cfg(test)]
    fn deleted_view(&self, _name: &FullName) -> Option<(&View, &ViewDropCause)>;

    /// Effective defining-query and column-default dependents of a relation.
    fn view_dependents(&self, _name: &FullName) -> ViewDependents {
        ViewDependents::default()
    }

    /// Find the current qualified name and definition of a visible view.
    fn get_view_by_id(&self, _id: ViewId) -> Option<(&FullName, &View)>;

    /// get `CREATE VIEW` statement by view name
    fn get_view_impl(&self, key: &FullName) -> Option<&View>;
}

/// store update view definitions
pub trait ViewInfoWrite
where
    Self: Sized,
{
    /// Apply a validated DROP VIEW statement.
    fn apply_drop_view(self, statement: &DropView) -> Result<Self, AnalysisError>;

    /// apply `alter view` statement to current schema
    fn apply_alter_view(self, alter_table: &AlterView) -> Result<Self, AnalysisError>;

    /// apply `create view` to current schema
    fn apply_create_view(self, create_view: &CreateView) -> Result<Self, AnalysisError>;

    /// Apply the defining-query update of an analyzed SELECT rule.
    fn apply_select_rule_to_view(self, rule: &CreateRule) -> Result<Self, AnalysisError>;

    /// apply `create table as` statement to current schema
    fn apply_create_table_as(
        self,
        create_table_as: &CreateTableAs,
        tablespace: TablespaceId,
    ) -> Result<Self, AnalysisError>;
}

/// Catalog service for view destinations. The name is already bound and
/// qualified; this is not a second search-path lookup.
pub trait ViewInsertInfoRead {
    /// Retrieve explicitly registered support by exact identity, without deriving
    /// capabilities or interpreting absence. The analyzer owns those decisions.
    fn view_insert_support(&self, view: &FullName) -> Option<&ViewInsertSupport>;
}

/// Catalog service for view destinations. The name is already bound and
/// qualified; this is not a second search-path lookup.
pub trait ViewUpdateInfoRead {
    /// Retrieve explicitly registered support by exact identity, without deriving
    /// capabilities or interpreting absence. The analyzer owns those decisions.
    fn view_update_support(&self, view: &FullName) -> Option<&ViewUpdateSupport>;
}

/// DELETE capability service for an already bound, qualified ordinary view.
pub trait ViewDeleteInfoRead {
    /// Return a completed decision without executing trigger or rule bodies.
    /// Catalogs without the required metadata must leave this explicitly
    /// unimplemented, rather than inventing success or a read-only decision.
    fn view_delete_support(&self, view: &FullName) -> ViewDeleteSupport;
}

/// Catalog service for MERGE view targets. The name is already bound and
/// qualified; this is not a second search-path lookup.
pub trait ViewMergeInfoRead {
    /// Return explicit MERGE eligibility and action-column metadata.
    ///
    /// Implementations must account for view updatability, rules and
    /// action-specific INSTEAD OF triggers. Missing metadata must remain
    /// explicitly unimplemented rather than being interpreted as success.
    fn view_merge_support(&self, view: &FullName) -> ViewMergeSupport;
}
