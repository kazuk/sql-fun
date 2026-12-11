//! Direct, target-side catalog dependency registrations.

use crate::sem::SequenceId;
use crate::{
    ast::ObjectKind,
    context::{ParseContext, SchemaFileContext},
    names::{ColumnName, FullName},
    sem::{
        AlterConstraint, AlterTable, AnalysisError, ColumnDrop, CreateTable, DropFunction,
        DropSequence, DropTable, DropView, OperatorIdentity, OwnershipIdentity, RuleIdentity,
        SourcePathWithSpan, TableId, TriggerIdentity, TypeReference, ViewDropCause, ViewId,
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Canonical identity of a catalog object participating in dependency tracking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DependencyIdentity {
    /// An installed database extension.
    Extension(String),
    /// A member whose catalog removal has no action.
    UnsupportedExtensionMember(Arc<OwnershipIdentity>),
    /// A relation identified by its canonical name.
    Relation(FullName),
    /// A bound table.
    Table(TableId),
    /// A bound ordinary or materialized view.
    View(ViewId),
    /// A bound sequence.
    Sequence(SequenceId),
    /// A column qualified by its relation, including a composite backing relation.
    Column(FullName, ColumnName),
    /// A named column belonging to a bound table.
    TableColumn(TableId, ColumnName),
    /// A named column belonging to a bound view.
    ViewColumn(ViewId, ColumnName),
    /// The current default of a bound table column.
    ColumnDefault(TableId, ColumnName),
    /// The generation expression of a bound table column.
    GeneratedColumn(TableId, ColumnName),
    /// An unnamed inline CHECK identified by its bound column and check ordinal.
    InlineCheck(TableId, ColumnName, usize),
    /// A named type, or its generated array when the reference denotes an array.
    Type(TypeReference),
    /// An exact routine overload.
    Routine(Arc<OwnershipIdentity>),
    /// A view default that references a relation or its row type.
    ViewDefault(ViewId),
    /// A constraint identified by its canonical table and local constraint name.
    Constraint(TableId, String),
    /// An index identified by its canonical catalog name.
    Index(FullName),
    /// An operator identified by its qualified name and exact operand types.
    Operator(Arc<OperatorIdentity>),
    /// A directional cast identified by its bound source and target types.
    Cast(Arc<CastIdentity>),
    /// A PostgreSQL operator class qualified by name and index access method.
    OperatorClass(FullName, String),
    /// A rule in its bound relation namespace.
    Rule(Arc<RuleIdentity>),
    /// A trigger in its bound relation namespace.
    Trigger(Arc<TriggerIdentity>),
    /// An unnamed inline foreign key and its retained declaration slot.
    InlineForeignKey(TableId, usize),
}

/// The ordered endpoints of a cast in the dependency graph.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CastIdentity {
    source: TypeReference,
    target: TypeReference,
}

impl CastIdentity {
    /// Type accepted by the cast.
    pub const fn source(&self) -> &TypeReference {
        &self.source
    }

    /// Type produced by the cast.
    pub const fn target(&self) -> &TypeReference {
        &self.target
    }
}

impl DependencyIdentity {
    pub(crate) const fn view(id: ViewId) -> Self {
        Self::View(id)
    }

    pub(crate) fn cast(source: &TypeReference, target: &TypeReference) -> Self {
        Self::Cast(Arc::new(CastIdentity {
            source: source.clone(),
            target: target.clone(),
        }))
    }

    pub(crate) const fn named_type(reference: TypeReference) -> Self {
        Self::Type(reference)
    }

    #[cfg(test)]
    pub(crate) const fn is_view(&self) -> bool {
        matches!(self, Self::View(_))
    }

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

    fn extension_member(&self, context: &impl ParseContext) -> Option<OwnershipIdentity> {
        Some(match self {
            Self::Sequence(id) => {
                OwnershipIdentity::named(ObjectKind::SEQUENCE, context.get_sequence_by_id(*id)?.0)
            }
            Self::View(id) => {
                let (name, view) = context.get_view_by_id(*id)?;
                let kind = if view.is_materialized() {
                    ObjectKind::MATERIALIZED_VIEW
                } else {
                    ObjectKind::VIEW
                };
                OwnershipIdentity::named(kind, name)
            }
            Self::Table(id) => {
                OwnershipIdentity::named(ObjectKind::TABLE, context.get_table_by_id(*id)?.0)
            }
            Self::Type(reference) if reference.is_array() == Some(false) => {
                let name = reference.effective_name(context)?;
                let kind = if context
                    .extension_membership(&OwnershipIdentity::named(ObjectKind::DOMAIN, name))
                    .is_some()
                {
                    ObjectKind::DOMAIN
                } else {
                    ObjectKind::TYPE
                };
                OwnershipIdentity::named(kind, name)
            }
            Self::Operator(identity) => identity.extension_member()?,
            Self::OperatorClass(name, method) => {
                OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_CLASS, name, method)
            }
            Self::Routine(identity) => identity.as_ref().clone(),
            Self::Cast(identity) => OwnershipIdentity::with_arguments(
                ObjectKind::CAST,
                &FullName::from_local_name("cast"),
                &[
                    Some(identity.source().clone()),
                    Some(identity.target().clone()),
                ],
            ),
            _ => return None,
        })
    }

    fn owning_extension<'a>(&self, context: &'a impl ParseContext) -> Option<&'a str> {
        let extension = context.extension_membership(&self.extension_member(context)?)?;
        if context.active_extension() == Some(extension) {
            None
        } else {
            Some(extension)
        }
    }

    pub(crate) fn requires_extension_removal(&self, context: &impl ParseContext) -> bool {
        matches!(self, Self::Operator(identity) if context.operator_is_system_required(identity))
            || self.owning_extension(context).is_some()
    }

    pub(crate) fn diagnostic_name(
        &self,
        context: &impl ParseContext,
    ) -> Option<sql_fun_core::analysis_problem::FullName> {
        let name = match self {
            Self::Extension(name) => return Some((&FullName::from_local_name(name)).into()),
            Self::UnsupportedExtensionMember(member) => Some(member.name()),
            Self::Operator(identity) => {
                return identity.name().full_name().as_ref().map(Into::into);
            }
            Self::Table(id)
            | Self::TableColumn(id, _)
            | Self::ColumnDefault(id, _)
            | Self::GeneratedColumn(id, _)
            | Self::InlineCheck(id, _, _)
            | Self::Constraint(id, _)
            | Self::InlineForeignKey(id, _) => Some(context.get_table_by_id(*id)?.0),
            Self::Sequence(id) => Some(context.get_sequence_by_id(*id)?.0),
            Self::Type(reference) => reference.effective_name(context),
            Self::Cast(identity) => {
                if let Some(name) = identity.source().effective_name(context) {
                    Some(name)
                } else {
                    identity.target().effective_name(context)
                }
            }
            Self::Routine(identity) => Some(identity.name()),
            Self::OperatorClass(name, _) => Some(name),
            Self::Rule(identity) => Some(identity.name()),
            Self::Trigger(identity) => Some(identity.name()),
            Self::View(id) | Self::ViewDefault(id) | Self::ViewColumn(id, _) => {
                Some(context.get_view_by_id(*id)?.0)
            }
            _ => self.relation_name(),
        }?;
        Some(name.into())
    }

    pub(super) fn rule_or_trigger_owner(&self) -> Option<Self> {
        let (table, view) = match self {
            Self::Rule(identity) => (identity.table_id(), identity.view_id()),
            Self::Trigger(identity) => (identity.table_id(), identity.view_id()),
            _ => return None,
        };
        if let Some(id) = table {
            Some(Self::Table(id))
        } else {
            view.map(Self::View)
        }
    }

    pub(crate) const fn relation_name(&self) -> Option<&FullName> {
        match self {
            Self::Relation(name) | Self::Column(name, _) | Self::Index(name) => Some(name),
            Self::Extension(_)
            | Self::UnsupportedExtensionMember(_)
            | Self::Sequence(_)
            | Self::Table(_)
            | Self::TableColumn(..)
            | Self::ColumnDefault(..)
            | Self::GeneratedColumn(..)
            | Self::InlineCheck(..)
            | Self::Constraint(..)
            | Self::InlineForeignKey(..)
            | Self::Operator(_)
            | Self::OperatorClass(..)
            | Self::Cast(..)
            | Self::Type(_)
            | Self::Routine(_)
            | Self::ViewColumn(..)
            | Self::View(_)
            | Self::Rule(_)
            | Self::Trigger(_)
            | Self::ViewDefault(_) => None,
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
}

#[derive(Clone, Copy)]
enum RemovalStatement<'a> {
    AlterTable(&'a AlterTable),
    DropView(&'a Arc<DropView>),
    DropSequence(&'a DropSequence),
    DropFunction(&'a Arc<DropFunction>),
    DropOperator(Option<&'a SourcePathWithSpan>),
    DropType(Option<&'a SourcePathWithSpan>),
    DropCast(Option<&'a SourcePathWithSpan>),
    DropTable(&'a DropTable),
}

impl<'a> DependencyRemovalSource<'a> {
    /// Record the ALTER TABLE statement initiating removal.
    pub const fn from_alter_table(statement: &'a AlterTable) -> Self {
        Self {
            statement: RemovalStatement::AlterTable(statement),
            dependents: &[],
        }
    }

    /// Record the view-drop statement initiating removal.
    pub const fn from_view_drop(statement: &'a Arc<DropView>) -> Self {
        Self {
            statement: RemovalStatement::DropView(statement),
            dependents: &[],
        }
    }

    pub(crate) const fn from_sequence_drop(statement: &'a DropSequence) -> Self {
        Self {
            statement: RemovalStatement::DropSequence(statement),
            dependents: &[],
        }
    }

    pub(crate) const fn from_function_drop(statement: &'a Arc<DropFunction>) -> Self {
        Self {
            statement: RemovalStatement::DropFunction(statement),
            dependents: &[],
        }
    }

    pub(crate) const fn from_operator_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropOperator(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_cast_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropCast(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_type_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropType(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_table_drop(statement: &'a DropTable) -> Self {
        Self {
            statement: RemovalStatement::DropTable(statement),
            dependents: &[],
        }
    }

    pub(crate) const fn is_table_drop(self) -> bool {
        matches!(self.statement, RemovalStatement::DropTable(_))
    }

    pub(crate) fn blocks_extension_removal(
        self,
        identity: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> bool {
        if matches!(identity, DependencyIdentity::Operator(operator)
            if context.operator_is_system_required(operator))
        {
            return true;
        }
        identity.owning_extension(context).is_some_and(|name| {
            !self.dependents.iter().any(|edge| {
                matches!(edge.dependent(), DependencyIdentity::Extension(extension) if extension == name)
            })
        })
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
            RemovalStatement::DropOperator(source)
            | RemovalStatement::DropType(source)
            | RemovalStatement::DropCast(source) => source,
            RemovalStatement::DropTable(statement) => statement.postgres_plan()?.source(),
        }
    }

    /// Whether the same operation will remove this relation.
    pub fn removes_relation(self, name: &FullName) -> bool {
        self.dependents
            .iter()
            .any(|edge| edge.dependent().is_relation(name))
    }

    pub(crate) fn removes_table(self, id: TableId) -> bool {
        if let RemovalStatement::DropTable(statement) = self.statement
            && statement
                .postgres_plan()
                .is_some_and(|plan| plan.roots().any(|root| root == id))
        {
            return true;
        }
        self.dependents
            .iter()
            .any(|edge| edge.dependent() == &DependencyIdentity::Table(id))
    }

    pub(crate) fn removes_view(self, id: ViewId) -> bool {
        let planned = match self.statement {
            RemovalStatement::DropView(drop) => drop.removals().contains(&id),
            RemovalStatement::DropFunction(drop) => drop.dependent_views().contains(&id),
            _ => false,
        };
        planned
            || self
                .dependents
                .iter()
                .any(|edge| edge.dependent() == &DependencyIdentity::View(id))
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
            RemovalStatement::DropType(_) => ViewDropCause::Type,
            RemovalStatement::DropCast(_) => ViewDropCause::Cast,
            RemovalStatement::DropTable(_) => ViewDropCause::Table(self.source_span().cloned()),
            RemovalStatement::DropSequence(statement) => {
                ViewDropCause::Sequence(Arc::new(statement.clone()))
            }
        }
    }

    pub(crate) fn removes(&self, identity: &DependencyIdentity) -> bool {
        self.dependents
            .iter()
            .any(|edge| edge.dependent() == identity)
    }

    pub(crate) fn record_table_history(self, table: &mut CreateTable) {
        if let RemovalStatement::AlterTable(statement) = self.statement
            && statement.table_id() != Some(table.id())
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

    /// Whether this action is implemented for the complete removal plan.
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool;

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
    removal_target: Option<DependencyIdentity>,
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
            removal_target: None,
        }
    }

    pub(crate) fn with_removal_target(mut self, target: DependencyIdentity) -> Self {
        self.removal_target = Some(target);
        self
    }

    fn removal_target(&self) -> &DependencyIdentity {
        self.removal_target.as_ref().unwrap_or(&self.dependent)
    }

    pub(crate) fn with_dependent(mut self, dependent: DependencyIdentity) -> Self {
        self.dependent = dependent;
        self
    }

    pub(crate) fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        self.action.remove(context, source)
    }

    pub(crate) fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        self.action.supports_removal(source)
    }

    pub(crate) fn supports_removal_in(
        &self,
        context: &impl ParseContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<bool, AnalysisError> {
        if !self.supports_removal(source) {
            return Ok(false);
        }
        let DependencyIdentity::TableColumn(id, column) = &self.dependent else {
            return Ok(true);
        };
        ColumnDrop::supports_catalog_removal(context, *id, column, source)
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

/// Catalog identities scheduled for removal in the current statement.
#[derive(Default)]
pub(crate) struct DependencyDropAnalysis {
    removed: HashSet<DependencyIdentity>,
    cascade_extensions: bool,
}

impl DependencyDropAnalysis {
    pub(crate) fn with_extension_cascades() -> Self {
        Self {
            cascade_extensions: true,
            ..Self::default()
        }
    }

    pub(crate) fn removes_index(&self, index: &FullName) -> bool {
        self.removed
            .contains(&DependencyIdentity::Index(index.clone()))
    }

    pub(crate) fn resolve(
        &mut self,
        context: &impl ParseContext,
        target: DependencyIdentity,
        cascade: bool,
    ) -> Result<Option<Vec<DependencyRegistration>>, AnalysisError> {
        Ok(self.resolve_all(context, &[target], cascade)?.ok())
    }

    pub(crate) fn resolve_all(
        &mut self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        cascade: bool,
    ) -> Result<Result<Vec<DependencyRegistration>, DependencyIdentity>, AnalysisError> {
        let mut visited: HashSet<_> = targets.iter().cloned().collect();
        let mut ordered = Vec::new();
        for target in targets {
            self.collect(context, target, cascade, &mut visited, &mut ordered)?;
        }
        if !cascade {
            for identity in targets
                .iter()
                .chain(ordered.iter().map(DependencyRegistration::dependent))
            {
                for edge in Self::removal_edges(context, identity) {
                    if !self.is_scheduled_for_removal(edge.dependent(), &visited) {
                        return Ok(Err(edge.dependent().clone()));
                    }
                }
            }
        }
        self.removed.extend(visited);
        Ok(Ok(ordered))
    }

    fn is_scheduled_for_removal(
        &self,
        dependent: &DependencyIdentity,
        scheduled: &HashSet<DependencyIdentity>,
    ) -> bool {
        let contains = |identity: &DependencyIdentity| {
            scheduled.contains(identity) || self.removed.contains(identity)
        };
        contains(dependent)
            || dependent
                .rule_or_trigger_owner()
                .as_ref()
                .is_some_and(contains)
            || matches!(dependent, DependencyIdentity::Column(owner, _)
                if contains(&DependencyIdentity::Relation(owner.clone())))
            || matches!(dependent, DependencyIdentity::TableColumn(id, _) | DependencyIdentity::ColumnDefault(id, _) | DependencyIdentity::GeneratedColumn(id, _) | DependencyIdentity::InlineCheck(id, _, _) | DependencyIdentity::Constraint(id, _) | DependencyIdentity::InlineForeignKey(id, _)
                if contains(&DependencyIdentity::Table(*id)))
            || matches!(dependent, DependencyIdentity::ViewColumn(id, _)
                if contains(&DependencyIdentity::View(*id)))
    }

    fn removal_edges<'a>(
        context: &'a impl ParseContext,
        target: &'a DependencyIdentity,
    ) -> impl Iterator<Item = &'a DependencyRegistration> {
        let view = match target {
            DependencyIdentity::View(id) => context.get_view_by_id(*id),
            _ => None,
        };
        let table = match target {
            DependencyIdentity::Table(id) => context.get_table_by_id(*id).map(|(_, table)| table),
            _ => None,
        };
        context
            .registered_dependents(target)
            .iter()
            .chain(table.into_iter().flat_map(|table| {
                table.column_names().into_iter().flat_map(|column| {
                    context
                        .registered_dependents(&DependencyIdentity::TableColumn(table.id(), column))
                })
            }))
            .chain(view.into_iter().flat_map(|(name, view)| {
                let relation = DependencyIdentity::Relation(name.clone());
                context.registered_dependents(&relation).iter().chain(
                    view.column_dependencies()
                        .flat_map(|identity| context.registered_dependents(&identity)),
                )
            }))
    }

    pub(crate) fn resolve_view_column_cascade(
        context: &impl ParseContext,
        views: &[ViewId],
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let targets: Vec<_> = views
            .iter()
            .filter_map(|id| context.get_view_by_id(*id))
            .flat_map(|(_, view)| view.column_dependencies())
            .collect();
        Self::default()
            .resolve_all(context, &targets, true)?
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
    ) -> Result<(), AnalysisError> {
        // A member reached through another object promotes the cascade to its
        // extension. The shared visited set also covers the member-to-owner cycle.
        if cascade
            && self.cascade_extensions
            && let Some(extension) = target.owning_extension(context)
        {
            let identity = DependencyIdentity::Extension(extension.to_owned());
            if !self.removed.contains(&identity) && visited.insert(identity.clone()) {
                self.collect(context, &identity, cascade, visited, ordered)?;
                ordered.push(SchemaFileContext::extension_removal(extension));
            }
        }
        let additional_edges = match target {
            DependencyIdentity::Extension(extension) => {
                SchemaFileContext::plan_extension_members(context, extension)
            }
            DependencyIdentity::Table(id) if self.cascade_extensions => {
                SchemaFileContext::plan_table_indexes(context, *id)
            }
            DependencyIdentity::Routine(_) if cascade => {
                SchemaFileContext::plan_routine_dependents(context, target)?
            }
            DependencyIdentity::Operator(identity) if cascade => {
                SchemaFileContext::plan_operator_dependents(context, identity)
            }
            _ if cascade => SchemaFileContext::plan_column_dependents(context, target)?,
            _ => Vec::new(),
        };
        for edge in Self::removal_edges(context, target).chain(&additional_edges) {
            let dependent = edge.removal_target();
            if (cascade
                || matches!(
                    edge.kind(),
                    DependencyKind::Owned | DependencyKind::Internal
                ))
                && !self.removed.contains(dependent)
                && visited.insert(dependent.clone())
            {
                self.collect(context, dependent, cascade, visited, ordered)?;
                ordered.push(edge.clone().with_dependent(dependent.clone()));
            }
        }
        Ok(())
    }
}
