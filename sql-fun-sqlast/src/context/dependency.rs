//! Direct, target-side catalog dependency registrations.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::{
    ast::ObjectKind,
    context::{
        ParseContext, ResolvedTypeReference, SchemaFileContext, TypeInfoRead,
        type_info::CatalogTypeKey,
    },
    names::{ColumnName, FullName, OperatorName},
    sem::{
        AlterConstraint, AlterTable, AnalysisError, CreateTable, DropFunction, DropSequence,
        DropView, OperatorIdentity, OwnershipIdentity, SourcePathWithSpan, TypeReference,
        ViewDropCause,
    },
};

/// Canonical identity of a catalog object participating in dependency tracking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DependencyIdentity {
    /// A relation identified by its canonical name.
    Relation(FullName),
    /// A sequence identified by its canonical catalog name.
    Sequence(FullName),
    /// A column qualified by its relation, including a composite backing relation.
    Column(FullName, ColumnName),
    /// The current default of a bound table column.
    ColumnDefault(FullName, ColumnName),
    /// A named type, or its generated array when the reference denotes an array.
    Type(TypeReference),
    /// An exact routine overload.
    Routine(Arc<OwnershipIdentity>),
    /// A view default that references a relation or its row type.
    ViewDefault(FullName),
    /// A constraint identified by its canonical table and local constraint name.
    Constraint(FullName, String),
    /// An index identified by its canonical catalog name.
    Index(FullName),
    /// An operator identified by its qualified name and exact operand types.
    Operator(Arc<OperatorIdentity>),
    /// An unnamed inline foreign key and its retained declaration slot.
    InlineForeignKey(FullName, usize),
}

impl DependencyIdentity {
    /// Create the dependency identity for an exact operator overload.
    pub fn operator(identity: &OperatorIdentity) -> Self {
        Self::Operator(Arc::new(identity.clone()))
    }

    pub(crate) fn is_relation(&self, name: &FullName) -> bool {
        self.as_relation() == Some(name)
    }

    pub(crate) const fn as_relation(&self) -> Option<&FullName> {
        if let Self::Relation(name) = self {
            Some(name)
        } else {
            None
        }
    }

    pub(crate) fn diagnostic_name(&self) -> Option<&FullName> {
        match self {
            Self::Type(reference) => reference.full_name(),
            Self::Routine(identity) => Some(identity.name()),
            _ => self.relation_name(),
        }
    }

    pub(crate) const fn relation_name(&self) -> Option<&FullName> {
        match self {
            Self::Relation(name)
            | Self::Sequence(name)
            | Self::Column(name, _)
            | Self::ColumnDefault(name, _)
            | Self::ViewDefault(name)
            | Self::Index(name)
            | Self::Constraint(name, _)
            | Self::InlineForeignKey(name, _) => Some(name),
            Self::Operator(_) | Self::Type(_) | Self::Routine(_) => None,
        }
    }
}

/// Internal catalog key behind a name-based dependency identity.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DependencyKey(DependencyKeyKind);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum DependencyKeyKind {
    Type(ResolvedTypeReference),
    Routine(ObjectKind, FullName, Vec<Option<CatalogTypeKey>>),
    Operator(OperatorName, Option<CatalogTypeKey>, CatalogTypeKey),
    Named(DependencyIdentity),
}

impl DependencyKey {
    pub(crate) fn bind(
        catalog: &(impl TypeInfoRead + ?Sized),
        identity: &DependencyIdentity,
    ) -> Self {
        if let DependencyIdentity::Type(reference) = identity
            && let Some(bound) = ResolvedTypeReference::bind(catalog, reference)
        {
            return Self(DependencyKeyKind::Type(bound));
        }
        if let DependencyIdentity::Routine(routine) = identity
            && let Some(arguments) = routine.arguments()
        {
            let arguments = arguments
                .iter()
                .map(|argument| {
                    argument
                        .as_ref()
                        .map(|ty| CatalogTypeKey::from_reference(catalog, ty))
                })
                .collect();
            return Self(DependencyKeyKind::Routine(
                routine.kind(),
                routine.name().clone(),
                arguments,
            ));
        }
        if let DependencyIdentity::Operator(operator) = identity {
            let operands = operator.operands();
            let left = operands
                .left()
                .map(|ty| CatalogTypeKey::from_reference(catalog, ty));
            let right = CatalogTypeKey::from_reference(catalog, operands.right());
            return Self(DependencyKeyKind::Operator(
                operator.name().clone(),
                left,
                right,
            ));
        }
        Self(DependencyKeyKind::Named(identity.clone()))
    }

    pub(crate) fn project(
        &self,
        catalog: &(impl TypeInfoRead + ?Sized),
    ) -> Option<DependencyIdentity> {
        match &self.0 {
            DependencyKeyKind::Type(bound) => {
                Some(DependencyIdentity::Type(bound.named_reference(catalog)?))
            }
            DependencyKeyKind::Routine(kind, name, arguments) => {
                let mut projected = Vec::with_capacity(arguments.len());
                for argument in arguments {
                    projected.push(Self::project_optional_type(catalog, argument.as_ref())?);
                }
                Some(DependencyIdentity::Routine(Arc::new(
                    OwnershipIdentity::with_arguments(*kind, name, &projected),
                )))
            }
            DependencyKeyKind::Operator(name, left, right) => {
                let left = Self::project_optional_type(catalog, left.as_ref())?;
                let right = right.reference(catalog)?;
                Some(DependencyIdentity::operator(
                    &OperatorIdentity::from_signature(name.clone(), left, right),
                ))
            }
            DependencyKeyKind::Named(identity) => Some(identity.clone()),
        }
    }

    fn project_optional_type(
        catalog: &(impl TypeInfoRead + ?Sized),
        ty: Option<&CatalogTypeKey>,
    ) -> Option<Option<TypeReference>> {
        match ty {
            Some(ty) => Some(Some(ty.reference(catalog)?)),
            None => Some(None),
        }
    }
}

/// Catalog relationship semantics, including how target removal propagates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyKind {
    /// Dropping the target automatically removes the dependent object.
    Owned,
    /// The dependent is an internal implementation object that belongs to the target.
    /// PostgreSQL does not allow removing it independently of its target.
    Internal,
    /// The dependent object blocks RESTRICT and is removed by CASCADE.
    Normal,
}

/// A direct catalog relationship, independent of how removal is implemented.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyEdge {
    target: DependencyIdentity,
    dependent: DependencyIdentity,
    kind: DependencyKind,
}

impl DependencyEdge {
    pub(crate) fn new(target: &DependencyIdentity, registration: &DependencyRegistration) -> Self {
        Self {
            target: target.clone(),
            dependent: registration.dependent().clone(),
            kind: registration.kind(),
        }
    }

    /// The object required by the dependent.
    pub const fn target(&self) -> &DependencyIdentity {
        &self.target
    }

    /// The object that requires the target.
    pub const fn dependent(&self) -> &DependencyIdentity {
        &self.dependent
    }

    /// The semantics of this relationship.
    pub const fn kind(&self) -> DependencyKind {
        self.kind
    }
}

/// Provenance and planned effects of a registered removal.
#[derive(Clone, Copy)]
pub struct DependencyRemovalSource<'a> {
    statement: RemovalStatement<'a>,
    dependents: &'a [DependencyRegistration],
    removed_relations: &'a [FullName],
}

#[derive(Clone, Copy)]
enum RemovalStatement<'a> {
    AlterTable(&'a AlterTable),
    DropView(&'a Arc<DropView>),
    DropSequence(&'a DropSequence),
    DropFunction(&'a Arc<DropFunction>),
    DropOperator(Option<&'a SourcePathWithSpan>),
}

impl<'a> DependencyRemovalSource<'a> {
    /// Record the ALTER TABLE statement initiating removal.
    pub const fn from_alter_table(statement: &'a AlterTable) -> Self {
        Self {
            statement: RemovalStatement::AlterTable(statement),
            dependents: &[],
            removed_relations: &[],
        }
    }

    /// Record the view-drop statement initiating removal.
    pub fn from_view_drop(statement: &'a Arc<DropView>) -> Self {
        Self {
            statement: RemovalStatement::DropView(statement),
            dependents: &[],
            removed_relations: statement.removals(),
        }
    }

    pub(crate) const fn from_sequence_drop(statement: &'a DropSequence) -> Self {
        Self {
            statement: RemovalStatement::DropSequence(statement),
            dependents: &[],
            removed_relations: &[],
        }
    }

    pub(crate) const fn from_function_drop(statement: &'a Arc<DropFunction>) -> Self {
        Self {
            statement: RemovalStatement::DropFunction(statement),
            dependents: &[],
            removed_relations: &[],
        }
    }

    pub(crate) const fn from_operator_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropOperator(source),
            dependents: &[],
            removed_relations: &[],
        }
    }

    pub(crate) const fn with_dependents(self, dependents: &'a [DependencyRegistration]) -> Self {
        Self { dependents, ..self }
    }

    /// The location of the statement responsible for removal, when available.
    pub fn source_span(self) -> Option<&'a SourcePathWithSpan> {
        match self.statement {
            RemovalStatement::AlterTable(statement) => Some(statement.source_span()),
            RemovalStatement::DropView(statement) => statement.source().as_ref(),
            RemovalStatement::DropSequence(statement) => statement.source(),
            RemovalStatement::DropFunction(statement) => statement.source(),
            RemovalStatement::DropOperator(source) => source,
        }
    }

    /// Whether the same operation will remove this relation.
    pub fn removes_relation(self, name: &FullName) -> bool {
        self.removed_relations.contains(name)
            || self
                .dependents
                .iter()
                .any(|edge| edge.dependent().is_relation(name))
    }

    /// The provenance retained on a removed view.
    pub fn view_drop_cause(self) -> ViewDropCause {
        match self.statement {
            RemovalStatement::AlterTable(statement) => ViewDropCause::alter_table(statement),
            RemovalStatement::DropView(statement) => ViewDropCause::view(statement),
            RemovalStatement::DropFunction(statement) => {
                ViewDropCause::Function(Arc::clone(statement))
            }
            RemovalStatement::DropOperator(_) => ViewDropCause::Operator,
            RemovalStatement::DropSequence(statement) => {
                ViewDropCause::Sequence(Arc::new(statement.clone()))
            }
        }
    }

    pub(crate) fn record_table_history(self, target: &FullName, table: &mut CreateTable) {
        if let RemovalStatement::AlterTable(statement) = self.statement
            && statement
                .resolved_target()
                .is_none_or(|target_table| target_table.full_name() != target)
        {
            table.record_cascade_source(statement);
        }
    }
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
        source: DependencyRemovalSource<'_>,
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
    catalog_key: Option<DependencyKey>,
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
            catalog_key: None,
            kind,
            action,
        }
    }

    pub(crate) fn with_dependent(mut self, dependent: DependencyIdentity) -> Self {
        self.dependent = dependent;
        self.catalog_key = None;
        self
    }

    pub(crate) fn bind_key(&mut self, catalog: &impl TypeInfoRead) -> DependencyKey {
        let key = DependencyKey::bind(catalog, &self.dependent);
        self.catalog_key = Some(key.clone());
        key
    }

    pub(crate) const fn catalog_key(&self) -> Option<&DependencyKey> {
        self.catalog_key.as_ref()
    }

    pub(crate) fn project(&self, catalog: &(impl TypeInfoRead + ?Sized)) -> Option<Self> {
        let mut registration = self.clone();
        if let Some(key) = &self.catalog_key {
            registration.dependent = key.project(catalog)?;
        }
        Some(registration)
    }

    pub(crate) fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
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
    targets: HashMap<DependencyKey, Vec<DependencyRegistration>>,
    sources: HashMap<DependencyKey, Vec<DependencyKey>>,
}

impl DependencyLayer {
    pub(crate) fn get(&self, target: &DependencyKey) -> Option<&[DependencyRegistration]> {
        self.targets.get(target).map(Vec::as_slice)
    }

    pub(crate) fn sources(&self, dependent: &DependencyKey) -> Option<&[DependencyKey]> {
        self.sources.get(dependent).map(Vec::as_slice)
    }

    pub(crate) fn replace_sources(
        &mut self,
        dependent: DependencyKey,
        sources: Vec<DependencyKey>,
    ) {
        self.sources.insert(dependent, sources);
    }

    pub(crate) fn replace(
        &mut self,
        target: DependencyKey,
        dependents: Vec<DependencyRegistration>,
    ) {
        self.targets.insert(target, dependents);
    }
}

/// Catalog identities scheduled for removal in the current statement.
#[derive(Default)]
pub(crate) struct DependencyDropAnalysis {
    removed: HashSet<DependencyIdentity>,
}

impl DependencyDropAnalysis {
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
        self.resolve_all(context, &[target], cascade).ok()
    }

    pub(crate) fn resolve_all(
        &mut self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        cascade: bool,
    ) -> Result<Vec<DependencyRegistration>, DependencyIdentity> {
        let mut visited: HashSet<_> = targets.iter().cloned().collect();
        let mut ordered = Vec::new();
        for target in targets {
            self.collect(context, target, cascade, &mut visited, &mut ordered);
        }
        if !cascade {
            for identity in targets
                .iter()
                .chain(ordered.iter().map(DependencyRegistration::dependent))
            {
                for edge in Self::removal_edges(context, identity) {
                    if !self.is_scheduled_for_removal(edge.dependent(), &visited) {
                        return Err(edge.dependent().clone());
                    }
                }
            }
        }
        self.removed.extend(visited);
        Ok(ordered)
    }

    fn is_scheduled_for_removal(
        &self,
        dependent: &DependencyIdentity,
        scheduled: &HashSet<DependencyIdentity>,
    ) -> bool {
        let contains = |identity| scheduled.contains(identity) || self.removed.contains(identity);
        contains(dependent)
            || matches!(dependent, DependencyIdentity::Column(owner, _)
                if contains(&DependencyIdentity::Relation(owner.clone())))
    }

    fn removal_edges<'a>(
        context: &'a impl ParseContext,
        target: &'a DependencyIdentity,
    ) -> impl Iterator<Item = &'a DependencyRegistration> {
        context.registered_dependents(target).iter().chain(
            target.as_relation().into_iter().flat_map(|name| {
                Self::view_column_targets(context, name)
                    .flat_map(|identity| context.registered_dependents(&identity))
            }),
        )
    }

    fn view_column_targets<'a>(
        context: &'a impl ParseContext,
        name: &'a FullName,
    ) -> impl Iterator<Item = DependencyIdentity> + 'a {
        context
            .get_view_impl(name)
            .into_iter()
            .flat_map(|view| view.column_dependencies(name))
    }

    pub(crate) fn resolve_view_column_cascade<'a>(
        context: &impl ParseContext,
        views: impl IntoIterator<Item = &'a FullName>,
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let targets: Vec<_> = views
            .into_iter()
            .flat_map(|name| Self::view_column_targets(context, name))
            .collect();
        Self::default()
            .resolve_all(context, &targets, true)
            .map_err(|_| {
                AnalysisError::unexpected_input_error("cascading view column removal was blocked")
            })
    }

    fn collect(
        &self,
        context: &impl ParseContext,
        target: &DependencyIdentity,
        cascade: bool,
        visited: &mut HashSet<DependencyIdentity>,
        ordered: &mut Vec<DependencyRegistration>,
    ) {
        for edge in Self::removal_edges(context, target) {
            if (cascade
                || matches!(
                    edge.kind(),
                    DependencyKind::Owned | DependencyKind::Internal
                ))
                && !self.removed.contains(edge.dependent())
                && visited.insert(edge.dependent().clone())
            {
                self.collect(context, edge.dependent(), cascade, visited, ordered);
                ordered.push(edge.clone());
            }
        }
    }
}
