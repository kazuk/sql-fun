use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    catalog_objects::TablespaceId,
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterView, AnalysisError, ColumnDefinition, ColumnRename,
        CreateTableAs, CreateView, ObjectPrivilegeDeclaration, OwnerSpecification, ReplicaIdentity,
        ResultColumnCollection, RuleIdentity, RuleReferences, SelectStatement, SemanticVisitorMut,
        SourcePathWithSpan, TriggerReferences,
    },
};

/// Identity of a logical view within an in-memory catalog lineage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ViewId(u64);

impl ViewId {
    #[cfg(test)]
    pub(crate) const fn for_test(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn storage_id(self) -> u64 {
        self.0
    }
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("view identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Installed ordinary or materialized view.
#[derive(Debug, Clone)]
pub struct View {
    id: ViewId,
    definition: ViewDefinition,
    resolved_tablespace: Option<TablespaceId>,
}

#[derive(Debug, Clone)]
enum ViewDefinition {
    View(Box<CreateView>),
    MaterializedView(Box<CreateTableAs>),
}

pub(crate) enum ViewOwnerMatch {
    Matches,
    DoesNotMatch,
    Indeterminate,
}

impl View {
    /// Effective tablespace for an installed materialized view.
    #[must_use]
    pub const fn resolved_tablespace(&self) -> Option<TablespaceId> {
        self.resolved_tablespace
    }

    pub(crate) const fn set_resolved_tablespace(&mut self, tablespace: TablespaceId) {
        self.resolved_tablespace = Some(tablespace);
    }

    pub(crate) fn matches_owners(&self, owners: &[OwnerSpecification]) -> ViewOwnerMatch {
        if owners.is_empty() {
            return ViewOwnerMatch::Matches;
        }
        let Some(specification) = self.owner() else {
            return ViewOwnerMatch::Indeterminate;
        };
        let Some(owner) = specification.name() else {
            return ViewOwnerMatch::Indeterminate;
        };
        if owners
            .iter()
            .any(|candidate| candidate.name() == Some(owner))
        {
            ViewOwnerMatch::Matches
        } else if owners.iter().any(|candidate| candidate.name().is_none()) {
            ViewOwnerMatch::Indeterminate
        } else {
            ViewOwnerMatch::DoesNotMatch
        }
    }

    pub(crate) fn from_create_view(dto: &CreateView, _context: &impl ParseContext) -> Self {
        Self::from(dto)
    }

    pub(crate) fn from_create_table_as(dto: &CreateTableAs, _context: &impl ParseContext) -> Self {
        Self::from(dto)
    }

    /// Identity shared by copies of this logical view.
    #[must_use]
    pub const fn id(&self) -> ViewId {
        self.id
    }

    pub(crate) fn updated_materialized(&self, definition: &CreateTableAs) -> Self {
        Self {
            id: self.id,
            resolved_tablespace: self.resolved_tablespace,
            definition: ViewDefinition::MaterializedView(Box::new(definition.clone())),
        }
    }

    pub(crate) fn replacement(
        view: &CreateView,
        previous: &Self,
        _context: &impl ParseContext,
    ) -> Self {
        let mut view = view.clone();
        if let Some(previous) = previous.ordinary_definition() {
            view.retain_relation_state(previous);
        }
        if let Some(owner) = previous.owner() {
            view.change_owner(owner);
        }
        Self {
            id: previous.id,
            resolved_tablespace: previous.resolved_tablespace,
            definition: ViewDefinition::View(Box::new(view)),
        }
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        match &mut self.definition {
            ViewDefinition::View(view) => view.append_privilege(declaration),
            ViewDefinition::MaterializedView(view) => view.append_privilege(declaration),
        }
    }

    pub(crate) fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        match &self.definition {
            ViewDefinition::View(view) => view.creation_location(),
            ViewDefinition::MaterializedView(view) => view.creation_location(),
        }
    }

    pub(crate) fn access_method(&self) -> Option<&str> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => view.access_method(),
        }
    }

    /// Retained query that defines the view.
    #[must_use]
    pub fn query(&self) -> &SelectStatement {
        match &self.definition {
            ViewDefinition::View(view) => view.query(),
            ViewDefinition::MaterializedView(view) => view.query(),
        }
    }

    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(view) => view.walk_column_dependencies(visitor),
            ViewDefinition::MaterializedView(view) => view.walk_column_dependencies(visitor),
        }
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(value) => value.rename_column(rename),
            ViewDefinition::MaterializedView(value) => value.rename_column(rename),
        }
    }

    pub(crate) fn rename_column_with(
        &mut self,
        rename: &ColumnRename,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(view) => view.rename_column_with(rename, visitor),
            ViewDefinition::MaterializedView(view) => view.walk_column_dependencies(visitor),
        }
    }
    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(value) => value.rename_relation(old, new),
            ViewDefinition::MaterializedView(value) => value.rename_relation(old, new),
        }
    }

    /// Ordinary View semantic definition; materialized views have a different definition.
    pub fn ordinary_definition(&self) -> Option<&CreateView> {
        if let ViewDefinition::View(view) = &self.definition {
            Some(view)
        } else {
            None
        }
    }

    pub(crate) fn remove_column_default(&mut self, column: &ColumnName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.remove_column_default(column);
        }
    }

    /// Configured replica identity if this is a materialized view.
    pub fn replica_identity(&self) -> Option<&ReplicaIdentity> {
        self.materialized_definition()
            .map(CreateTableAs::replica_identity)
    }

    /// Retained CREATE definition for a materialized view.
    pub fn materialized_definition(&self) -> Option<&CreateTableAs> {
        if let ViewDefinition::MaterializedView(view) = &self.definition {
            Some(view)
        } else {
            None
        }
    }

    pub(crate) fn with_rule_query(&self, query: &SelectStatement) -> Option<CreateView> {
        if let ViewDefinition::View(view) = &self.definition {
            let mut view = view.as_ref().clone();
            view.replace_rule_query(query);
            Some(view.with_replace(true))
        } else {
            None
        }
    }

    /// Rule links of an ordinary view; materialized views cannot own user rules.
    pub fn rules(&self) -> Option<&RuleReferences> {
        match &self.definition {
            ViewDefinition::View(view) => Some(view.rules()),
            ViewDefinition::MaterializedView(_) => None,
        }
    }
    pub(crate) fn associate_rule(&mut self, identity: &RuleIdentity) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.associate_rule(identity);
        }
    }
    pub(crate) fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.dissociate_rule(identity);
        }
    }

    /// Ownership of the retained view or materialized-view definition.
    pub fn owner(&self) -> Option<&OwnerSpecification> {
        match &self.definition {
            ViewDefinition::View(view) => view.owner(),
            ViewDefinition::MaterializedView(view) => view.owner(),
        }
    }
    /// Replace ownership, preserving all view data.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        match &mut self.definition {
            ViewDefinition::View(view) => view.change_owner(owner),
            ViewDefinition::MaterializedView(view) => view.change_owner(owner),
        }
    }

    /// Trigger references for an ordinary view. Materialized views cannot own triggers.
    pub fn triggers(&self) -> Option<&TriggerReferences> {
        match &self.definition {
            ViewDefinition::View(view) => Some(view.triggers()),
            ViewDefinition::MaterializedView(_) => None,
        }
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.associate_trigger(name);
        }
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.dissociate_trigger(name);
        }
    }

    /// Dependency identities for defaults on this view’s columns.
    pub fn default_identities(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.ordinary_definition()
            .into_iter()
            .flat_map(CreateView::column_defaults)
            .map(|(column, _)| DependencyIdentity::view_column_default(self.id(), column.clone()))
    }

    /// Dependency identities for the result columns of this view.
    pub fn column_dependencies(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.result_columns()
            .column_names()
            .map(|column| DependencyIdentity::ViewColumn(self.id, column.clone()))
    }

    pub(crate) fn result_columns(&self) -> &ResultColumnCollection {
        match &self.definition {
            ViewDefinition::View(view) => view.result_columns(),
            ViewDefinition::MaterializedView(view) => view.result_columns(),
        }
    }

    /// Apply ALTER VIEW. False means the alteration left the view unchanged.
    ///
    /// # Errors
    ///
    /// - `AnalysisError`
    pub fn apply_alter(
        &mut self,
        context: &mut impl ParseContext,
        alter_view: &AlterView,
    ) -> Result<bool, AnalysisError> {
        if !alter_view.can_apply() {
            return Ok(false);
        }
        match &mut self.definition {
            ViewDefinition::View(create_view) => create_view.apply_alter(context, alter_view),
            ViewDefinition::MaterializedView(create_table_as) => {
                create_table_as.apply_alter(alter_view)?;
                if let Some(tablespace) = alter_view
                    .commands()
                    .iter()
                    .rev()
                    .find_map(AlterObjSubCommand::resolved_tablespace)
                {
                    self.set_resolved_tablespace(tablespace);
                }
                Ok(true)
            }
        }
    }

    /// get column definition by column name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<ColumnDefinition> {
        match &self.definition {
            ViewDefinition::View(create_view) => create_view.get_column_def(column_name),
            ViewDefinition::MaterializedView(create_table_as) => {
                create_table_as.get_column_def(column_name)
            }
        }
    }

    /// return true if column exist
    #[must_use]
    pub fn has_column(&self, column_name: &ColumnName) -> bool {
        match &self.definition {
            ViewDefinition::View(create_view) => create_view.has_column(column_name),
            ViewDefinition::MaterializedView(cta) => cta.has_column(column_name),
        }
    }

    /// check view is materialized
    #[must_use]
    pub const fn is_materialized(&self) -> bool {
        matches!(self.definition, ViewDefinition::MaterializedView(_))
    }
}

impl From<&CreateView> for View {
    fn from(value: &CreateView) -> Self {
        Self {
            id: ViewId::allocate(),
            resolved_tablespace: None,
            definition: ViewDefinition::View(Box::new(value.clone())),
        }
    }
}

impl From<&CreateTableAs> for View {
    fn from(value: &CreateTableAs) -> Self {
        Self {
            id: ViewId::allocate(),
            resolved_tablespace: None,
            definition: ViewDefinition::MaterializedView(Box::new(value.clone())),
        }
    }
}
