//! Direct, target-side catalog dependency registrations.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{
    context::{ParseContext, SchemaFileContext},
    names::FullName,
    sem::{AlterConstraint, AlterTable, AnalysisError},
};

/// Canonical identity of a catalog object participating in dependency tracking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DependencyIdentity {
    /// A constraint identified by its canonical table and local constraint name.
    Constraint(FullName, String),
    /// An index identified by its canonical catalog name.
    Index(FullName),
    /// An unnamed inline foreign key and its retained declaration slot.
    InlineForeignKey(FullName, usize),
}

/// Whether deletion of the target requires explicit permission to propagate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyKind {
    /// Dropping the target automatically removes the dependent object.
    Owned,
    /// The dependent object blocks RESTRICT and is removed by CASCADE.
    Normal,
}

/// Catalog behavior of a registered dependent object.
///
/// Implementations keep all changes in the supplied context so the enclosing
/// statement can discard catalog and source-history changes together.
pub trait CatalogDependent: std::fmt::Debug + Send + Sync {
    /// Remove this object from the staged catalog, recording the source change.
    ///
    /// # Errors
    /// Returns an error if removal cannot be applied.
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: &AlterTable,
    ) -> Result<(), AnalysisError>;

    /// Apply a non-deletion change when the dependent uses the changed metadata.
    ///
    /// # Errors
    /// Returns an error if the staged catalog cannot apply the change.
    fn change_constraint(
        &self,
        _context: &mut SchemaFileContext,
        _source: &AlterTable,
        _change: &AlterConstraint,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
}

/// An edge registered when the dependent object enters the catalog.
#[derive(Clone, Debug)]
pub struct DependencyRegistration {
    dependent: DependencyIdentity,
    kind: DependencyKind,
    action: Arc<dyn CatalogDependent>,
}

impl DependencyRegistration {
    /// Construct an edge for a dependent whose target was resolved by its caller.
    pub fn new(
        dependent: DependencyIdentity,
        kind: DependencyKind,
        action: Arc<dyn CatalogDependent>,
    ) -> Self {
        Self {
            dependent,
            kind,
            action,
        }
    }

    pub(crate) fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: &AlterTable,
    ) -> Result<(), AnalysisError> {
        self.action.remove(context, source)
    }

    pub(crate) fn change_constraint(
        &self,
        context: &mut SchemaFileContext,
        source: &AlterTable,
        change: &AlterConstraint,
    ) -> Result<(), AnalysisError> {
        self.action.change_constraint(context, source, change)
    }

    /// Canonical identity of the dependent object.
    pub const fn dependent(&self) -> &DependencyIdentity {
        &self.dependent
    }

    /// Deletion behavior of the relationship.
    pub const fn kind(&self) -> DependencyKind {
        self.kind
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DependencyLayer {
    targets: HashMap<DependencyIdentity, Vec<DependencyRegistration>>,
    sources: HashMap<DependencyIdentity, Vec<DependencyIdentity>>,
}

impl DependencyLayer {
    pub(crate) fn get(&self, target: &DependencyIdentity) -> Option<&[DependencyRegistration]> {
        self.targets.get(target).map(Vec::as_slice)
    }

    pub(crate) fn sources(&self, dependent: &DependencyIdentity) -> Option<&[DependencyIdentity]> {
        self.sources.get(dependent).map(Vec::as_slice)
    }

    pub(crate) fn replace_sources(
        &mut self,
        dependent: DependencyIdentity,
        sources: Vec<DependencyIdentity>,
    ) {
        self.sources.insert(dependent, sources);
    }

    pub(crate) fn replace(
        &mut self,
        target: DependencyIdentity,
        dependents: Vec<DependencyRegistration>,
    ) {
        self.targets.insert(target, dependents);
    }
}

/// Edges removed by earlier operations in the same ALTER TABLE statement.
#[derive(Default)]
pub(crate) struct ConstraintDropAnalysis {
    removed: HashSet<DependencyIdentity>,
}

impl ConstraintDropAnalysis {
    pub(crate) fn removes_index(&self, index: &FullName) -> bool {
        self.removed
            .contains(&DependencyIdentity::Index(index.clone()))
    }

    pub(crate) fn resolve(
        &mut self,
        context: &impl ParseContext,
        target: DependencyIdentity,
        cascade: bool,
    ) -> Option<Vec<DependencyRegistration>> {
        let mut visited = HashSet::from([target.clone()]);
        let mut ordered = Vec::new();
        self.collect(context, &target, cascade, &mut visited, &mut ordered);
        if !cascade
            && visited.iter().any(|identity| {
                context.registered_dependents(identity).iter().any(|edge| {
                    !self.removed.contains(edge.dependent()) && !visited.contains(edge.dependent())
                })
            })
        {
            return None;
        }
        self.removed.extend(visited);
        Some(ordered)
    }

    fn collect(
        &self,
        context: &impl ParseContext,
        target: &DependencyIdentity,
        cascade: bool,
        visited: &mut HashSet<DependencyIdentity>,
        ordered: &mut Vec<DependencyRegistration>,
    ) {
        for edge in context.registered_dependents(target) {
            if (cascade || edge.kind() == DependencyKind::Owned)
                && !self.removed.contains(edge.dependent())
                && visited.insert(edge.dependent().clone())
            {
                self.collect(context, edge.dependent(), cascade, visited, ordered);
                ordered.push(edge.clone());
            }
        }
    }
}
