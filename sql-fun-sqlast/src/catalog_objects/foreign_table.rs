use std::borrow::Cow;

use crate::{
    ast::FdwOption,
    catalog_objects::Table,
    context::{ForeignServerId, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AnalysisError, CheckConstraint, ColumnAttributeAction,
        ColumnCollection, ColumnConstraint, ColumnDefinition, ColumnRename, CreateSequence,
        DestinationRow, ForeignAction, ForeignActionStep, ForeignActions, ForeignAlterProblem,
        ForeignChecks, ForeignColumnOptions, ForeignOptionChange, ForeignTableDefinition,
        ForeignTableId, GeneratedColumnConstraint, InheritanceRow, InheritedDeclarations,
        MissingForeignServer, OwnerSpecification, PartitionChange, Relation, ScalarAnalysisContext,
        SemanticVisitor, SourcePathWithSpan, TablePartitionBound, TriggerReferences, TypeStorage,
        bind_foreign_expressions,
    },
};

/// An installed foreign table.
#[derive(Debug, Clone)]
pub struct ForeignTable {
    id: ForeignTableId,
    name: FullName,
    server: Result<ForeignServerId, MissingForeignServer>,
    columns: ColumnCollection,
    parents: Vec<DependencyIdentity>,
    inherited: InheritedDeclarations,
    like_sources: Vec<DependencyIdentity>,
    sequences: Vec<CreateSequence>,
    checks: ForeignChecks,
    options: Vec<FdwOption>,
    owner: Option<OwnerSpecification>,
    storage: Vec<(ColumnName, TypeStorage)>,
    partition: Option<Box<Relation>>,
    column_options: ForeignColumnOptions,
    check_positions: std::collections::HashMap<ConstraintName, usize>,
    inherited_alter_sources: Vec<SourcePathWithSpan>,
    triggers: TriggerReferences,
}

impl ForeignTable {
    pub(crate) fn option_position(&self, column: Option<&ColumnName>, name: &str) -> Option<usize> {
        let options = if let Some(column) = column {
            self.column_options.for_column(column)
        } else {
            &self.options
        };
        options.iter().position(|value| value.name() == name)
    }

    /// Analyzes an unpublished copy; discard it on failure or rejection.
    pub(crate) fn bind_for_alter_analysis<C: ParseContext>(
        &mut self,
        context: &mut C,
        rename: Option<&ColumnRename>,
        report: &mut impl FnMut(&mut C, ForeignAlterProblem) -> Result<(), AnalysisError>,
    ) -> Result<(), AnalysisError> {
        bind_foreign_expressions(
            self.id,
            &self.name,
            &mut self.columns,
            &mut self.checks,
            context,
            rename,
            report,
        )?;
        self.refresh_check_positions();
        Ok(())
    }

    /// Mutates an unpublished copy; discard it if applying a step fails.
    pub(crate) fn apply_actions(
        &mut self,
        actions: &ForeignActions,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        actions.visit_steps(|step| self.apply_step(step, context))?;
        actions.visit_excluded_columns(|name| {
            if !self.exclude_required_children(name) {
                return AnalysisError::raise_unexpected_none("bound foreign column");
            }
            Ok(())
        })?;
        let mut row = DestinationRow::for_catalog(
            self.id,
            &self.name,
            &self.columns,
            actions.column_rename(),
        );
        self.checks.rebind(&mut row)?;
        self.columns.walk_expressions(&mut row)?;
        self.refresh_check_positions();
        Ok(())
    }

    fn apply_step(
        &mut self,
        step: ForeignActionStep<'_>,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        match step {
            ForeignActionStep::Declare(declaration, options) => {
                self.apply_column_declaration(declaration, options)
            }
            ForeignActionStep::Apply(action) => self.apply_action(action, context),
        }
    }

    pub(crate) fn apply_action(
        &mut self,
        action: &ForeignAction,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        match action {
            ForeignAction::Attach(parent) => self.attach_parent(parent),
            ForeignAction::Detach(parent) => self.apply_detach(parent, context)?,
            ForeignAction::Check(check) => self.add_check(check),
            ForeignAction::Validate(name) => self.apply_validate(name)?,
            ForeignAction::DropCheck(name) => self.apply_drop_check(name)?,
            ForeignAction::Owner(owner) => self.set_owner(owner),
            ForeignAction::Add(_, column, _, checks) => self.finish_column(column, checks)?,
            ForeignAction::Drop(names, _) => self.remove_columns(names)?,
            ForeignAction::Move(_, destination) => {
                self.rebind_name(destination.clone());
            }
            ForeignAction::Rename(rename) => self.rename_column(rename),
            ForeignAction::Type(change) => self
                .required_column(change.column())?
                .apply_type_change(change),
            ForeignAction::Default(name, value) => self
                .required_column(name)?
                .replace_default(value.as_deref().cloned()),
            ForeignAction::Setting(change) => self.apply_column_setting(change)?,
            ForeignAction::Storage(name, storage) => self.set_column_storage(name, *storage),
            ForeignAction::Generation(name, generation) => {
                self.apply_generation(name, generation)?
            }
            ForeignAction::Enforcement(name, enforced) => {
                self.apply_enforcement(name, *enforced)?
            }
            ForeignAction::Nullability(name, required, _) => {
                self.apply_nullability(name, *required)?;
            }
            ForeignAction::Options(changes) => self.apply_option_changes(changes),
            ForeignAction::Activation(_)
            | ForeignAction::SkipConstraint(_)
            | ForeignAction::Skip(_) => {}
        }
        Ok(())
    }

    fn apply_detach(
        &mut self,
        parent: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.detach_parent(parent, context).is_none() {
            return AnalysisError::raise_unexpected_none("bound foreign parent");
        }
        Ok(())
    }

    fn add_check(&mut self, check: &CheckConstraint) {
        self.checks.push_resolved(check.clone());
        self.refresh_check_positions();
    }

    fn apply_validate(&mut self, name: &str) -> Result<(), AnalysisError> {
        let Some(check) = self.checks.named_mut(name) else {
            return AnalysisError::raise_unexpected_none("bound foreign check");
        };
        check.set_validated(true);
        Ok(())
    }

    fn apply_drop_check(&mut self, name: &str) -> Result<(), AnalysisError> {
        if !self.checks.remove_named(name) {
            return AnalysisError::raise_unexpected_none("bound foreign check");
        }
        self.refresh_check_positions();
        Ok(())
    }

    fn apply_enforcement(&mut self, name: &str, enforced: bool) -> Result<(), AnalysisError> {
        let Some(check) = self.checks.named_mut(name) else {
            return AnalysisError::raise_unexpected_none("bound foreign check");
        };
        check.set_enforcement(enforced);
        Ok(())
    }

    fn apply_option_changes(&mut self, changes: &[ForeignOptionChange]) {
        for change in changes {
            self.apply_option_change(change);
        }
    }

    pub(crate) fn exclude_required_children(&mut self, name: &ColumnName) -> bool {
        let Some(column) = self.columns.get_column_mut(name) else {
            return false;
        };
        column.exclude_required_children();
        true
    }

    pub(crate) fn has_named_check(&self, name: &str) -> bool {
        self.checks().iter().any(|check| check.name() == name)
    }

    pub(crate) fn add_analyzed_check(
        &mut self,
        check: CheckConstraint,
        context: &mut impl ParseContext,
    ) -> Result<CheckConstraint, AnalysisError> {
        let check = self.checks.add_analyzed(check, context)?;
        self.refresh_check_positions();
        Ok(check)
    }

    fn apply_column_declaration(
        &mut self,
        declaration: &ColumnDefinition,
        options: &[FdwOption],
    ) -> Result<(), AnalysisError> {
        let Some(name) = declaration.name() else {
            return AnalysisError::raise_unexpected_none("declared foreign column name");
        };
        self.declare_column(name, declaration, options);
        Ok(())
    }

    pub(crate) fn finish_column(
        &mut self,
        column: &ColumnDefinition,
        checks: &[CheckConstraint],
    ) -> Result<(), AnalysisError> {
        let Some(name) = column.name() else {
            return AnalysisError::raise_unexpected_none("resolved foreign column name");
        };
        *self.required_column(name)? = column.clone();
        self.checks.extend_resolved(checks);
        self.refresh_check_positions();
        Ok(())
    }

    pub(crate) fn attach_parent(&mut self, parent: &DependencyIdentity) {
        self.parents.push(parent.clone());
    }

    pub(crate) fn set_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    pub(crate) fn detach_parent(
        &mut self,
        parent: &DependencyIdentity,
        context: &impl ParseContext,
    ) -> Option<DependencyIdentity> {
        let index = self.parents.iter().position(|item| item == parent)?;
        let removed = self.parents.remove(index);
        self.inherited.retain_sources(&self.parents, context);
        Some(removed)
    }

    fn apply_column_setting(&mut self, change: &AlterObjSubCommand) -> Result<(), AnalysisError> {
        let AlterObjSubCommand::ColumnAttributes(change) = change else {
            return AnalysisError::raise_unexpected_input("foreign column attributes");
        };
        let target = TableName::from(self.name.clone());
        change
            .action()
            .apply(&target, self.required_column(change.column())?);
        Ok(())
    }

    fn apply_generation(
        &mut self,
        name: &ColumnName,
        generation: &GeneratedColumnConstraint,
    ) -> Result<(), AnalysisError> {
        let column = self.required_column(name)?;
        column.drop_generation_expression();
        column.push_constraint(ColumnConstraint::generated(generation.clone()));
        Ok(())
    }

    fn apply_nullability(
        &mut self,
        name: &ColumnName,
        required: bool,
    ) -> Result<(), AnalysisError> {
        let target = TableName::from(self.name.clone());
        let column = self.required_column(name)?;
        ColumnAttributeAction::not_null(required).apply(&target, column);
        Ok(())
    }

    fn required_column(
        &mut self,
        name: &ColumnName,
    ) -> Result<&mut ColumnDefinition, AnalysisError> {
        self.columns
            .get_column_mut(name)
            .ok_or_else(|| AnalysisError::unexpected_input_error("bound foreign column"))
    }
    pub(crate) fn rebind_name(&mut self, destination: FullName) -> FullName {
        let old = std::mem::replace(&mut self.name, destination);
        self.columns.rename_relation(
            &TableName::from(old.clone()),
            &TableName::from(self.name.clone()),
        );
        old
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) {
        self.columns.rename_column(rename);
        self.inherited.rename(rename);
        self.column_options.rename(rename);
        for (name, _) in &mut self.storage {
            if name == rename.requested() {
                *name = rename.destination().clone();
            }
        }
    }

    pub(crate) fn remove_columns(&mut self, names: &[ColumnName]) -> Result<(), AnalysisError> {
        self.checks.remove_referencing(self.id, names)?;
        for name in names {
            self.columns.remove_column(name);
            self.inherited.remove(name);
        }
        self.column_options.remove(names);
        self.storage.retain(|(name, _)| !names.contains(name));
        self.refresh_check_positions();
        Ok(())
    }

    pub(crate) fn declare_column(
        &mut self,
        name: &ColumnName,
        declaration: &ColumnDefinition,
        options: &[FdwOption],
    ) {
        self.columns.push(declaration);
        self.column_options.record(name, options);
    }

    /// Source locations of parent alterations that changed this foreign table.
    pub fn inherited_alter_sources(&self) -> &[SourcePathWithSpan] {
        &self.inherited_alter_sources
    }
    pub(crate) fn record_inherited_alter(&mut self, source: &SourcePathWithSpan) {
        source.append_distinct(&mut self.inherited_alter_sources);
    }

    pub(crate) const fn origins(&self) -> &InheritedDeclarations {
        &self.inherited
    }
    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.inherited.clone_from(origins);
    }
    pub(crate) fn from_foreign_table_definition(
        dto: &ForeignTableDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: dto.id(),
            name: dto.name().clone(),
            server: dto.server_binding().clone(),
            columns: dto.columns().clone(),
            parents: dto.parents().to_vec(),
            inherited: dto.origins().clone(),
            like_sources: dto.like_sources().to_vec(),
            sequences: dto.generated_sequences().to_vec(),
            checks: dto.resolved_checks().clone(),
            options: dto.options().to_vec(),
            owner: None,
            storage: Vec::new(),
            partition: dto.relation().cloned().map(Box::new),
            column_options: dto.column_options_state().clone(),
            check_positions: Self::check_positions(dto.checks()),
            inherited_alter_sources: Vec::new(),
            triggers: TriggerReferences::default(),
        }
    }

    // Keep the index aligned when checks are added, removed, or materialized.
    fn refresh_check_positions(&mut self) {
        self.check_positions = Self::check_positions(self.checks());
    }

    fn check_positions(
        checks: &[CheckConstraint],
    ) -> std::collections::HashMap<ConstraintName, usize> {
        checks
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.name().is_empty())
            .map(|(i, c)| (ConstraintName::from(c.name()), i))
            .collect()
    }
    pub(crate) fn check(&self, name: &ConstraintName) -> Option<&CheckConstraint> {
        self.checks.get(*self.check_positions.get(name)?)
    }
    pub(crate) fn rename_check(
        &mut self,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        let Some(position) = self.check_positions.remove(old) else {
            return AnalysisError::raise_unexpected_none("inherited foreign check");
        };
        let old_name = self.checks.rename_at(position, new);
        self.inherited.rename_check(&old_name, new);
        self.check_positions.insert(new.clone(), position);
        Ok(())
    }
    pub(crate) fn detach_check_for_foreign(
        &self,
        parent: &Table,
        context: &mut impl ParseContext,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        let target = TableName::from(self.name().clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns().check_scope_columns()),
            &target,
            None,
        );
        parent.detach_check(
            self.partition_bound(),
            &scope,
            None,
            self.name(),
            context,
            |name| self.checks().iter().any(|check| check.name() == name),
        )
    }

    pub(crate) fn validate_attachment(
        &self,
        parent: &Table,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.partition_parent().is_some()
            || !self.parents().is_empty()
            || !context
                .inheritance_children(&DependencyIdentity::ForeignTable(self.id()))
                .is_empty()
        {
            return Ok(Some("invalid partition attachment".into()));
        }
        if parent.has_foreign_keys() {
            return Ok(Some(
                "foreign key constraints are not supported on foreign tables".into(),
            ));
        }
        if parent.temporary() {
            return Ok(Some("incompatible partition persistence".into()));
        }
        if context
            .indexes_for_table_id(parent.id())
            .into_iter()
            .any(|index| index.is_unique())
        {
            return Ok(Some(
                "cannot attach foreign table to partitioned table with unique indexes".into(),
            ));
        }
        if self
            .columns()
            .has_columns_absent_from(parent.declared_columns())
        {
            return Ok(Some("partition has additional columns".into()));
        }
        InheritanceRow::for_foreign(self.name(), self.columns(), self.checks())
            .validate_foreign(
                self.id(),
                &DependencyIdentity::Table(parent.id()),
                true,
                context,
            )
            .map(|p| p.map(|e| e.to_string()))
    }
    /// Direct partition parent, distinct from INHERITS parents.
    pub fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.partition.as_ref()?.parent_ids().first()
    }
    /// Bound analyzed against the parent partition keys.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        self.partition.as_ref()?.partition_bound()
    }
    pub(crate) fn apply_partition(
        &mut self,
        change: &PartitionChange,
        parent: &Table,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if change.concurrent()
            && let Some(mut check) = parent.foreign_detach_check(self, context)?
        {
            let mut row = DestinationRow::new(self.id, &self.name, &self.columns, None);
            check.walk(&mut row)?;
            self.checks.push_resolved(check);
        }
        self.partition = change.membership();
        self.refresh_check_positions();
        Ok(())
    }
    /// Explicitly assigned owner.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    /// Explicit storage strategy for a column, absent for the type default.
    pub fn column_storage(&self, name: &ColumnName) -> Option<TypeStorage> {
        self.storage
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| *value)
    }
    pub(crate) fn set_column_storage(&mut self, name: &ColumnName, storage: Option<TypeStorage>) {
        self.storage.retain(|(key, _)| key != name);
        if let Some(storage) = storage {
            self.storage.push((name.clone(), storage));
        }
    }
    /// Directly associated triggers.
    pub const fn triggers(&self) -> &TriggerReferences {
        &self.triggers
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.triggers.associate(name)
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.triggers.dissociate(name)
    }
    /// Logical relation identity.
    pub const fn id(&self) -> ForeignTableId {
        self.id
    }
    /// Qualified catalog key.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// Server creation resolved during analysis.
    ///
    /// # Errors
    /// Returns the requested server name if lookup failed.
    pub const fn server(&self) -> Result<ForeignServerId, &MissingForeignServer> {
        self.server.as_ref().copied()
    }
    /// Ordered output columns.
    pub const fn columns(&self) -> &ColumnCollection {
        &self.columns
    }
    /// Sources in LIKE clause order, independent of removal dependencies.
    pub fn like_sources(&self) -> &[DependencyIdentity] {
        &self.like_sources
    }
    pub(crate) fn sequences(&self) -> &[CreateSequence] {
        &self.sequences
    }
    /// Inheritance dependencies.
    pub fn parents(&self) -> &[DependencyIdentity] {
        &self.parents
    }
    /// Constraints evaluated against the complete foreign row.
    pub fn checks(&self) -> &[CheckConstraint] {
        self.checks.as_slice()
    }
    /// Foreign server options declared for this relation.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
    #[cfg(test)]
    pub(crate) fn column_option_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.column_options.names()
    }
    /// Options for one column, empty when no options are declared.
    pub fn column_options(&self, name: &ColumnName) -> &[FdwOption] {
        self.column_options.for_column(name)
    }
    pub(crate) fn apply_option_change(&mut self, change: &ForeignOptionChange) {
        let column = match change {
            ForeignOptionChange::Add(column, _)
            | ForeignOptionChange::Set(column, ..)
            | ForeignOptionChange::Drop(column, ..) => column,
        };
        let options = if let Some(column) = column {
            self.column_options.get_or_insert(column)
        } else {
            &mut self.options
        };
        match change {
            ForeignOptionChange::Add(_, value) => options.push(value.clone()),
            ForeignOptionChange::Set(_, value, position) => options[*position] = value.clone(),
            ForeignOptionChange::Drop(_, _, position) => {
                options.remove(*position);
            }
        }
        if let Some(column) = column {
            self.column_options.remove_empty(column);
        }
    }
    pub(crate) fn visit_references(
        &self,
        v: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        self.columns.visit_references(v)?;
        if let Some(partition) = &self.partition {
            for value in partition.bound_values() {
                value.visit(v)?;
            }
        }
        for check in self.checks() {
            check.expression().visit(v)?;
        }
        Ok(())
    }
}
