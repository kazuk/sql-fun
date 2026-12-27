use crate::names::ConstraintName;
use std::borrow::Cow;

use crate::{
    ast::{
        ColumnConstraint as AstColumnConstraint, CreateTableMode,
        TableConstraint as AstTableConstraint,
    },
    context::{GetSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterColumnAttributes, AlterConstraint, AlterTable, AnalysisError, CheckConstraint,
        ColumnCollection, ColumnConstraint, ColumnDefinition, ColumnDrop,
        ColumnNullabilityConstraint, ColumnRename, Constraint, ConstraintNames, ConstraintTarget,
        CreateIndex, CreateSequence, CreateTable, DropTable, ForeignKeyColumnConstraint,
        ForeignKeyConstraint, ForeignTableDefinition, IndexStorageParameter, InheritedDeclarations,
        InsertArbiter, ObjectPrivilegeDeclaration, OperatorIdentity, OwnerSpecification,
        PartitionChange, PartitionStrategy, ReplicaIdentity, RuleIdentity, RuleReferences,
        SemScalarExpr, SequenceId, SourcePathWithSpan, TableExpression, TableId,
        TablePartitionBound, TriggerReferences, TypeReference,
    },
};

/// Installed table state, including subsequent changes to its definition.
#[derive(Debug, Clone)]
pub struct Table(CreateTable);

impl Table {
    /// Changes inherited from foreign parents, which have no ordinary ALTER statement.
    pub fn foreign_alter_sources(&self) -> &[SourcePathWithSpan] {
        self.0.foreign_alter_sources()
    }
    pub(crate) fn record_foreign_alter(&mut self, source: &SourcePathWithSpan) {
        self.0.record_foreign_alter(source);
    }

    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.0.set_origins(origins);
    }

    pub(crate) fn indexed_inline(&self, name: &ConstraintName) -> Option<&ColumnConstraint> {
        self.0.indexed_inline(name)
    }
    pub(crate) fn rename_constraint(
        &mut self,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        self.0.rename_constraint(old, new)
    }
    pub(crate) fn index_inline_constraints(&mut self) {
        self.0.index_inline_constraints()
    }
    pub(crate) fn from_create_table(dto: &CreateTable, _context: &impl ParseContext) -> Self {
        Self(dto.clone())
    }
}

impl GetSourcePathWithSpan for Table {
    fn get_source_path_with_span(&self) -> &SourcePathWithSpan {
        self.0.get_source_path_with_span()
    }
}

impl Table {
    pub(crate) fn access_method(&self) -> Option<&str> {
        self.0.access_method()
    }

    /// Whether this table is partitioned.
    pub const fn is_partitioned(&self) -> bool {
        self.0.is_partitioned()
    }

    /// Whether this table is itself a partition.
    pub const fn is_partition(&self) -> bool {
        self.0.is_partition()
    }

    /// Privileges declared on the table row type.
    pub fn row_type_privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.0.row_type_privilege_declarations()
    }
    pub(crate) fn append_row_type_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.0.append_row_type_privilege(declaration)
    }

    /// Privileges declared on the table.
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.0.privilege_declarations()
    }
    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.0.append_privilege(declaration)
    }
    pub(crate) fn for_alter_analysis(&self, target: &TableName) -> Self {
        Self(self.0.for_alter_analysis(target))
    }
    pub(crate) fn record_added_sequences(&mut self, sequences: &[CreateSequence]) {
        self.0.record_added_sequences(sequences)
    }
    pub(crate) fn has_non_generated_column_after_drop(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.0.has_non_generated_column_after_drop(context, change)
    }
    pub(crate) fn stage_column_removal(&mut self, column: &ColumnName) {
        self.0.stage_column_removal(column)
    }
    pub(crate) const fn declared_columns(&self) -> &ColumnCollection {
        self.0.declared_columns()
    }
    pub(crate) fn find_column(&self, name: &ColumnName, sqlite: bool) -> Option<&ColumnDefinition> {
        self.0.find_column(name, sqlite)
    }
    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        self.0.rename_column_dependencies(rename, owned)
    }
    pub(crate) fn retain_generated_sequences(&mut self, sequences: Vec<CreateSequence>) {
        self.0.retain_generated_sequences(sequences)
    }
    pub(crate) fn staged_generated_sequences(&self) -> impl Iterator<Item = &CreateSequence> {
        self.0.staged_generated_sequences()
    }
    pub(crate) fn generated_sequence_ids(&self) -> impl Iterator<Item = SequenceId> + '_ {
        self.0.generated_sequence_ids()
    }
    pub(crate) fn publish_generated_sequences(&mut self) {
        self.0.publish_generated_sequences()
    }

    /// Whether analyzed declarations and generated sequences permit catalog application.
    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.0.declarations_can_apply()
    }
    pub(crate) fn rename_expressions(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.0.rename_expressions(old, new)
    }

    /// Retained columns in catalog order.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.0.columns()
    }

    /// Retained named table constraints in name order.
    pub fn named_constraints(&self) -> Vec<(&str, &Constraint)> {
        self.0.named_constraints()
    }

    /// Catalog identities owned by this table and eligible for dependency lookup.
    pub fn dependency_identities(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.0.dependency_identities()
    }

    /// Applied ALTER statements in source order, retaining their original bindings and spans.
    pub fn alter_statements(&self) -> &[AlterTable] {
        self.0.alter_statements()
    }
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.0.rename_relation(old, new)
    }

    /// Rule links owned by this relation; resolve against the effective context.
    pub const fn rules(&self) -> &RuleReferences {
        self.0.rules()
    }
    pub(crate) fn associate_rule(&mut self, identity: &RuleIdentity) {
        self.0.associate_rule(identity)
    }
    pub(crate) fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        self.0.dissociate_rule(identity)
    }

    /// Retained ownership; None means no ownership information was supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.0.owner()
    }

    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.0.change_owner(owner)
    }

    /// Fully qualified trigger references associated with this relation.
    pub const fn triggers(&self) -> &TriggerReferences {
        self.0.triggers()
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.0.associate_trigger(name)
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.0.dissociate_trigger(name)
    }

    /// Stable catalog identity.
    pub const fn id(&self) -> TableId {
        self.0.id()
    }
    pub(crate) fn declared_indexes(
        &self,
        name: &FullName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        self.0.declared_indexes(name)
    }

    /// Current table name.
    pub const fn name(&self) -> &TableName {
        self.0.name()
    }

    /// Creation mode of the original statement.
    pub const fn mode(&self) -> &CreateTableMode {
        self.0.mode()
    }

    /// Whether this is a temporary table.
    pub const fn temporary(&self) -> bool {
        self.0.temporary()
    }

    /// Look up a declared column by name.
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.0.get_column_def(column_name)
    }

    /// Look up a column after skipping the specified count.
    pub fn get_column_def_with_skip_count(
        &self,
        column_name: &ColumnName,
        skip_count: usize,
    ) -> Option<&ColumnDefinition> {
        self.0
            .get_column_def_with_skip_count(column_name, skip_count)
    }
    pub(crate) fn function_row_columns(&self) -> ColumnCollection {
        self.0.function_row_columns()
    }

    /// Look up a column by position.
    pub fn get_column_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.0.get_column_at(column_index)
    }
    pub(crate) fn clear_column_default(&mut self, column: &ColumnName) {
        self.0.clear_column_default(column)
    }
    pub(crate) fn dependency_column_names(&self) -> impl Iterator<Item = ColumnName> {
        self.0.dependency_column_names()
    }
    pub(crate) fn column_names(&self) -> Vec<ColumnName> {
        self.0.column_names()
    }

    /// Whether a column exists under this name.
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.0.has_column(column)
    }

    /// Whether `PostgreSQL` row-level security is enabled on this table.
    pub const fn row_security_enabled(&self) -> bool {
        self.0.row_security_enabled()
    }

    /// Retained name of the index selected for clustering.
    pub fn clustered_on(&self) -> Option<&str> {
        self.0.clustered_on()
    }

    /// Whether row-level security applies to the owner when enabled.
    /// This flag remains independent of whether row-level security is enabled.
    pub const fn row_security_forced(&self) -> bool {
        self.0.row_security_forced()
    }

    /// The configured `PostgreSQL` replica identity.
    pub const fn replica_identity(&self) -> &ReplicaIdentity {
        self.0.replica_identity()
    }
    pub(crate) fn rename_owned_index(
        &mut self,
        old: &FullName,
        new: &FullName,
        constraint: Option<&str>,
    ) -> Result<(), AnalysisError> {
        self.0.rename_owned_index(old, new, constraint)
    }
    pub(crate) fn rename_supporting_index(
        &mut self,
        dependent: &DependencyIdentity,
        old: &FullName,
        new: &FullName,
    ) {
        self.0.rename_supporting_index(dependent, old, new)
    }
    pub(crate) fn clear_replica_identity_index(&mut self, index: &FullName) -> bool {
        self.0.clear_replica_identity_index(index)
    }

    /// Stage an analyzed `ALTER TABLE` statement.
    pub(crate) fn stage_alter(&mut self, alter_table: &AlterTable) -> Result<(), AnalysisError> {
        self.0.stage_alter(alter_table)
    }
    pub(crate) fn stage_alter_pass(
        &mut self,
        alter_table: &AlterTable,
        history: Option<&AlterTable>,
    ) -> Result<(), AnalysisError> {
        self.0.stage_alter_pass(alter_table, history)
    }
    pub(crate) fn apply_constraint_change(&mut self, change: &AlterConstraint) {
        self.0.apply_constraint_change(change)
    }
    pub(crate) fn remove_constraint(&mut self, name: &str, target: &ConstraintTarget) {
        self.0.remove_constraint(name, target)
    }
    pub(crate) fn retain_primary_key_not_null_names(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) -> Result<(), AnalysisError> {
        self.0.retain_primary_key_not_null_names(context, identity)
    }
    pub(crate) fn name_explicit_not_null_constraints(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) {
        self.0.name_explicit_not_null_constraints(context, identity)
    }

    /// Whether a table or inline constraint has this SQL-visible name.
    pub fn has_stored_constraint_name(&self, name: &str) -> bool {
        self.0.has_stored_constraint_name(name)
    }
    pub(crate) fn reuses_not_null(&self, constraint: &Constraint) -> bool {
        self.0.reuses_not_null(constraint)
    }
    pub(crate) fn record_declared_constraint(
        &mut self,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        self.0.record_declared_constraint(constraint)
    }

    /// Inspect analyzed table CHECK constraints, including unnamed and rejected definitions.
    pub fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.0.checks()
    }
    pub(crate) fn remove_unnamed_check(&mut self, column: &ColumnName, ordinal: usize) {
        self.0.remove_unnamed_check(column, ordinal)
    }
    pub(crate) fn remove_named_check(&mut self, name: &str) {
        self.0.remove_named_check(name)
    }
    pub(crate) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.0.expressions_mut()
    }
    pub(crate) fn table_check_expressions(&self) -> impl Iterator<Item = (&str, &TableExpression)> {
        self.0.table_check_expressions()
    }

    /// Inspect retained table-level foreign keys, including unnamed declarations.
    ///
    /// Iteration order is unspecified; column order within each key is retained.
    pub fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.0.foreign_keys()
    }
    pub(crate) const fn definition(&self) -> &CreateTable {
        &self.0
    }

    pub(crate) fn rename_exclusion_operator(
        &mut self,
        owner: &str,
        old: &OperatorIdentity,
        new: &OperatorIdentity,
    ) {
        self.0.rename_exclusion_operator(owner, old, new);
    }

    pub(crate) fn catalog_constraint(&self, identity: &str) -> Option<&Constraint> {
        self.0.catalog_constraint(identity)
    }
    pub(crate) fn catalog_foreign_keys(
        &self,
    ) -> impl Iterator<Item = (&str, &ForeignKeyConstraint)> {
        self.0.catalog_foreign_keys()
    }
    pub(crate) fn bind_pending_sqlite_foreign_key(
        &mut self,
        identity: &str,
        parent: &FullName,
        id: TableId,
    ) -> bool {
        self.0.bind_pending_sqlite_foreign_key(identity, parent, id)
    }

    pub(crate) fn bind_pending_sqlite_inline_foreign_key(
        &mut self,
        name: Option<&str>,
        slot: Option<usize>,
        parent: &FullName,
        id: TableId,
    ) -> bool {
        self.0
            .bind_pending_sqlite_inline_foreign_key(name, slot, parent, id)
    }

    pub(crate) fn remove_catalog_foreign_key(&mut self, identity: &str) -> bool {
        self.0.remove_catalog_foreign_key(identity)
    }
    pub(crate) fn catalog_inline_foreign_keys(
        &self,
    ) -> impl Iterator<Item = &ForeignKeyColumnConstraint> {
        self.0.catalog_inline_foreign_keys()
    }
    pub(crate) fn remove_catalog_inline_foreign_key(
        &mut self,
        name: Option<&str>,
        slot: Option<usize>,
    ) -> bool {
        self.0.remove_catalog_inline_foreign_key(name, slot)
    }
    pub(crate) fn record_cascade_source(&mut self, source: &AlterTable) {
        self.0.record_cascade_source(source)
    }
    pub(crate) fn stored_constraint_names(&self) -> impl Iterator<Item = &str> {
        self.0.stored_constraint_names()
    }
    pub(crate) fn named_inline_constraints(
        &self,
        name: &str,
    ) -> impl Iterator<Item = &ColumnConstraint> {
        self.0.named_inline_constraints(name)
    }

    /// Look up an explicitly named table constraint.
    pub fn constraint(&self, name: &str) -> Option<&Constraint> {
        self.0.constraint(name)
    }
    pub(crate) fn infer_insert_arbiters(
        &self,
        destination: &TableName,
        columns: &[ColumnName],
    ) -> Vec<InsertArbiter> {
        self.0.infer_insert_arbiters(destination, columns)
    }

    /// Column names in primary key order.
    pub fn primary_key_columns(&self) -> Vec<&ColumnName> {
        self.0.primary_key_columns()
    }
    pub(crate) fn push_drop_statement(&mut self, drop_table: &DropTable) {
        self.0.push_drop_statement(drop_table)
    }
    pub(crate) fn resolve_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        explicit: Option<&[ColumnName]>,
    ) -> Result<(Vec<ColumnName>, bool), AnalysisError> {
        self.0
            .resolve_reference_columns(context, requested, explicit)
    }
    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
    ) -> Result<(), AnalysisError> {
        self.0.collect_drop_dependencies(context, change, owner)
    }
    pub(crate) fn partition_expressions(&self) -> impl Iterator<Item = &TableExpression> {
        self.0.partition_expressions()
    }

    /// Parent identities, including foreign parents, in declaration order.
    pub fn parents(&self) -> &[DependencyIdentity] {
        self.0.parents()
    }

    /// Bound partition keys in declaration order.
    pub fn partition_keys(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.0.partition_keys()
    }

    /// Explicit collation and operator class for each partition key.
    pub fn partition_key_modifiers(
        &self,
    ) -> impl Iterator<Item = (Option<&FullName>, Option<&FullName>)> {
        self.0.partition_key_modifiers()
    }
    pub(crate) fn partition_modifier_dependencies(&self) -> Vec<DependencyIdentity> {
        self.0.partition_modifier_dependencies()
    }

    /// Inspect the supplied bound without comparing or folding expression values.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        self.0.partition_bound()
    }

    /// Analyzed bound expressions in LIST order or lower then upper RANGE order.
    pub fn partition_bound_expressions(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.0.partition_bound_expressions()
    }

    /// Explicit transaction-end action, if supplied.
    pub fn on_commit_action(&self) -> Option<&'static str> {
        self.0.on_commit_action()
    }

    /// Explicit UNLOGGED persistence.
    pub fn is_unlogged(&self) -> bool {
        self.0.is_unlogged()
    }

    /// Explicit tablespace, if supplied.
    pub fn tablespace(&self) -> Option<&str> {
        self.0.tablespace()
    }

    /// Storage parameters in declaration order.
    pub fn storage_parameters(&self) -> &[IndexStorageParameter] {
        self.0.storage_parameters()
    }

    /// Partitioning strategy of this table, independent of its parent.
    pub fn partition_strategy(&self) -> Option<&str> {
        self.0.partition_strategy()
    }

    /// Composite type supplied by OF.
    pub fn of_type(&self) -> Option<&TypeReference> {
        self.0.of_type()
    }
    pub(crate) fn attach_foreign_keys(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        self.0.attach_foreign_keys(&parent.0)
    }
    pub(crate) fn rebind_partition_expression(
        &self,
        expr: &mut SemScalarExpr,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.0.rebind_partition_expression(expr, context)
    }

    /// Column metadata including the current partition ancestors' NOT NULL constraints.
    pub fn effective_columns<'a>(
        &'a self,
        context: &impl ParseContext,
    ) -> Cow<'a, ColumnCollection> {
        self.0.effective_columns(context)
    }

    /// Local constraints and inherited declarations bound to this table.
    /// Incompatible same-name checks remain visible as rejected constraints.
    pub fn effective_constraints(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<Constraint>, AnalysisError> {
        self.0.effective_constraints(context)
    }
    pub(crate) fn partition_check_conflict(
        &self,
        context: &impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        self.0.partition_check_conflict(context)
    }
    pub(crate) fn retain_detach_check(
        &mut self,
        parent: &Self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.0.retain_detach_check(&parent.0, context)
    }
    pub(crate) fn materialize_partition_constraints(
        &mut self,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.0.materialize_partition_constraints(context)
    }

    /// Direct partition parent, excluding ordinary inheritance.
    pub fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.0.partition_parent()
    }
    pub(crate) fn apply_partition(&mut self, change: &PartitionChange) {
        self.0.apply_partition(change)
    }
}

impl Table {
    pub(crate) fn apply_column_change(&mut self, change: &AlterColumnAttributes) {
        change.apply(&mut self.0)
    }
    pub(crate) fn foreign_detach_check(
        &self,
        child: &ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        child.detach_check_for_foreign(&self.0, context)
    }
    pub(crate) fn partition_strategy_kind(&self) -> Option<PartitionStrategy> {
        self.0.partition_strategy_kind()
    }
    pub(crate) fn partition_constraints(&self) -> impl Iterator<Item = &Constraint> {
        self.0.partition_constraints()
    }
    pub(crate) fn validate_parent(
        &self,
        id: &DependencyIdentity,
        attach: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        self.0.validate_parent(id, attach, context)
    }
    pub(crate) fn validate_attachment(
        &self,
        parent: &Self,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        self.0.validate_attachment(parent, context)
    }
    pub(crate) fn has_default_partition(&self, context: &impl ParseContext) -> bool {
        self.0.has_default_partition(context)
    }
    pub(crate) fn partition_trigger_conflict(
        &self,
        name: &FullName,
        context: &impl ParseContext,
    ) -> bool {
        self.0.partition_trigger_conflict(name, context)
    }
    pub(crate) fn inheritable_not_null(
        &self,
        name: &ColumnName,
    ) -> Option<ColumnNullabilityConstraint> {
        self.0.inheritable_not_null(name)
    }
    pub(crate) fn matching_temporal_key(
        &self,
        columns: &[ColumnName],
        primary_only: bool,
    ) -> Option<&str> {
        self.0.matching_temporal_key(columns, primary_only)
    }
    pub(crate) fn retained_primary_key_identity(&self) -> Option<&str> {
        self.0.retained_primary_key_identity()
    }
    pub(crate) fn reserve_constraint_names(&self, names: &mut ConstraintNames) {
        self.0.reserve_constraint_names(names)
    }
    pub(crate) fn append_declared_column(&mut self, column: &ColumnDefinition) {
        self.0.append_declared_column(column)
    }
    pub(crate) fn named_not_null(
        &self,
        column: &ColumnName,
    ) -> Option<&ColumnNullabilityConstraint> {
        self.0.named_not_null(column)
    }
    pub(crate) fn permits_generated_sequence_creation(
        &self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        self.0.permits_generated_sequence_creation(context, indexes)
    }
    pub(crate) fn has_constraint_name(&self, name: &str) -> bool {
        self.0.has_constraint_name(name)
    }
    pub(crate) fn validate_added_not_null(
        &self,
        context: &mut impl ParseContext,
        target: &TableName,
        value: &ColumnNullabilityConstraint,
    ) -> Result<bool, AnalysisError> {
        self.0.validate_added_not_null(context, target, value)
    }
    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        target: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        self.0.check_reference_columns(context, target, columns)
    }
    pub(crate) fn declared_foreign_key(
        &self,
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
    ) -> Result<Option<Constraint>, AnalysisError> {
        Constraint::from_ast_declared_foreign_key(ast, context, &self.0)
    }
    pub(crate) fn column_foreign_key(
        &self,
        ast: &AstColumnConstraint,
        context: &mut impl ParseContext,
        name: &str,
        keys: &[ColumnName],
    ) -> Result<Option<Constraint>, AnalysisError> {
        Constraint::from_ast_column_foreign_key(ast, context, &self.0, name, keys)
    }
}
