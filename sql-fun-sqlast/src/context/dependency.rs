//! Direct, target-side catalog dependency registrations.

use crate::{catalog_objects::OperatorClass, context::TypeInfoRead};

use crate::{
    catalog_objects::{
        AccessMethod, CollationId, EventTriggerId, OperatorFamily, Table, TablespaceId,
    },
    context::{
        BaseParseContext, ExtensionId, ForeignDataWrapperId, ForeignServerId, ParseContext,
        SchemaFileContext, TypeId,
    },
    identifier::CanonicalIdentifier,
    names::{ColumnName, ConstraintName, FullName},
    sem::{
        AlterConstraint, AlterTable, AnalysisError, AnalysisProblem, ColumnDrop, ConversionId,
        DropExtension, DropFunction, DropIndex, DropSchema, DropSequence, DropTable, DropView,
        ForeignTableId, IndexId, LanguageDefinition, OperatorClassId, OperatorFamilyId,
        OperatorFamilyKey, OperatorId, OwnershipIdentity, RemovalCause, RuleIdentity, SequenceId,
        SourcePathWithSpan, TableId, TextSearchConfigurationId, TextSearchDictionaryId,
        TextSearchParserId, TextSearchTemplateId, TransformIdentity, TriggerIdentity,
        TypeReference, UserMappingIdentity, ViewDropCause, ViewId,
    },
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Read direct relationships recorded in the catalog.
pub trait DependencyInfoRead: TypeInfoRead {
    /// Direct dependency registrations for a canonical target.
    fn registered_dependents(&self, target: &DependencyIdentity) -> &[DependencyRegistration];

    /// Targets on which the given dependent is directly registered.
    fn dependency_targets(&self, dependent: &DependencyIdentity) -> &[DependencyIdentity];

    /// Bind a named type dependency to the visible declaration.
    #[doc(hidden)]
    fn bind_type_dependency(&self, identity: &DependencyIdentity) -> DependencyIdentity {
        if let DependencyIdentity::Type(reference) = identity
            && let Some(name) = reference.full_name()
            && let Some(id) = self.type_id_impl(name)
        {
            return DependencyIdentity::Type(TypeReference::bound(
                id,
                reference.is_array() == Some(true),
            ));
        }
        identity.clone()
    }

    /// Direct relationships whose target is the given object.
    fn direct_dependents(&self, target: &DependencyIdentity) -> Vec<DependencyEdge> {
        let target = &self.bind_type_dependency(target);
        self.registered_dependents(target)
            .iter()
            .map(|registration| DependencyEdge::new(target, registration))
            .collect()
    }

    /// Direct relationships whose dependent is the given object.
    fn direct_dependencies(&self, dependent: &DependencyIdentity) -> Vec<DependencyEdge> {
        let dependent = &self.bind_type_dependency(dependent);
        self.dependency_targets(dependent)
            .iter()
            .flat_map(|target| {
                self.registered_dependents(target)
                    .iter()
                    .filter(|registration| registration.dependent() == dependent)
                    .map(|registration| DependencyEdge::new(target, registration))
            })
            .collect()
    }
}

/// An unresolved reference whose components retain their original boundaries.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OpaqueIdentity(Box<[CanonicalIdentifier]>);

impl OpaqueIdentity {
    /// Preserve identifier components without resolving or qualifying them.
    #[must_use]
    fn new(parts: &[String]) -> Self {
        Self(
            parts
                .iter()
                .map(|part| CanonicalIdentifier::from(part.as_str()))
                .collect(),
        )
    }

    /// Identifier components in declaration order.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(CanonicalIdentifier::as_str)
    }
}

/// Identity of a catalog object or reference participating in dependency tracking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum DependencyIdentity {
    /// An inspectable reference with no catalog object to remove.
    Opaque(OpaqueIdentity),
    /// An exact PostgreSQL namespace.
    Schema(String),
    /// An installed database extension.
    Extension(ExtensionId),
    /// A relation identified by its canonical name.
    Relation(FullName),
    /// A bound table.
    Table(TableId),
    /// A bound ordinary or materialized view.
    View(ViewId),
    /// A bound foreign table.
    ForeignTable(ForeignTableId),
    /// A column of a bound foreign table.
    ForeignColumn(ForeignTableId, ColumnName),
    /// A bound sequence.
    Sequence(SequenceId),
    /// The backing relation of a bound composite type.
    CompositeRelation(TypeId),
    /// An attribute of a bound composite type.
    CompositeColumn(TypeId, ColumnName),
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
    /// A default of a named column in a bound ordinary view.
    ViewColumnDefault(ViewId, ColumnName),
    /// A constraint identified by its canonical table and local constraint name.
    Constraint(TableId, ConstraintName),
    /// An index identified by its declaration.
    Index(IndexId),
    /// One exact operator declaration.
    Operator(OperatorId),
    /// A transform keyed by bound type and language.
    Transform(Arc<TransformIdentity>),
    /// A directional cast identified by its bound source and target types.
    Cast(Arc<CastIdentity>),
    /// One PostgreSQL collation declaration.
    Collation(CollationId),
    /// A database-wide PostgreSQL access method.
    AccessMethod(String),
    /// A PostgreSQL tablespace, independent of its current name.
    Tablespace(TablespaceId),
    /// A database-wide PostgreSQL procedural language.
    Language(FullName),
    /// A bound database-wide PostgreSQL event trigger.
    EventTrigger(EventTriggerId),
    /// One PostgreSQL encoding conversion creation.
    Conversion(ConversionId),
    /// A PostgreSQL text search configuration.
    TextSearchConfiguration(TextSearchConfigurationId),
    /// A PostgreSQL text search dictionary.
    TextSearchDictionary(TextSearchDictionaryId),
    /// A PostgreSQL text search template.
    TextSearchTemplate(TextSearchTemplateId),
    /// A single PostgreSQL text search parser creation.
    TextSearchParser(TextSearchParserId),
    /// A foreign-data wrapper bound to a particular creation.
    ForeignDataWrapper(ForeignDataWrapperId),
    /// A single foreign server creation.
    ForeignServer(ForeignServerId),
    /// A mapping identified by server and local principal.
    UserMapping(UserMappingIdentity),
    /// One operator class declaration.
    BoundOperatorClass(OperatorClassId),
    /// One PostgreSQL operator family declaration.
    OperatorFamily(OperatorFamilyId),
    /// Ordering members grouped by their containing family and sort family.
    OperatorFamilySortMembers(Arc<OperatorFamilySortIdentity>),
    /// A rule in its bound relation namespace.
    Rule(Arc<RuleIdentity>),
    /// A trigger in its bound relation namespace.
    Trigger(Arc<TriggerIdentity>),
    /// An inline foreign key identified by its retained declaration slot.
    InlineForeignKey(TableId, usize),
}

/// The members of one family that share an automatic dependency on a sort family.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OperatorFamilySortIdentity {
    referencing_family: OperatorFamilyId,
    sort_family: OperatorFamilyId,
}

impl OperatorFamilySortIdentity {
    pub(crate) const fn new(
        referencing_family: OperatorFamilyId,
        sort_family: OperatorFamilyId,
    ) -> Self {
        Self {
            referencing_family,
            sort_family,
        }
    }

    /// The family that contains the ordering members.
    pub const fn referencing_family(&self) -> OperatorFamilyId {
        self.referencing_family
    }

    /// The family that defines the sort order.
    pub const fn sort_family(&self) -> OperatorFamilyId {
        self.sort_family
    }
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

/// Exact targets in first-visit order. Each expression owns a separate collection.
#[derive(Clone, Debug, Default)]
pub(crate) struct DependencyTargets(Vec<DependencyIdentity>);

impl DependencyTargets {
    pub(super) fn insert(&mut self, target: DependencyIdentity) {
        if !self.0.contains(&target) {
            self.0.push(target);
        }
    }

    pub fn union<'a>(groups: impl IntoIterator<Item = &'a [DependencyIdentity]>) -> Self {
        let mut targets = Self::default();
        for target in groups.into_iter().flatten() {
            targets.insert(target.clone());
        }
        targets
    }

    // PostgreSQL drops a redundant relation address when an attribute of it is present.
    // Apply this within a single visit, never across independent declarations.
    pub(super) fn remove_redundant_relations(&mut self) {
        let relations: Vec<_> = self
            .0
            .iter()
            .filter_map(|target| match target {
                DependencyIdentity::TableColumn(id, _) => Some(DependencyIdentity::Table(*id)),
                DependencyIdentity::ViewColumn(id, _) => Some(DependencyIdentity::View(*id)),
                _ => None,
            })
            .collect();
        self.0.retain(|target| !relations.contains(target));
    }

    pub(crate) fn as_slice(&self) -> &[DependencyIdentity] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<DependencyIdentity> {
        self.0
    }
}

impl DependencyIdentity {
    pub(crate) fn affected_relations(
        context: &impl ParseContext,
        name: &FullName,
    ) -> Vec<FullName> {
        let mut roots = vec![Self::Relation(name.clone())];
        if let Some(id) = context.type_id_impl(name) {
            for array in [false, true] {
                roots.push(Self::Type(TypeReference::bound(id, array)));
            }
        }
        if let Some(table) = context.get_table_impl(name) {
            roots.push(Self::Table(table.id()));
            // Foreign keys can bind to a supporting index instead of the table.
            for index in context.indexes_for_table_id(table.id()) {
                roots.push(Self::Index(index.id()));
            }
        } else if let Some(view) = context.get_view_impl(name) {
            roots.push(Self::View(view.id()));
        } else if let Some(table) = context.foreign_table(name) {
            roots.push(Self::ForeignTable(table.id()));
        }
        let mut names = vec![name.clone()];
        for owner in Self::reachable_owners(context, roots, true) {
            let key = match owner {
                Self::View(id) => context.get_view_by_id(id).map(|(key, _)| key),
                Self::Table(id) => context.get_table_by_id(id).map(|(key, _)| key),
                _ => None,
            };
            if let Some(key) = key
                && !names.contains(key)
            {
                names.push(key.clone());
            }
        }
        names
    }

    pub(crate) fn routine_views(
        context: &impl ParseContext,
        targets: &[OwnershipIdentity],
    ) -> Vec<ViewId> {
        let roots = targets
            .iter()
            .map(|target| Self::Routine(Arc::new(target.clone())))
            .collect();
        Self::reachable_owners(context, roots, false)
            .into_iter()
            .filter_map(|owner| {
                if let Self::View(id) = owner {
                    Some(id)
                } else {
                    None
                }
            })
            .collect()
    }

    fn reachable_owners(
        context: &impl ParseContext,
        mut pending: Vec<Self>,
        include_link_owners: bool,
    ) -> Vec<Self> {
        let mut visited = std::collections::HashSet::new();
        let mut seen = std::collections::HashSet::new();
        let mut owners = Vec::new();
        while let Some(target) = pending.pop() {
            if !visited.insert(target.clone()) {
                continue;
            }
            for edge in DependencyDropAnalysis::removal_edges(context, &target) {
                let dependent = edge.dependent();
                if let Self::View(_) = dependent {
                    pending.push(dependent.clone());
                } else if !include_link_owners {
                    continue;
                }
                let owner = match dependent {
                    Self::Constraint(id, _)
                    | Self::TableColumn(id, _)
                    | Self::ColumnDefault(id, _)
                    | Self::InlineForeignKey(id, _)
                    | Self::GeneratedColumn(id, _)
                    | Self::InlineCheck(id, _, _) => Self::Table(*id),
                    Self::View(id) | Self::ViewColumn(id, _) | Self::ViewColumnDefault(id, _) => {
                        Self::View(*id)
                    }
                    Self::Table(id) => Self::Table(*id),
                    _ => {
                        let Some(owner) = dependent.rule_or_trigger_owner(context) else {
                            continue;
                        };
                        owner
                    }
                };
                if seen.insert(owner.clone()) {
                    owners.push(owner);
                }
            }
        }
        owners
    }
}

impl DependencyIdentity {
    pub(crate) const fn text_search_parser(id: TextSearchParserId) -> Self {
        Self::TextSearchParser(id)
    }

    pub(super) const fn text_search_parser_id(&self) -> Option<TextSearchParserId> {
        match self {
            Self::TextSearchParser(id) => Some(*id),
            _ => None,
        }
    }
    pub(crate) const fn text_search_template(id: TextSearchTemplateId) -> Self {
        Self::TextSearchTemplate(id)
    }

    pub(super) const fn text_search_template_id(&self) -> Option<TextSearchTemplateId> {
        match self {
            Self::TextSearchTemplate(id) => Some(*id),
            _ => None,
        }
    }

    pub(crate) const fn table(id: TableId) -> Self {
        Self::Table(id)
    }
    pub(crate) const fn foreign_table(id: ForeignTableId) -> Self {
        Self::ForeignTable(id)
    }
    pub(crate) fn foreign_column(id: ForeignTableId, name: &ColumnName) -> Self {
        Self::ForeignColumn(id, name.clone())
    }

    pub(crate) fn routine(identity: &Arc<OwnershipIdentity>) -> Self {
        Self::Routine(identity.clone())
    }
    pub(crate) const fn extension(id: ExtensionId) -> Self {
        Self::Extension(id)
    }

    /// Construct an unresolved dependency key from written identifier components.
    #[must_use]
    pub fn opaque(parts: &[String]) -> Self {
        Self::Opaque(OpaqueIdentity::new(parts))
    }

    const fn removal_is_noop(&self) -> bool {
        matches!(self, Self::Opaque(_))
    }

    /// Construct the dependency key for a resolved wrapper.
    pub const fn foreign_data_wrapper(id: ForeignDataWrapperId) -> Self {
        Self::ForeignDataWrapper(id)
    }

    pub(crate) fn user_mapping(key: &UserMappingIdentity) -> Self {
        Self::UserMapping(key.clone())
    }
    pub(crate) const fn foreign_server(id: ForeignServerId) -> Self {
        Self::ForeignServer(id)
    }

    /// Identify a collation by its declaration.
    pub const fn collation(id: CollationId) -> Self {
        Self::Collation(id)
    }

    pub(super) const fn collation_id(&self) -> Option<CollationId> {
        if let Self::Collation(id) = self {
            Some(*id)
        } else {
            None
        }
    }

    pub(crate) const fn view(id: ViewId) -> Self {
        Self::View(id)
    }

    pub(crate) const fn view_column_default(id: ViewId, column: ColumnName) -> Self {
        Self::ViewColumnDefault(id, column)
    }

    /// Identify a declared cast by its ordered type pair.
    #[must_use]
    pub fn cast(source: &TypeReference, target: &TypeReference) -> Self {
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
    pub const fn operator(id: OperatorId) -> Self {
        Self::Operator(id)
    }

    /// Identity to expose when a dependency is presented as a catalog object.
    ///
    /// A view default participates in dependency tracking separately from the view,
    /// but its public object identity is the owning relation.
    #[must_use]
    pub const fn object_identity(&self) -> Cow<'_, Self> {
        match self {
            Self::ForeignColumn(id, _) => Cow::Owned(Self::ForeignTable(*id)),
            Self::ViewColumnDefault(id, _) | Self::ViewColumn(id, _) => Cow::Owned(Self::View(*id)),
            Self::TableColumn(id, _) | Self::ColumnDefault(id, _) => Cow::Owned(Self::Table(*id)),
            Self::CompositeColumn(owner, _) => Cow::Owned(Self::CompositeRelation(*owner)),
            _ => Cow::Borrowed(self),
        }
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

    fn extension_owner<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Option<&'a DependencyRegistration> {
        context.registered_dependents(self).iter().find(|edge| {
            edge.kind() == DependencyKind::ExtensionOwner
                && !edge.dependent().is_active_extension(context)
        })
    }

    fn is_active_extension(&self, context: &impl ParseContext) -> bool {
        matches!(self, Self::Extension(id) if context.active_extension_id() == Some(*id))
    }

    pub(crate) fn is_system_required(&self, context: &impl ParseContext) -> bool {
        match self {
            Self::Schema(name) => context.schema_is_system_required(name),
            Self::Operator(id) => context.operator_id_is_system_required(*id),
            Self::Language(name) => LanguageDefinition::is_system_required(name),
            Self::Collation(id) => context
                .collation_by_id(*id)
                .is_some_and(|definition| definition.is_system_required(context)),
            Self::BoundOperatorClass(id) => context
                .operator_class_by_id(*id)
                .is_some_and(OperatorClass::is_system_required),
            Self::OperatorFamily(id) => context
                .operator_family_by_id(*id)
                .is_some_and(OperatorFamily::is_system_required),
            Self::AccessMethod(name) => context
                .access_method(name)
                .is_some_and(AccessMethod::is_builtin),
            _ => false,
        }
    }

    /// Bind a class name at the SQL boundary.
    pub fn operator_class(context: &dyn BaseParseContext, name: &FullName, method: &str) -> Self {
        if let Some(id) = context.operator_class_id(name, method) {
            Self::BoundOperatorClass(id)
        } else {
            Self::opaque(&[name.to_string(), method.to_owned()])
        }
    }

    pub(crate) fn removal_name(&self, context: &impl ParseContext) -> String {
        match self.diagnostic_name(context) {
            Some(name) => name.to_string(),
            None => "a registered dependent object".to_owned(),
        }
    }

    pub(crate) fn diagnostic_name(
        &self,
        context: &impl ParseContext,
    ) -> Option<sql_fun_core::analysis_problem::FullName> {
        let name = match self {
            Self::ForeignDataWrapper(id) => {
                return Some(
                    (&FullName::from_local_name(context.foreign_data_wrapper_by_id(*id)?.name()))
                        .into(),
                );
            }
            Self::Extension(id) => {
                return Some(
                    (&FullName::from_local_name(context.extension_name_by_id(*id)?)).into(),
                );
            }
            Self::Schema(name) | Self::AccessMethod(name) => {
                return Some((&FullName::from_local_name(name)).into());
            }
            Self::EventTrigger(id) => {
                return Some(
                    (&FullName::from_local_name(context.event_trigger_by_id(*id)?.0)).into(),
                );
            }
            Self::ForeignServer(id) => {
                return Some(
                    (&FullName::from_local_name(context.foreign_server_by_id(*id)?.name())).into(),
                );
            }
            Self::UserMapping(key) => {
                return Some((&FullName::from_local_name(&key.display_name(context)?)).into());
            }
            Self::Language(name) => return Some(name.into()),
            Self::Operator(id) => {
                return context
                    .operator_by_id(*id)?
                    .name()
                    .full_name()
                    .as_ref()
                    .map(Into::into);
            }
            Self::Table(id)
            | Self::TableColumn(id, _)
            | Self::ColumnDefault(id, _)
            | Self::GeneratedColumn(id, _)
            | Self::InlineCheck(id, _, _)
            | Self::Constraint(id, _)
            | Self::InlineForeignKey(id, _) => Some(context.get_table_by_id(*id)?.0),
            Self::Index(id) => {
                let index = context.get_index_by_id(*id)?;
                match index.sql_name() {
                    Some(name) => Some(name),
                    None => Some(context.get_table_by_id(index.target().table_id()?)?.0),
                }
            }
            Self::Sequence(id) => Some(context.get_sequence_by_id(*id)?.0),
            Self::Type(reference) => reference.effective_name(context),
            Self::Transform(identity) => identity.data_type().effective_name(context),
            Self::Cast(identity) => {
                if let Some(name) = identity.source().effective_name(context) {
                    Some(name)
                } else {
                    identity.target().effective_name(context)
                }
            }
            Self::Routine(identity) => identity.legacy_name(),
            Self::Conversion(id) => Some(context.conversion_by_id(*id)?.name()),
            Self::TextSearchDictionary(id) => {
                Some(context.text_search_dictionary_by_id(*id)?.name())
            }
            Self::TextSearchConfiguration(id) => {
                Some(context.text_search_configuration_binding(*id)?.0)
            }
            Self::BoundOperatorClass(id) => {
                return Some((&context.operator_class_by_id(*id)?.qualified_name()).into());
            }
            Self::CompositeRelation(id) | Self::CompositeColumn(id, _) => {
                Some(context.type_declaration_impl(*id)?.0)
            }
            Self::TextSearchParser(id) => Some(context.text_search_parser_by_id(*id)?.name()),
            Self::Collation(id) => {
                return Some((&context.collation_by_id(*id)?.qualified_name()).into());
            }
            Self::TextSearchTemplate(id) => Some(context.text_search_template_by_id(*id)?.name()),
            Self::OperatorFamily(id) => Some(context.operator_family_by_id(*id)?.key().name()),
            Self::OperatorFamilySortMembers(identity) => Some(
                context
                    .operator_family_by_id(identity.referencing_family())?
                    .key()
                    .name(),
            ),
            Self::Rule(identity) => {
                if identity.table_id().is_some() || identity.view_id().is_some() {
                    let schema = identity.current_target(context)?.schema()?;
                    return Some((&identity.name().replace_schema(schema)).into());
                }
                Some(identity.name())
            }
            Self::Trigger(identity) => {
                if identity.table_id().is_some()
                    || identity.view_id().is_some()
                    || identity.foreign_table_id().is_some()
                {
                    let schema = identity.current_relation(context)?.schema()?;
                    return Some((&identity.name().replace_schema(schema)).into());
                }
                Some(identity.name())
            }
            Self::ForeignTable(id) | Self::ForeignColumn(id, _) => {
                Some(context.foreign_table_by_id(*id)?.name())
            }
            Self::View(id) | Self::ViewColumn(id, _) | Self::ViewColumnDefault(id, _) => {
                Some(context.get_view_by_id(*id)?.0)
            }
            _ => self.relation_name(),
        }?;
        Some(name.into())
    }
}

#[cfg(test)]
mod diagnostic_name_tests {
    use std::sync::Arc;

    use crate::{
        context::{ParseContext, dependency::DependencyIdentity},
        names::FullName,
        sem::{RuleIdentity, TriggerIdentity},
        test_helpers::{apply, postgres, schema_creation_child},
    };

    #[test]
    fn bound_rule_and_trigger_names_follow_their_relation() -> testresult::TestResult {
        let parent =
            postgres("CREATE SCHEMA original; CREATE TABLE original.items (value integer);")?
                .freeze();
        let layer = schema_creation_child(parent.clone());
        let table = FullName::with_schema("original", "items");
        let rule = DependencyIdentity::Rule(Arc::new(RuleIdentity::new(&table, "r").bind(&layer)));
        let trigger_name = FullName::with_schema("original", "tr");
        let trigger = DependencyIdentity::Trigger(Arc::new(
            TriggerIdentity::postgres(&table, &trigger_name).bind(&layer),
        ));
        let moved = apply(
            layer,
            "ALTER SCHEMA original RENAME TO moved; CREATE SCHEMA original; CREATE TABLE original.items (value integer);",
        )?;
        for (identity, local) in [(rule, "r"), (trigger, "tr")] {
            let expected: sql_fun_core::analysis_problem::FullName =
                (&FullName::with_schema("moved", local)).into();
            assert_eq!(identity.diagnostic_name(&moved), Some(expected));
            let expected_parent: sql_fun_core::analysis_problem::FullName =
                (&FullName::with_schema("original", local)).into();
            assert_eq!(
                identity.diagnostic_name(&schema_creation_child(parent.clone())),
                Some(expected_parent)
            );
        }
        Ok(())
    }
}

impl DependencyIdentity {
    pub(super) fn rule_or_trigger_owner(&self, context: &impl BaseParseContext) -> Option<Self> {
        match self {
            Self::Rule(identity) => identity.dependency_owner(),
            Self::Trigger(identity) => identity.dependency_owner(context),
            _ => None,
        }
    }

    pub(crate) const fn relation_name(&self) -> Option<&FullName> {
        match self {
            Self::Relation(name) => Some(name),
            Self::Index(_)
            | Self::Schema(_)
            | Self::Extension(_)
            | Self::Opaque(_)
            | Self::AccessMethod(_)
            | Self::Tablespace(_)
            | Self::EventTrigger(_)
            | Self::ForeignDataWrapper(_)
            | Self::ForeignServer(_)
            | Self::UserMapping(_)
            | Self::Language(_)
            | Self::Sequence(_)
            | Self::Table(_)
            | Self::TableColumn(..)
            | Self::CompositeRelation(_)
            | Self::CompositeColumn(..)
            | Self::ColumnDefault(..)
            | Self::GeneratedColumn(..)
            | Self::InlineCheck(..)
            | Self::Constraint(..)
            | Self::InlineForeignKey(..)
            | Self::Operator(_)
            | Self::Collation(_)
            | Self::Conversion(_)
            | Self::TextSearchConfiguration(_)
            | Self::TextSearchDictionary(_)
            | Self::TextSearchTemplate(_)
            | Self::TextSearchParser(_)
            | Self::BoundOperatorClass(_)
            | Self::OperatorFamily(_)
            | Self::OperatorFamilySortMembers(_)
            | Self::Transform(..)
            | Self::Cast(..)
            | Self::Type(_)
            | Self::Routine(_)
            | Self::ViewColumn(..)
            | Self::ForeignColumn(..)
            | Self::ForeignTable(_)
            | Self::View(_)
            | Self::Rule(_)
            | Self::Trigger(_)
            | Self::ViewColumnDefault(..) => None,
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
    /// Membership makes the object part of removal of its extension.
    ExtensionMember,
    /// A member reached by a cascade promotes the removal to its extension.
    ExtensionOwner,
    /// The dependent object blocks RESTRICT and is removed by CASCADE.
    Normal,
    /// A relation tablespace dependency that blocks removal of the tablespace.
    Tablespace,
}

impl DependencyKind {
    pub(crate) const fn normal() -> Self {
        Self::Normal
    }

    pub(crate) const fn owned() -> Self {
        Self::Owned
    }
}

/// A direct catalog relationship, independent of how removal is implemented.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyEdge {
    target: DependencyIdentity,
    dependent: DependencyIdentity,
    kind: DependencyKind,
}

impl DependencyEdge {
    pub(crate) fn normal(dependent: &DependencyIdentity, target: &DependencyIdentity) -> Self {
        Self {
            dependent: dependent.clone(),
            target: target.clone(),
            kind: DependencyKind::Normal,
        }
    }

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
    AlterForeignTable(Option<&'a SourcePathWithSpan>),
    DropView(&'a Arc<DropView>),
    DropSequence(&'a DropSequence),
    DropFunction(&'a Arc<DropFunction>),
    DropOperator(Option<&'a SourcePathWithSpan>),
    DropType(Option<&'a SourcePathWithSpan>),
    DropCollation(Option<&'a SourcePathWithSpan>),
    DropOperatorClass(Option<&'a SourcePathWithSpan>),
    DropOperatorFamily(Option<&'a SourcePathWithSpan>),
    DropEventTrigger(Option<&'a SourcePathWithSpan>),
    DropProcedure(Option<&'a SourcePathWithSpan>),
    DropCast(Option<&'a SourcePathWithSpan>),
    DropTable(&'a DropTable),
    DropSqliteTable(&'a SourcePathWithSpan),
    DropForeignDataWrapper(Option<&'a SourcePathWithSpan>),
    DropExtension(&'a DropExtension),
    DropIndex(&'a DropIndex),
    DropSchema(&'a DropSchema),
}

impl<'a> RemovalStatement<'a> {
    fn source_span(self) -> Option<&'a SourcePathWithSpan> {
        match self {
            Self::AlterTable(statement) => Some(statement.source_span()),
            Self::DropView(statement) => statement.source().as_ref(),
            Self::DropSequence(statement) => statement.source(),
            Self::DropFunction(statement) => statement.source(),
            Self::AlterForeignTable(source)
            | Self::DropOperator(source)
            | Self::DropType(source)
            | Self::DropCollation(source)
            | Self::DropOperatorClass(source)
            | Self::DropOperatorFamily(source)
            | Self::DropEventTrigger(source)
            | Self::DropProcedure(source)
            | Self::DropForeignDataWrapper(source)
            | Self::DropCast(source) => source,
            Self::DropTable(statement) => statement.postgres_plan()?.source(),
            Self::DropSqliteTable(source) => Some(source),
            Self::DropExtension(statement) => statement.source(),
            Self::DropIndex(statement) => statement.source(),
            Self::DropSchema(statement) => statement.source(),
        }
    }
    fn removal_cause(self) -> RemovalCause {
        match self {
            Self::AlterForeignTable(source) => RemovalCause::alter_foreign_table(source),
            Self::AlterTable(statement) => RemovalCause::alter_table(statement),
            Self::DropView(statement) => RemovalCause::view(statement),
            Self::DropFunction(statement) => RemovalCause::Function(Arc::clone(statement)),
            Self::DropOperator(_) => RemovalCause::Operator,
            Self::DropType(_) => RemovalCause::Type,
            Self::DropCollation(_) => RemovalCause::Collation,
            Self::DropOperatorClass(_) => RemovalCause::OperatorClass,
            Self::DropOperatorFamily(_) => RemovalCause::OperatorFamily,
            Self::DropEventTrigger(_) => RemovalCause::EventTrigger,
            Self::DropProcedure(_) => RemovalCause::procedure(),
            Self::DropCast(_) => RemovalCause::Cast,
            Self::DropTable(_) | Self::DropSqliteTable(_) => {
                RemovalCause::Table(self.source_span().cloned())
            }
            Self::DropForeignDataWrapper(_) => {
                RemovalCause::ForeignDataWrapper(self.source_span().cloned())
            }
            Self::DropExtension(_) => RemovalCause::Extension(self.source_span().cloned()),
            Self::DropIndex(_) => RemovalCause::Index(self.source_span().cloned()),
            Self::DropSchema(_) => RemovalCause::Schema(self.source_span().cloned()),
            Self::DropSequence(statement) => RemovalCause::Sequence(Arc::new(statement.clone())),
        }
    }
    fn removes_view(self, id: ViewId) -> bool {
        match self {
            Self::DropView(drop) => drop.removals().contains(&id),
            Self::DropFunction(drop) => drop.dependent_views().contains(&id),
            _ => false,
        }
    }
    const fn alter_foreign_table(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self::AlterForeignTable(source)
    }
    const fn drop_procedure(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self::DropProcedure(source)
    }
}

impl<'a> DependencyRemovalSource<'a> {
    pub(crate) const fn alter_foreign_table(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::alter_foreign_table(source),
            dependents: &[],
        }
    }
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

    pub(crate) const fn from_class_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropOperatorClass(source),
            dependents: &[],
        }
    }
    pub(crate) const fn from_family_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropOperatorFamily(source),
            dependents: &[],
        }
    }
    pub(crate) const fn from_collation_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropCollation(source),
            dependents: &[],
        }
    }
    pub(crate) const fn from_event_trigger_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropEventTrigger(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_procedure_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::drop_procedure(source),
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

    pub(crate) const fn from_sqlite_table_drop(source: &'a SourcePathWithSpan) -> Self {
        Self {
            statement: RemovalStatement::DropSqliteTable(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_wrapper_drop(source: Option<&'a SourcePathWithSpan>) -> Self {
        Self {
            statement: RemovalStatement::DropForeignDataWrapper(source),
            dependents: &[],
        }
    }

    pub(crate) const fn from_extension_drop(statement: &'a DropExtension) -> Self {
        Self {
            statement: RemovalStatement::DropExtension(statement),
            dependents: &[],
        }
    }
    pub(crate) const fn from_index_drop(statement: &'a DropIndex) -> Self {
        Self {
            statement: RemovalStatement::DropIndex(statement),
            dependents: &[],
        }
    }

    pub(crate) const fn from_schema_drop(statement: &'a DropSchema) -> Self {
        Self {
            statement: RemovalStatement::DropSchema(statement),
            dependents: &[],
        }
    }

    pub(crate) fn blocks_extension_removal(
        self,
        identity: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> bool {
        identity.is_system_required(context)
            || identity.extension_owner(context).is_some_and(|owner| {
                !self
                    .dependents
                    .iter()
                    .any(|edge| edge.dependent() == owner.dependent())
            })
    }

    pub(crate) fn blocking_removal<'b>(
        self,
        context: &impl ParseContext,
        removals: &'b [DependencyRegistration],
    ) -> Result<Option<&'b DependencyIdentity>, AnalysisError> {
        let source = self.with_dependents(removals);
        for edge in removals {
            if edge.is_inert() {
                continue;
            }
            if !edge.supports_removal_in(context, source)?
                || source.blocks_extension_removal(edge.dependent(), context)
            {
                return Ok(Some(edge.dependent()));
            }
        }
        Ok(None)
    }

    pub(crate) const fn with_dependents(self, dependents: &'a [DependencyRegistration]) -> Self {
        Self { dependents, ..self }
    }

    /// The location of the statement responsible for removal, when available.
    pub fn source_span(self) -> Option<&'a SourcePathWithSpan> {
        self.statement.source_span()
    }

    /// Whether the same operation will remove this relation.
    pub fn removes_relation(self, name: &FullName) -> bool {
        self.dependents
            .iter()
            .any(|edge| edge.dependent().is_relation(name))
    }

    pub(crate) fn removes_composite_relation(self, id: TypeId) -> bool {
        self.dependents
            .iter()
            .any(|edge| edge.dependent() == &DependencyIdentity::CompositeRelation(id))
    }

    pub(crate) fn removes_operator_family(
        self,
        key: &OperatorFamilyKey,
        context: &impl ParseContext,
    ) -> bool {
        let Some(id) = context.operator_family_id(key) else {
            return false;
        };
        self.dependents.iter().any(|edge| {
            matches!(edge.dependent(), DependencyIdentity::OperatorFamily(family) if *family == id)
        })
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
        self.statement.removes_view(id)
            || self
                .dependents
                .iter()
                .any(|edge| edge.dependent() == &DependencyIdentity::View(id))
    }

    /// The provenance retained on a removed view.
    pub fn view_drop_cause(self) -> ViewDropCause {
        self.removal_cause()
    }

    pub(super) fn removal_cause(self) -> RemovalCause {
        self.statement.removal_cause()
    }

    pub(crate) fn removes(&self, identity: &DependencyIdentity) -> bool {
        self.dependents
            .iter()
            .any(|edge| edge.dependent() == identity)
    }

    pub(crate) fn record_table_history(self, table: &mut Table) {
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
    /// Replace a captured constraint name when this action removes the renamed constraint.
    /// Actions without a captured name keep their original registration.
    fn renamed_constraint(&self, _name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        None
    }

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

#[derive(Debug)]
struct DependentExtension(ExtensionId);

impl CatalogDependent for DependentExtension {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_extension(self.0, source.source_span());
        Ok(())
    }
}

impl DependencyRegistration {
    pub(crate) fn extension_removal(id: ExtensionId, kind: DependencyKind) -> Self {
        Self::new(
            DependencyIdentity::Extension(id),
            kind,
            Arc::new(DependentExtension(id)),
        )
    }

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

    pub(crate) fn is_inert(&self) -> bool {
        self.dependent.removal_is_noop() || self.removal_target().removal_is_noop()
    }

    fn removal_target(&self) -> &DependencyIdentity {
        self.removal_target.as_ref().unwrap_or(&self.dependent)
    }

    pub(crate) fn rename_constraint(mut self, table: TableId, name: &ConstraintName) -> Self {
        let destination = DependencyIdentity::Constraint(table, name.clone());
        if self.removal_target() == &self.dependent {
            if let Some(action) = self.action.renamed_constraint(name) {
                self.action = action;
            }
            if self.removal_target.is_some() {
                self.removal_target = Some(destination.clone());
            }
        }
        self.dependent = destination;
        self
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

#[cfg(test)]
mod constraint_registration_tests {
    use crate::{
        context::{
            ExtensionId,
            dependency::{DependencyIdentity, DependencyKind, DependencyRegistration},
        },
        sem::TableId,
    };
    use std::sync::Arc;

    #[test]
    fn explicit_removal_targets_follow_only_the_renamed_constraint() {
        let table = TableId::for_test(1);
        let old = DependencyIdentity::Constraint(table, "old".into());
        let new = DependencyIdentity::Constraint(table, "new".into());
        let edge = DependencyRegistration::extension_removal(
            ExtensionId::allocate(),
            DependencyKind::Normal,
        )
        .with_dependent(old.clone());
        let external = DependencyIdentity::Table(table);
        let retained = edge
            .clone()
            .with_removal_target(external.clone())
            .rename_constraint(table, &"new".into());
        assert_eq!(retained.dependent(), &new);
        assert_eq!(retained.removal_target(), &external);
        assert!(Arc::ptr_eq(&retained.action, &edge.action));
        let moved = edge
            .with_removal_target(old)
            .rename_constraint(table, &"new".into());
        assert_eq!(moved.removal_target, Some(new));
        assert_eq!(moved.kind(), DependencyKind::Normal);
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

#[derive(Clone, Copy)]
enum DropTraversal {
    OwnedOnly,
    Restrict,
    Cascade,
    OrderRegisteredActions,
}

impl DropTraversal {
    const fn visits(self, kind: DependencyKind, registered_action: bool) -> bool {
        match self {
            Self::OwnedOnly => matches!(kind, DependencyKind::Owned | DependencyKind::Internal),
            Self::Restrict => {
                registered_action
                    || matches!(
                        kind,
                        DependencyKind::Owned
                            | DependencyKind::Internal
                            | DependencyKind::ExtensionMember
                    )
            }
            Self::Cascade => true,
            Self::OrderRegisteredActions => registered_action,
        }
    }

    const fn uses_additional_edges(self) -> bool {
        !matches!(self, Self::Restrict | Self::OwnedOnly)
    }
}

/// Registered actions in application order for an entire DROP statement.
#[derive(Clone, Debug)]
pub(crate) struct DependencyRemovalPlan(Vec<DependencyRegistration>);

impl DependencyRemovalPlan {
    /// Validate the entire target set before publishing any registered action.
    pub(crate) fn analyze_roots(
        context: &mut impl ParseContext,
        roots: Vec<DependencyRegistration>,
        cascade: bool,
        source: DependencyRemovalSource<'_>,
        dependency: fn(String) -> AnalysisProblem,
        unsupported: fn(String) -> AnalysisProblem,
    ) -> Result<Option<Self>, AnalysisError> {
        let plan = match DependencyDropAnalysis::default()
            .resolve_registered_roots(context, roots, cascade)?
        {
            Ok(plan) => plan,
            Err(blocker) => {
                context.report_analysis_problem(dependency(blocker.removal_name(context)))?;
                return Ok(None);
            }
        };
        if let Some(blocker) = plan.blocking_removal(context, source)? {
            context.report_analysis_problem(unsupported(blocker.removal_name(context)))?;
            return Ok(None);
        }
        Ok(Some(plan))
    }

    pub(crate) fn blocking_removal(
        &self,
        context: &impl ParseContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<Option<&DependencyIdentity>, AnalysisError> {
        source.blocking_removal(context, &self.0)
    }

    pub(crate) fn apply(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.apply_dependency_removals(&self.0, source)
    }
}

struct RemovalTraversal {
    actions: HashMap<DependencyIdentity, DependencyRegistration>,
    traversal: DropTraversal,
    visited: HashSet<DependencyIdentity>,
    ordered: Vec<DependencyRegistration>,
}

impl RemovalTraversal {
    fn new(
        targets: &[DependencyIdentity],
        actions: HashMap<DependencyIdentity, DependencyRegistration>,
        traversal: DropTraversal,
    ) -> Self {
        let visited = targets
            .iter()
            .filter(|target| !actions.contains_key(*target))
            .cloned()
            .collect();
        Self {
            actions,
            traversal,
            visited,
            ordered: Vec::new(),
        }
    }

    fn has_registered_roots(&self) -> bool {
        !self.actions.is_empty()
    }

    fn take_actions(&mut self) -> HashMap<DependencyIdentity, DependencyRegistration> {
        self.ordered
            .drain(..)
            .map(|action| (action.dependent().clone(), action))
            .collect()
    }

    fn enter_root(&mut self, target: &DependencyIdentity) -> bool {
        !self.actions.contains_key(target) || self.visited.insert(target.clone())
    }

    fn finish_root(&mut self, target: &DependencyIdentity) {
        self.ordered.extend(self.actions.get(target).cloned());
    }

    fn enter_edge(
        &mut self,
        edge: &DependencyRegistration,
        removed: &HashSet<DependencyIdentity>,
    ) -> bool {
        let dependent = edge.removal_target();
        self.traversal
            .visits(edge.kind(), self.actions.contains_key(dependent))
            && !removed.contains(dependent)
            && self.visited.insert(dependent.clone())
    }

    fn finish_edge(&mut self, edge: &DependencyRegistration) {
        let dependent = edge.removal_target();
        let action = self
            .actions
            .get(dependent)
            .cloned()
            .unwrap_or_else(|| edge.clone().with_dependent(dependent.clone()));
        self.ordered.push(action);
    }
}

/// Catalog identities scheduled for removal in the current statement.
#[derive(Default)]
pub(crate) struct DependencyDropAnalysis {
    removed: HashSet<DependencyIdentity>,
}

impl DependencyDropAnalysis {
    pub(crate) fn resolve(
        &mut self,
        context: &impl ParseContext,
        target: DependencyIdentity,
        cascade: bool,
    ) -> Result<Option<Vec<DependencyRegistration>>, AnalysisError> {
        Ok(self.resolve_all(context, &[target], cascade)?.ok())
    }

    pub(crate) fn resolve_owned(
        &mut self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let plan = self.collect_plan(context, targets, HashMap::new(), DropTraversal::OwnedOnly)?;
        self.removed.extend(plan.visited);
        Ok(plan.ordered)
    }

    pub(crate) fn resolve_all(
        &mut self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        cascade: bool,
    ) -> Result<Result<Vec<DependencyRegistration>, DependencyIdentity>, AnalysisError> {
        self.resolve_plan(context, targets, HashMap::new(), cascade)
    }

    pub(crate) fn resolve_registered_roots(
        &mut self,
        context: &impl ParseContext,
        roots: Vec<DependencyRegistration>,
        cascade: bool,
    ) -> Result<Result<DependencyRemovalPlan, DependencyIdentity>, AnalysisError> {
        let targets: Vec<_> = roots.iter().map(|root| root.dependent().clone()).collect();
        let root_actions = targets.iter().cloned().zip(roots).collect();
        Ok(self
            .resolve_plan(context, &targets, root_actions, cascade)?
            .map(DependencyRemovalPlan))
    }

    fn resolve_plan(
        &mut self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        root_actions: HashMap<DependencyIdentity, DependencyRegistration>,
        cascade: bool,
    ) -> Result<Result<Vec<DependencyRegistration>, DependencyIdentity>, AnalysisError> {
        for target in targets {
            if let Some(owner) = target.extension_owner(context)
                && !targets.contains(owner.dependent())
            {
                return Ok(Err(owner.dependent().clone()));
            }
        }
        let traversal = if cascade {
            DropTraversal::Cascade
        } else {
            DropTraversal::Restrict
        };
        let mut plan = self.collect_plan(context, targets, root_actions, traversal)?;
        if !cascade {
            if let Some(blocker) = self.restrict_blocker(context, targets, &plan)? {
                return Ok(Err(blocker));
            }
            if plan.has_registered_roots() {
                // Order the accepted actions using the same dependency inventory as CASCADE.
                let actions = plan.take_actions();
                plan.ordered = self
                    .collect_plan(
                        context,
                        targets,
                        actions,
                        DropTraversal::OrderRegisteredActions,
                    )?
                    .ordered;
            }
        }
        if let Some(blocker) = self.partition_index_blocker(context, targets, &plan) {
            return Ok(Err(blocker));
        }
        self.removed.extend(plan.visited);
        Ok(Ok(plan.ordered))
    }

    fn partition_index_blocker(
        &self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        plan: &RemovalTraversal,
    ) -> Option<DependencyIdentity> {
        for identity in targets
            .iter()
            .chain(plan.ordered.iter().map(DependencyRegistration::dependent))
        {
            let DependencyIdentity::Index(id) = identity else {
                continue;
            };
            let index = context
                .get_index_by_id(*id)
                .expect("scheduled index must exist in the catalog");
            let Some(parent) = index.partition_parent() else {
                continue;
            };
            let parent = DependencyIdentity::Index(*parent);
            let table_removed = index.target().table_id().is_some_and(|id| {
                self.is_scheduled_for_removal(&DependencyIdentity::Table(id), &plan.visited)
            });
            if !table_removed && !self.is_scheduled_for_removal(&parent, &plan.visited) {
                return Some(parent);
            }
        }
        None
    }

    fn restrict_blocker(
        &self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        plan: &RemovalTraversal,
    ) -> Result<Option<DependencyIdentity>, AnalysisError> {
        for identity in targets
            .iter()
            .chain(plan.ordered.iter().map(DependencyRegistration::dependent))
        {
            let additional_edges = if plan.has_registered_roots() {
                Self::additional_edges(context, identity, DropTraversal::Restrict)?
            } else {
                Vec::new()
            };
            for edge in Self::removal_edges(context, identity).chain(&additional_edges) {
                if edge.kind() == DependencyKind::ExtensionOwner
                    && edge.dependent().is_active_extension(context)
                {
                    continue;
                }
                if !self.is_scheduled_for_removal(edge.dependent(), &plan.visited) {
                    return Ok(Some(edge.dependent().clone()));
                }
            }
        }
        Ok(None)
    }

    fn collect_plan(
        &self,
        context: &impl ParseContext,
        targets: &[DependencyIdentity],
        actions: HashMap<DependencyIdentity, DependencyRegistration>,
        traversal: DropTraversal,
    ) -> Result<RemovalTraversal, AnalysisError> {
        let mut plan = RemovalTraversal::new(targets, actions, traversal);
        for target in targets {
            if plan.enter_root(target) {
                self.collect(context, target, &mut plan)?;
                plan.finish_root(target);
            }
        }
        Ok(plan)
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
            || matches!(dependent, DependencyIdentity::CompositeColumn(owner, _)
                if contains(&DependencyIdentity::CompositeRelation(*owner)))
            || matches!(dependent, DependencyIdentity::TableColumn(id, _) | DependencyIdentity::ColumnDefault(id, _) | DependencyIdentity::GeneratedColumn(id, _) | DependencyIdentity::InlineCheck(id, _, _) | DependencyIdentity::Constraint(id, _) | DependencyIdentity::InlineForeignKey(id, _)
                if contains(&DependencyIdentity::Table(*id)))
            || matches!(dependent, DependencyIdentity::ViewColumn(id, _)
                if contains(&DependencyIdentity::View(*id)))
    }

    pub(super) fn removal_edges<'a>(
        context: &'a impl BaseParseContext,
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
        let direct = if target.removal_is_noop() {
            &[][..]
        } else {
            context.registered_dependents(target)
        };
        direct
            .iter()
            .chain(table.into_iter().flat_map(|table| {
                table.dependency_column_names().flat_map(|column| {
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
            .filter(|edge| !edge.is_inert())
    }

    fn additional_edges(
        context: &impl ParseContext,
        target: &DependencyIdentity,
        traversal: DropTraversal,
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        match target {
            DependencyIdentity::Routine(_) => {
                SchemaFileContext::plan_routine_dependents(context, target)
            }
            DependencyIdentity::Operator(id) => Ok(context
                .operator_by_id(*id)
                .map_or_else(Vec::new, |identity| {
                    SchemaFileContext::plan_operator_dependents(context, &identity)
                })),
            _ if traversal.uses_additional_edges() => {
                SchemaFileContext::plan_column_dependents(context, target)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn collect(
        &self,
        context: &impl ParseContext,
        target: &DependencyIdentity,
        plan: &mut RemovalTraversal,
    ) -> Result<(), AnalysisError> {
        let additional_edges = if plan.traversal.uses_additional_edges() {
            Self::additional_edges(context, target, plan.traversal)?
        } else {
            Vec::new()
        };
        for edge in Self::removal_edges(context, target).chain(&additional_edges) {
            if edge.kind() == DependencyKind::ExtensionOwner
                && edge.dependent().is_active_extension(context)
            {
                continue;
            }
            if plan.enter_edge(edge, &self.removed) {
                self.collect(context, edge.removal_target(), plan)?;
                plan.finish_edge(edge);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod registered_root_tests {
    use crate::context::dependency::DependencyInfoRead;
    use std::sync::{Arc, Mutex};

    use crate::{
        context::{
            AccessMethodInfoRead, ExtensionId, SchemaFileContext,
            dependency::{
                CatalogDependent, DependencyDropAnalysis, DependencyIdentity, DependencyKind,
                DependencyRegistration, DependencyRemovalSource,
            },
        },
        sem::AnalysisError,
        test_helpers::postgres,
    };

    #[test]
    fn opaque_roots_leave_edges_intact_during_mixed_removal() -> testresult::TestResult {
        let mut context = postgres(
            "CREATE ACCESS METHOD kept TYPE INDEX HANDLER placeholder;
            CREATE ACCESS METHOD removed TYPE INDEX HANDLER placeholder;",
        )?;
        let kept = DependencyIdentity::AccessMethod("kept".into());
        let removed = DependencyIdentity::AccessMethod("removed".into());
        let target = context.dependency_targets(&kept)[0].clone();
        let action = |method: &DependencyIdentity| {
            context
                .registered_dependents(&target)
                .iter()
                .find(|edge| edge.dependent() == method)
                .unwrap()
                .clone()
        };
        // A real callback would remove the surviving method if invoked.
        let opaque = action(&kept).with_dependent(target.clone());
        let resolved = action(&removed);
        let source = DependencyRemovalSource::from_cast_drop(None);
        for cascade in [false, true] {
            let plan = DependencyDropAnalysis::default()
                .resolve_registered_roots(&context, vec![opaque.clone()], cascade)?
                .expect("opaque removal succeeds");
            plan.apply(&mut context, source)?;
            assert_eq!(context.registered_dependents(&target).len(), 2);
            assert!(context.access_method("kept").is_some());
            assert!(context.access_method("removed").is_some());
        }
        let plan = DependencyDropAnalysis::default()
            .resolve_registered_roots(&context, vec![opaque, resolved], true)?
            .expect("mixed removal succeeds");
        plan.apply(&mut context, source)?;
        assert!(context.access_method("kept").is_some());
        assert!(context.access_method("removed").is_none());
        assert!(context.dependency_targets(&removed).is_empty());
        assert_eq!(context.dependency_targets(&kept), &[target]);
        Ok(())
    }

    #[rstest::rstest]
    #[case::requirement_first(&["a", "b", "c"], false)]
    #[case::dependent_first(&["c", "b", "a"], false)]
    #[case::recursive_cascade(&["a"], true)]
    fn executes_shared_dependents_once_before_roots(
        #[case] roots: &[&'static str],
        #[case] cascade: bool,
    ) -> testresult::TestResult {
        #[derive(Debug)]
        struct RecordRemoval(&'static str, Arc<Mutex<Vec<&'static str>>>);

        impl CatalogDependent for RecordRemoval {
            fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
                true
            }

            fn remove(
                &self,
                _context: &mut SchemaFileContext,
                _source: DependencyRemovalSource<'_>,
            ) -> Result<(), AnalysisError> {
                self.1.lock().unwrap().push(self.0);
                Ok(())
            }
        }

        let mut context = postgres("")?;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let ids: std::collections::HashMap<_, _> = ["a", "b", "c", "member"]
            .into_iter()
            .map(|name| (name, ExtensionId::allocate()))
            .collect();
        let registration = |name, kind| {
            DependencyRegistration::new(
                DependencyIdentity::Extension(ids[name]),
                kind,
                Arc::new(RecordRemoval(name, calls.clone())),
            )
        };
        for (target, dependent, kind) in [
            ("a", "b", DependencyKind::Normal),
            ("b", "c", DependencyKind::Normal),
            ("b", "member", DependencyKind::ExtensionMember),
            ("c", "member", DependencyKind::ExtensionMember),
        ] {
            context.register_dependency(
                DependencyIdentity::Extension(ids[target]),
                registration(dependent, kind),
            );
        }
        let plan = DependencyDropAnalysis::default()
            .resolve_registered_roots(
                &context,
                roots
                    .iter()
                    .map(|name| registration(name, DependencyKind::Normal))
                    .collect(),
                cascade,
            )?
            .expect("all dependent extensions are scheduled");
        plan.apply(&mut context, DependencyRemovalSource::from_cast_drop(None))?;
        assert_eq!(*calls.lock().unwrap(), ["member", "c", "b", "a"]);
        Ok(())
    }
}
