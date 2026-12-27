use crate::names::ConstraintName;
use std::{borrow::Cow, collections::HashMap};

use crate::{
    ast::{
        ColumnConstraint as AstColumnConstraint, CreateTableMode, Dialect,
        TableConstraint as AstTableConstraint,
    },
    catalog_objects::{Index, TablespaceId},
    context::{GetSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterColumnAttributes, AlterConstraint, AlterObjSubCommand, AlterTable, AnalysisError,
        AnalysisProblem, CheckConstraint, ChildRow, ColumnAttributeAction, ColumnCollection,
        ColumnConstraint, ColumnConstraintTrait, ColumnDefinition, ColumnDrop, ColumnDropOutcome,
        ColumnNullabilityConstraint, ColumnRename, Constraint, ConstraintAction,
        ConstraintChangeOutcome, ConstraintNames, ConstraintTarget, CreateIndex, CreateSequence,
        CreateTable, DefaultColumnConstraint, DistinctExpr, DropTable, ForeignKeyColumnConstraint,
        ForeignKeyConstraint, ForeignTableDefinition, GeneratedSequence, IndexStorageChange,
        IndexStorageParameter, InheritanceChange, InheritanceRow, InheritedDeclarations,
        InsertArbiter, ObjectPrivilegeDeclaration, OperatorIdentity, OwnerSpecification,
        PartitionChange, PartitionChild, PartitionRow, PartitionStrategy, RangeComponent, Relation,
        RelationRenamer, ReplicaIdentity, RuleIdentity, RuleReferences, ScalarAnalysisContext,
        SemScalarExpr, SequenceId, SourcePathWithSpan, SystemColumnRef, TableDeclaration,
        TableExpression, TableId, TablePartitionBound, TablespaceReference, TriggerGranularity,
        TriggerIdentity, TriggerReferences, TypeReference, TypedTableChange, inline_checks,
        problem::AlterColumnProblem,
    },
};

#[derive(Debug, Clone)]
struct TableGeneratedSequences(Vec<GeneratedSequence>);

impl TableGeneratedSequences {
    fn as_slice(&self) -> &[GeneratedSequence] {
        &self.0
    }

    fn record_added(&mut self, sequences: &[CreateSequence]) {
        self.0.extend(
            sequences
                .iter()
                .map(|sequence| GeneratedSequence::published(sequence.id())),
        );
    }

    fn retain_staged(&mut self, sequences: Vec<CreateSequence>) {
        self.0 = sequences
            .into_iter()
            .map(GeneratedSequence::staged)
            .collect();
    }

    fn staged(&self) -> impl Iterator<Item = &CreateSequence> {
        self.0
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
    }

    fn ids(&self) -> impl Iterator<Item = SequenceId> + '_ {
        self.0.iter().map(GeneratedSequence::id)
    }

    fn publish(&mut self) {
        for sequence in &mut self.0 {
            sequence.publish();
        }
    }
}

#[derive(Debug, Clone)]
struct TableConstraints(HashMap<ConstraintName, Constraint>);

impl TableConstraints {
    const fn as_map(&self) -> &HashMap<ConstraintName, Constraint> {
        &self.0
    }

    fn get(&self, name: &str) -> Option<&Constraint> {
        self.0.get(name)
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Constraint> {
        self.0.get_mut(name)
    }

    fn remove(&mut self, name: &str) -> Option<Constraint> {
        self.0.remove(name)
    }

    fn insert(&mut self, name: ConstraintName, constraint: Constraint) {
        self.0.insert(name, constraint);
    }

    fn name_explicit_not_null_constraints(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
        columns: &mut ColumnCollection,
    ) -> bool {
        ConstraintNames::name_explicit_not_null_constraints(context, identity, columns, &mut self.0)
    }

    fn has_stored_name(&self, columns: &ColumnCollection, name: &str) -> bool {
        ConstraintNames::has_stored_name(columns, &self.0, name)
    }

    fn named_not_null<'a>(
        &'a self,
        columns: &'a ColumnCollection,
        column: &ColumnName,
    ) -> Option<&'a ColumnNullabilityConstraint> {
        ConstraintNames::named_not_null(columns, &self.0, column)
    }

    fn record_declaration(&mut self, constraint: &Constraint) -> Result<(), AnalysisError> {
        Constraint::record_declaration(&mut self.0, constraint)
    }

    fn attach_foreign_keys(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        for key in parent.foreign_keys() {
            if !self.foreign_keys().any(|other| {
                other.target_table_id() == key.target_table_id()
                    && other.target_columns() == key.target_columns()
                    && other.source_columns() == key.source_columns()
                    && other.delete_action() == key.delete_action()
                    && other.update_action() == key.update_action()
                    && other.delete_columns() == key.delete_columns()
                    && other.match_type() == key.match_type()
                    && other.deferrability() == key.deferrability()
            }) {
                self.record_declaration(&Constraint::foreign(key))?;
            }
        }
        Ok(())
    }

    fn inline_keys_for<'a>(&'a self, key: &'a ColumnName) -> impl Iterator<Item = &'a Constraint> {
        self.0.values().filter(move |other| {
            other.is_inline_key() && other.unique_key_columns().first() == Some(key)
        })
    }

    fn insert_arbiters(
        &self,
        destination: &TableName,
        columns: &[ColumnName],
    ) -> Vec<InsertArbiter> {
        self.0
            .values()
            .filter(|constraint| {
                constraint.matches_unique_columns(columns)
                    && !(constraint.is_inline_key() && constraint.name().is_empty())
            })
            .map(|constraint| InsertArbiter::table_constraint(destination, constraint))
            .collect()
    }

    fn remove_explicit_not_null(&mut self, column: &ColumnName) {
        self.0.retain(|_, constraint| !matches!(constraint, Constraint::NotNull(value, true) if value.column_name() == column));
    }

    fn validate_explicit_not_null(&mut self, column: &ColumnName) -> bool {
        let Some(value) = self.0.values_mut().find_map(|constraint| match constraint {
            Constraint::NotNull(value, true) if value.column_name() == column => Some(value),
            _ => None,
        }) else {
            return false;
        };
        value.mark_validated();
        true
    }

    fn explicit_not_null(&self, column: &ColumnName) -> Option<&ColumnNullabilityConstraint> {
        self.0.values().find_map(|constraint| match constraint {
            Constraint::NotNull(value, true) if value.column_name() == column => Some(value),
            _ => None,
        })
    }

    fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for constraint in self.0.values_mut() {
            constraint.rename_column(rename, owned)?;
        }
        Ok(())
    }

    fn declarations_can_apply(&self) -> bool {
        self.0.values().all(|constraint| {
            if let Constraint::Foreign(key) = constraint {
                key.can_publish_to_postgres_catalog()
            } else {
                constraint.declaration_validation_passed()
            }
        })
    }

    fn rename_expressions(
        &mut self,
        old: &TableName,
        new: &TableName,
        visitor: &mut RelationRenamer<'_>,
    ) -> Result<(), AnalysisError> {
        for constraint in self.0.values_mut() {
            if let Constraint::Exclusion(value) = constraint {
                value.rename_relation(old, new)?;
            }
            constraint.walk_check(visitor)?;
        }
        Ok(())
    }

    fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for constraint in self.0.values_mut() {
            constraint.rename_relation(old, new);
        }
    }

    fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.0.values().filter_map(Constraint::as_check)
    }

    fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.0
            .values_mut()
            .filter_map(Constraint::retained_check_mut)
    }

    fn check_expressions(&self) -> impl Iterator<Item = (&str, &TableExpression)> {
        self.0.iter().filter_map(|(name, constraint)| {
            let check = constraint.as_check().filter(|check| check.can_apply())?;
            Some((name.as_str(), check.retained_expression()))
        })
    }

    fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.0.values().filter_map(Constraint::as_foreign_key)
    }

    fn catalog_foreign_keys(&self) -> impl Iterator<Item = (&str, &ForeignKeyConstraint)> {
        self.0.iter().filter_map(|(identity, constraint)| {
            Some((identity.as_str(), constraint.as_foreign_key()?))
        })
    }

    fn stored_names(&self) -> impl Iterator<Item = &str> {
        self.0
            .values()
            .map(Constraint::name)
            .filter(|name| !name.is_empty())
    }

    fn named(&self) -> Vec<(&str, &Constraint)> {
        self.sorted()
            .into_iter()
            .filter(|(_, constraint)| !constraint.name().is_empty())
            .collect()
    }

    fn dependency_identities(&self, id: TableId) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.sorted()
            .into_iter()
            .map(move |(name, _)| DependencyIdentity::Constraint(id, name.into()))
    }

    fn named_constraint(&self, name: &str) -> Option<&Constraint> {
        self.get(name)
            .filter(|constraint| constraint.name() == name)
    }

    fn sorted(&self) -> Vec<(&str, &Constraint)> {
        let mut constraints: Vec<_> = self
            .0
            .iter()
            .map(|(name, constraint)| (name.as_str(), constraint))
            .collect();
        constraints.sort_unstable_by(|left, right| left.0.cmp(right.0));
        constraints
    }

    fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for (identity, constraint) in &self.0 {
            constraint.collect_drop_dependencies(context, change, owner, identity, owned)?;
        }
        Ok(())
    }

    fn reserve_names(&self, names: &mut ConstraintNames) {
        for constraint in self.0.values() {
            names.reserve(constraint.name());
        }
    }
}

/// Installed table state, including subsequent changes to its definition.
#[derive(Debug, Clone)]
pub struct Table {
    id: TableId,
    generated_sequences: TableGeneratedSequences,
    generated_sequences_rejected: bool,
    target_rejected: bool,
    name: TableName,
    columns: ColumnCollection,
    owner: Option<OwnerSpecification>,
    cluster_on: Option<String>,
    access_method: Option<String>,
    relation: Option<Box<Relation>>,
    partitioned: bool,
    partition: bool,
    row_security_enabled: bool,
    replica_identity: ReplicaIdentity,
    row_security_forced: bool,
    constraints: TableConstraints,
    inline_locations_dirty: bool,
    inline_slots: HashMap<usize, (usize, usize)>,
    inline_locations: HashMap<ConstraintName, (usize, usize)>,
    mode: CreateTableMode,
    temporary: bool,
    source: SourcePathWithSpan,
    row_type_privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    rules: RuleReferences,
    triggers: TriggerReferences,
    drop_statements: Vec<DropTable>,
    alter_statements: Vec<AlterTable>,
    resolved_tablespace: Option<TablespaceId>,
    creation_tablespace: Option<TablespaceReference>,
}

impl Table {
    /// Effective tablespace for an installed PostgreSQL table.
    #[must_use]
    pub const fn resolved_tablespace(&self) -> Option<TablespaceId> {
        self.resolved_tablespace
    }

    pub(crate) const fn constraints(&self) -> &HashMap<ConstraintName, Constraint> {
        self.constraints.as_map()
    }

    pub(crate) fn generated_sequences(&self) -> &[GeneratedSequence] {
        self.generated_sequences.as_slice()
    }

    pub(crate) const fn creation_tablespace(&self) -> Option<&TablespaceReference> {
        self.creation_tablespace.as_ref()
    }

    pub(crate) const fn set_resolved_tablespace(&mut self, tablespace: TablespaceId) {
        self.resolved_tablespace = Some(tablespace);
    }

    /// Changes inherited from foreign parents, which have no ordinary ALTER statement.
    pub fn foreign_alter_sources(&self) -> &[SourcePathWithSpan] {
        self.relation().map_or(&[], Relation::foreign_alter_sources)
    }
    pub(crate) fn record_foreign_alter(&mut self, source: &SourcePathWithSpan) {
        self.relation
            .get_or_insert_default()
            .record_foreign_alter(source);
    }

    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.relation
            .get_or_insert_default()
            .origins_mut()
            .clone_from(origins);
    }

    pub(crate) fn indexed_inline(&self, name: &ConstraintName) -> Option<&ColumnConstraint> {
        let &(i, j) = self.inline_locations.get(name)?;
        Some(self.columns.constraint_at(i, j))
    }
    pub(crate) fn rename_constraint(
        &mut self,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        if let Some(relation) = &mut self.relation {
            relation.origins_mut().rename_check(old, new);
        }
        if let Some(mut constraint) = self.constraints.remove(old) {
            constraint.rename_unindexed(new)?;
            self.constraints.insert(new.clone(), constraint);
            return Ok(());
        }
        let Some(&(i, j)) = self.inline_locations.get(old) else {
            return AnalysisError::raise_unexpected_none("inline constraint location");
        };
        self.columns
            .constraint_at_mut(i, j)
            .rename_constraint(new)?;
        self.inline_locations.remove(old);
        self.inline_locations.insert(new.clone(), (i, j));
        Ok(())
    }
}

#[cfg(test)]
mod constraint_rename_tests {
    use crate::{
        context::TableInfoRead,
        names::ConstraintName,
        sem::ColumnConstraintTrait,
        test_helpers::{self, name},
    };
    #[test]
    fn inline_positions_follow_column_and_declaration_changes() -> testresult::TestResult {
        let context = test_helpers::schema(&[
            "CREATE TABLE p(i integer PRIMARY KEY)",
            "CREATE TABLE c(discard integer, i integer CONSTRAINT ck CHECK(i IS NOT NULL) CONSTRAINT fk REFERENCES p)",
            "ALTER TABLE c DROP COLUMN discard",
            "ALTER TABLE c DROP CONSTRAINT ck",
            "ALTER TABLE c RENAME CONSTRAINT fk TO moved",
            "ALTER TABLE c ADD COLUMN j integer CONSTRAINT added CHECK(j IS NOT NULL)",
            "ALTER TABLE c RENAME CONSTRAINT added TO second",
        ])?;
        let table = context.get_table_impl(&name("c")).unwrap();
        for (key, column) in [("moved", "i"), ("second", "j")] {
            let constraint = table.indexed_inline(&ConstraintName::from(key)).expect(key);
            assert_eq!(constraint.catalog_constraint_name(), Some(key));
            assert_eq!(constraint.column_name().as_str(), column);
        }
        for key in ["ck", "fk", "added"] {
            assert!(table.indexed_inline(&key.into()).is_none());
        }
        Ok(())
    }
}

impl Table {
    pub(crate) fn index_inline_constraints(&mut self) {
        if !self.inline_locations_dirty {
            return;
        }
        self.inline_locations_dirty = false;
        self.columns
            .index_inline_constraints(&mut self.inline_locations, &mut self.inline_slots);
    }
    pub(crate) fn from_create_table(dto: &CreateTable, _context: &impl ParseContext) -> Self {
        Self {
            id: dto.id(),
            generated_sequences: TableGeneratedSequences(dto.generated_sequences().to_vec()),
            generated_sequences_rejected: dto.generated_sequences_rejected(),
            target_rejected: dto.target_rejected(),
            name: dto.name().clone(),
            columns: dto.declared_columns().clone(),
            owner: None,
            cluster_on: None,
            access_method: dto.access_method().map(str::to_owned),
            relation: dto.relation().cloned().map(Box::new),
            partitioned: dto.is_partitioned(),
            partition: dto.is_partition(),
            row_security_enabled: false,
            replica_identity: ReplicaIdentity::default(),
            row_security_forced: false,
            constraints: TableConstraints(dto.constraints().clone()),
            inline_locations_dirty: true,
            inline_slots: HashMap::new(),
            inline_locations: HashMap::new(),
            mode: *dto.mode(),
            temporary: dto.temporary(),
            source: dto.get_source_path_with_span().clone(),
            row_type_privilege_declarations: Vec::new(),
            privilege_declarations: Vec::new(),
            rules: RuleReferences::default(),
            triggers: TriggerReferences::default(),
            drop_statements: Vec::new(),
            alter_statements: Vec::new(),
            resolved_tablespace: None,
            creation_tablespace: dto.creation_tablespace().cloned(),
        }
    }
}

#[cfg(test)]
mod test_table_clone {
    use crate::{
        context::{BaseParseContext, ParseContext, TableInfoWrite},
        names::ColumnName,
        test_helpers,
        test_helpers::{TestParseContext, schema_layer},
    };
    use std::path::Path;

    #[test]
    fn clone_and_catalog_insertion_preserve_primary_key_columns() -> testresult::TestResult {
        let mut context = schema_layer(
            Path::new("schema.sql"),
            &TestParseContext::default().freeze(),
        );
        let table = test_helpers::table_with_primary_key(&context)?;
        let id = ColumnName::from("id");
        assert_eq!(table.primary_key_columns(), vec![&id]);

        let cloned = table.clone();
        assert_eq!(cloned.primary_key_columns(), vec![&id]);

        context.insert_create_table(cloned.name().full_name(), &cloned);
        let inserted = context.get_table(cloned.name()).expect("inserted table");
        assert_eq!(inserted.primary_key_columns(), vec![&id]);
        Ok(())
    }
}

impl GetSourcePathWithSpan for Table {
    fn get_source_path_with_span(&self) -> &SourcePathWithSpan {
        &self.source
    }
}

impl Table {
    pub(crate) fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    /// Whether this table is partitioned.
    pub const fn is_partitioned(&self) -> bool {
        self.partitioned
    }

    /// Whether this table is itself a partition.
    pub const fn is_partition(&self) -> bool {
        self.partition
    }

    /// Privileges declared on the table row type.
    pub fn row_type_privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.row_type_privilege_declarations
    }
    pub(crate) fn append_row_type_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.row_type_privilege_declarations
            .push(declaration.clone());
    }

    /// Privileges declared on the table.
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }
    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }
    pub(crate) fn for_alter_analysis(&self, target: &TableName) -> Self {
        let mut table = self.clone();
        table.name = target.clone();
        table
    }
    pub(crate) fn record_added_sequences(&mut self, sequences: &[CreateSequence]) {
        self.generated_sequences.record_added(sequences);
    }
    pub(crate) fn has_non_generated_column_after_drop(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.columns
            .has_non_generated_column_after_drop(context, change)
    }
    pub(crate) fn stage_column_removal(&mut self, column: &ColumnName) {
        self.inline_locations_dirty = true;
        if let Some(relation) = &mut self.relation {
            relation.origins_mut().remove(column);
        }
        self.columns.remove_column(column);
    }
    pub(crate) const fn declared_columns(&self) -> &ColumnCollection {
        &self.columns
    }
    pub(crate) fn find_column(&self, name: &ColumnName, sqlite: bool) -> Option<&ColumnDefinition> {
        self.columns.find_column(name, sqlite)
    }
    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        self.columns.rename_column_dependencies(rename, owned)?;
        self.constraints.rename_column_dependencies(rename, owned)
    }
    pub(crate) fn retain_generated_sequences(&mut self, sequences: Vec<CreateSequence>) {
        self.generated_sequences.retain_staged(sequences);
    }
    pub(crate) fn staged_generated_sequences(&self) -> impl Iterator<Item = &CreateSequence> {
        self.generated_sequences.staged()
    }
    pub(crate) fn generated_sequence_ids(&self) -> impl Iterator<Item = SequenceId> + '_ {
        self.generated_sequences.ids()
    }
    pub(crate) fn publish_generated_sequences(&mut self) {
        self.generated_sequences.publish();
    }

    /// Whether analyzed declarations and generated sequences permit catalog application.
    pub(crate) fn declarations_can_apply(&self) -> bool {
        !self.target_rejected
            && !self.generated_sequences_rejected
            && self.relation.as_ref().is_none_or(|r| r.valid())
            && self.columns.declarations_can_apply()
            && self.constraints.declarations_can_apply()
    }
    pub(crate) fn rename_expressions(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        self.columns.rename_expressions(&mut visitor)?;
        self.constraints.rename_expressions(old, new, &mut visitor)
    }

    /// Retained columns in catalog order.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.columns.columns()
    }

    /// Retained named table constraints in name order.
    pub fn named_constraints(&self) -> Vec<(&str, &Constraint)> {
        self.constraints.named()
    }

    /// Catalog identities owned by this table and eligible for dependency lookup.
    pub fn dependency_identities(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        let table_constraints = self.constraints.dependency_identities(self.id());
        let inline_foreign_keys = self.columns.inline_foreign_key_identities(self.id());
        std::iter::once(DependencyIdentity::Table(self.id()))
            .chain(table_constraints)
            .chain(inline_foreign_keys)
    }

    /// Applied ALTER statements in source order, retaining their original bindings and spans.
    pub fn alter_statements(&self) -> &[AlterTable] {
        &self.alter_statements
    }
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.columns.rename_relation(old, new);
        self.constraints.rename_relation(old, new);
    }

    /// Rule links owned by this relation; resolve against the effective context.
    pub const fn rules(&self) -> &RuleReferences {
        &self.rules
    }
    pub(crate) fn associate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.associate(identity);
    }
    pub(crate) fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.dissociate(identity);
    }

    /// Retained ownership; None means no ownership information was supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    /// Fully qualified trigger references associated with this relation.
    pub const fn triggers(&self) -> &TriggerReferences {
        &self.triggers
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.triggers.associate(name);
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.triggers.dissociate(name);
    }

    /// Stable catalog identity.
    pub const fn id(&self) -> TableId {
        self.id
    }
    pub(crate) fn declared_indexes(
        &self,
        name: &FullName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        TableDeclaration::from_catalog_table(self).declared_indexes(name)
    }

    /// Current table name.
    pub const fn name(&self) -> &TableName {
        &self.name
    }

    /// Creation mode of the original statement.
    pub const fn mode(&self) -> &CreateTableMode {
        &self.mode
    }

    /// Whether this is a temporary table.
    pub const fn temporary(&self) -> bool {
        self.temporary
    }

    /// Look up a declared column by name.
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.columns.get_column_def(column_name)
    }

    /// Look up a column after skipping the specified count.
    pub fn get_column_def_with_skip_count(
        &self,
        column_name: &ColumnName,
        skip_count: usize,
    ) -> Option<&ColumnDefinition> {
        self.columns
            .get_column_def_with_skip_count(column_name, skip_count)
    }
    pub(crate) fn function_row_columns(&self) -> ColumnCollection {
        // A function returns the row type, without the table's storage constraints.
        self.columns.row_type_columns()
    }

    /// Look up a column by position.
    pub fn get_column_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.columns.get_at(column_index)
    }
    pub(crate) fn clear_column_default(&mut self, column: &ColumnName) {
        if let Some(definition) = self.columns.get_column_mut(column) {
            self.inline_locations_dirty = true;
            definition.replace_default(None);
        }
    }
    pub(crate) fn dependency_column_names(&self) -> impl Iterator<Item = ColumnName> {
        self.column_names().into_iter().chain(
            SystemColumnRef::ATTRIBUTES
                .into_iter()
                .map(ColumnName::from),
        )
    }
    pub(crate) fn column_names(&self) -> Vec<ColumnName> {
        self.columns.names()
    }

    /// Whether a column exists under this name.
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.columns.has_column(column)
    }

    /// Whether `PostgreSQL` row-level security is enabled on this table.
    pub const fn row_security_enabled(&self) -> bool {
        self.row_security_enabled
    }

    /// Retained name of the index selected for clustering.
    pub fn clustered_on(&self) -> Option<&str> {
        self.cluster_on.as_deref()
    }

    /// Whether row-level security applies to the owner when enabled.
    /// This flag remains independent of whether row-level security is enabled.
    pub const fn row_security_forced(&self) -> bool {
        self.row_security_forced
    }

    /// The configured `PostgreSQL` replica identity.
    pub const fn replica_identity(&self) -> &ReplicaIdentity {
        &self.replica_identity
    }
    pub(crate) fn rename_owned_index(
        &mut self,
        old: &FullName,
        new: &FullName,
        constraint: Option<&str>,
    ) -> Result<(), AnalysisError> {
        if let Some(name) = constraint {
            let Some(mut definition) = self.constraints.get(name).cloned() else {
                return AnalysisError::raise_unexpected_none("index owning constraint");
            };
            if !definition.rename_index_backed_constraint(new.name().as_str()) {
                return Err(AnalysisError::unexpected_input_error(
                    "index owning constraint kind",
                ));
            }
            self.constraints.remove(name);
            self.constraints
                .insert(new.name().as_str().into(), definition);
        }
        self.replica_identity.rename_index(old, new);
        Ok(())
    }
}

#[cfg(test)]
mod test_rename_owned_index {
    use crate::{context::BaseParseContext, names::FullName, sem::ReplicaIdentity, test_helpers};

    #[rstest::rstest]
    #[case::owned(Some("t_key"), true)]
    #[case::standalone(None, true)]
    #[case::missing(Some("missing"), false)]
    #[case::wrong_kind(Some("checked"), false)]
    fn updates_constraint_and_selection_only_on_success(
        #[case] constraint: Option<&str>,
        #[case] applicable: bool,
    ) -> testresult::TestResult {
        let context = test_helpers::seed(
            "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY, CONSTRAINT checked CHECK (TRUE))",
            "17",
        )?;
        let selected = if constraint.is_none() {
            "standalone"
        } else {
            "t_key"
        };
        let context = test_helpers::column_attributes_apply(
            context,
            "CREATE UNIQUE INDEX standalone ON t (id)",
        )?
        .into_context();
        let old = FullName::with_schema("public", selected);
        let new = FullName::with_schema("public", "renamed");
        let result = test_helpers::column_attributes_apply(
            context,
            &format!("ALTER TABLE t REPLICA IDENTITY USING INDEX {selected}"),
        )?;
        let mut table = result
            .context()
            .get_table(&test_helpers::table_name())
            .unwrap()
            .clone();
        let original = table.clone();

        assert_eq!(
            table.rename_owned_index(&old, &new, constraint).is_ok(),
            applicable
        );
        if applicable {
            assert_eq!(
                table.replica_identity(),
                &ReplicaIdentity::using_index(Some(&new))
            );
            assert_eq!(table.constraint("renamed").is_some(), constraint.is_some());
            assert_eq!(table.constraint("t_key").is_some(), constraint.is_none());
        } else {
            assert_eq!(table.replica_identity(), original.replica_identity());
            assert_eq!(table.constraint("t_key").unwrap().name(), "t_key");
            assert!(table.constraint("renamed").is_none());
        }
        assert_eq!(table.constraint("checked").unwrap().name(), "checked");
        Ok(())
    }
}

impl Table {
    pub(crate) fn rename_supporting_index(
        &mut self,
        dependent: &DependencyIdentity,
        old: &FullName,
        new: &FullName,
    ) {
        match dependent {
            DependencyIdentity::Constraint(_, name) => {
                self.rename_named_supporting_index(name, old, new)
            }
            DependencyIdentity::InlineForeignKey(_, slot) => {
                self.rename_slotted_supporting_index(*slot, old, new)
            }
            _ => {}
        }
    }
    pub(crate) fn clear_replica_identity_index(&mut self, index: &FullName) -> bool {
        self.replica_identity.clear_index(index)
    }

    /// Stage an analyzed `ALTER TABLE` statement.
    pub(crate) fn stage_alter(&mut self, alter_table: &AlterTable) -> Result<(), AnalysisError> {
        self.alter_statements.push(alter_table.clone());
        self.apply_alter_commands(alter_table)
    }
    pub(crate) fn stage_alter_pass(
        &mut self,
        alter_table: &AlterTable,
        history: Option<&AlterTable>,
    ) -> Result<(), AnalysisError> {
        if let Some(statement) = history {
            self.alter_statements.push(statement.clone());
        }
        self.apply_alter_commands(alter_table)?;
        if let Some(tablespace) = alter_table
            .commands()
            .iter()
            .rev()
            .find_map(AlterObjSubCommand::resolved_tablespace)
        {
            self.set_resolved_tablespace(tablespace);
        }
        Ok(())
    }
    pub(crate) fn apply_constraint_change(&mut self, change: &AlterConstraint) {
        if change.outcome() != ConstraintChangeOutcome::Valid {
            return;
        }
        if matches!(change.action(), ConstraintAction::Drop(_)) {
            self.remove_constraint(change.name(), change.target());
            return;
        }
        match change.target() {
            ConstraintTarget::Table(_) => {
                if let Some(constraint) = self.constraints.get_mut(change.name()) {
                    match (constraint, change.action()) {
                        (Constraint::Foreign(key), ConstraintAction::Alter(Some(value))) => {
                            key.set_deferrability(value);
                        }
                        (Constraint::Foreign(key), ConstraintAction::Validate) => {
                            key.mark_validated();
                        }
                        (Constraint::Check(check), ConstraintAction::Validate) => {
                            check.set_validated(true);
                        }
                        (Constraint::NotNull(value, _), ConstraintAction::Validate) => {
                            value.mark_validated();
                            if let Some(column) = self.columns.get_column_mut(value.column_name()) {
                                column.set_not_null(Some(true));
                            }
                        }
                        _ => {}
                    }
                }
            }
            ConstraintTarget::Inline(target) => {
                if let Some(column) = self.columns.get_column_mut(target.column_name()) {
                    column.apply_constraint_change(target, change.action());
                }
            }
            _ => {}
        }
    }
    pub(crate) fn remove_constraint(&mut self, name: &str, target: &ConstraintTarget) {
        match target {
            ConstraintTarget::Table(_) => {
                let Some(removed) = self.constraints.remove(name) else {
                    return;
                };
                if let Constraint::NotNull(value, _) = &removed
                    && let Some(column) = self.columns.get_column_mut(value.column_name())
                {
                    column.set_not_null(Some(false));
                } else if removed.is_inline_key()
                    && let [key] = removed.unique_key_columns().as_slice()
                    && let Some(column) = self.columns.get_column_mut(key)
                {
                    let remaining = self.constraints.inline_keys_for(key);
                    self.inline_locations_dirty = true;
                    column.retain_inline_keys(remaining);
                }
            }
            ConstraintTarget::Inline(target) => {
                if let Some(column) = self.columns.get_column_mut(target.column_name()) {
                    self.inline_locations_dirty = true;
                    column.apply_constraint_change(
                        target,
                        &ConstraintAction::drop_constraint(false, false),
                    );
                }
            }
            _ => {}
        }
    }
    pub(crate) fn retain_primary_key_not_null_names(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) -> Result<(), AnalysisError> {
        if context.dialect() != Dialect::postgres()
            || !ConstraintNames::supports_named_not_null(context)
        {
            return Ok(());
        }
        let keys: Vec<_> = self.primary_key_columns().into_iter().cloned().collect();
        for column in keys {
            if self.named_not_null(&column).is_some() {
                continue;
            }
            let name = self.choose_column_constraint_name(context, identity, &column, "not_null");
            let mut value = ColumnNullabilityConstraint::new(&self.name, &column, true, None, None);
            value.retain_declaration(Some(&name), false);
            let constraint = Constraint::NotNull(value, true);
            self.apply_not_null_constraint(&constraint);
            self.record_declared_constraint(&constraint)?;
        }
        Ok(())
    }
    pub(crate) fn name_explicit_not_null_constraints(
        &mut self,
        context: &impl ParseContext,
        identity: &FullName,
    ) {
        self.inline_locations_dirty |= self.constraints.name_explicit_not_null_constraints(
            context,
            identity,
            &mut self.columns,
        );
    }

    /// Whether a table or inline constraint has this SQL-visible name.
    pub fn has_stored_constraint_name(&self, name: &str) -> bool {
        self.constraints.has_stored_name(&self.columns, name)
    }
    pub(crate) fn reuses_not_null(&self, constraint: &Constraint) -> bool {
        matches!(constraint, Constraint::NotNull(value, true)
            if self.named_not_null(value.column_name()).is_some_and(|existing|
                existing.accepts_redeclaration(value)))
    }
    pub(crate) fn record_declared_constraint(
        &mut self,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        self.constraints.record_declaration(constraint)
    }

    /// Inspect analyzed table CHECK constraints, including unnamed and rejected definitions.
    pub fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.constraints.checks()
    }
    pub(crate) fn remove_unnamed_check(&mut self, column: &ColumnName, ordinal: usize) {
        if let Some(column) = self.columns.get_column_mut(column) {
            self.inline_locations_dirty = true;
            column.remove_unnamed_check(ordinal);
        }
    }
    pub(crate) fn remove_named_check(&mut self, name: &str) {
        if self
            .constraints
            .get(name)
            .is_some_and(|item| matches!(item, Constraint::Check(_)))
        {
            self.constraints.remove(name);
            return;
        }
        self.inline_locations_dirty = true;
        self.columns.remove_named_check(name);
    }
    pub(crate) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.constraints
            .expressions_mut()
            .chain(self.columns.expressions_mut())
            .chain(self.relation.iter_mut().flat_map(|r| r.expressions_mut()))
    }
    pub(crate) fn table_check_expressions(&self) -> impl Iterator<Item = (&str, &TableExpression)> {
        self.constraints.check_expressions()
    }

    /// Inspect retained table-level foreign keys, including unnamed declarations.
    ///
    /// Iteration order is unspecified; column order within each key is retained.
    pub fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.constraints.foreign_keys()
    }

    pub(crate) fn rename_exclusion_operator(
        &mut self,
        owner: &str,
        old: &OperatorIdentity,
        new: &OperatorIdentity,
    ) {
        if let Some(Constraint::Exclusion(value)) = self.constraints.get_mut(owner) {
            value.rename_operator(old, new);
        }
    }

    pub(crate) fn catalog_constraint(&self, identity: &str) -> Option<&Constraint> {
        self.constraints.get(identity)
    }

    pub(crate) fn set_partition_key_index(&mut self, index: &Index) {
        if let Some(owner) = index.owning_constraint()
            && let Some(key) = self.constraints.get_mut(owner)
        {
            key.set_partition_index_attachment(index.id(), index.partition_parent().copied());
        }
    }
    pub(crate) fn catalog_foreign_keys(
        &self,
    ) -> impl Iterator<Item = (&str, &ForeignKeyConstraint)> {
        self.constraints.catalog_foreign_keys()
    }
    pub(crate) fn bind_pending_sqlite_foreign_key(
        &mut self,
        identity: &str,
        parent: &FullName,
        id: TableId,
    ) -> bool {
        match self.constraints.get_mut(identity) {
            Some(Constraint::Foreign(key)) => key.bind_pending_sqlite(parent, id),
            _ => false,
        }
    }

    pub(crate) fn bind_pending_sqlite_inline_foreign_key(
        &mut self,
        slot: usize,
        parent: &FullName,
        id: TableId,
    ) -> bool {
        let Some(&(column, constraint)) = self.inline_slots.get(&slot) else {
            return false;
        };
        match self.columns.constraint_at_mut(column, constraint) {
            ColumnConstraint::ForeignKey(key) => key.bind_pending_sqlite(parent, id),
            _ => false,
        }
    }

    pub(crate) fn remove_catalog_foreign_key(&mut self, identity: &str) -> bool {
        if self
            .constraints
            .get(identity)
            .is_some_and(|entry| entry.as_foreign_key().is_some())
        {
            self.constraints.remove(identity);
            return true;
        }
        false
    }
    pub(crate) fn catalog_inline_foreign_keys(
        &self,
    ) -> impl Iterator<Item = &ForeignKeyColumnConstraint> {
        self.columns.inline_foreign_keys()
    }
    pub(crate) fn remove_catalog_inline_foreign_key(
        &mut self,
        name: Option<&str>,
        slot: Option<usize>,
    ) -> bool {
        let target = self.columns.find_inline_foreign_key(name, slot);
        if let Some(target) = target {
            self.remove_constraint(
                name.unwrap_or_default(),
                &ConstraintTarget::Inline(Box::new(target)),
            );
            return true;
        }
        false
    }
    pub(crate) fn record_cascade_source(&mut self, source: &AlterTable) {
        let location = source.source_span();
        if self.alter_statements.last().is_some_and(|previous| {
            let previous = previous.source_span();
            previous.source_path() == location.source_path() && previous.span() == location.span()
        }) {
            return;
        }
        self.alter_statements.push(source.clone());
    }
    pub(crate) fn stored_constraint_names(&self) -> impl Iterator<Item = &str> {
        self.constraints
            .stored_names()
            .chain(self.inline_constraint_names().map(|(name, _)| name))
    }
    pub(crate) fn named_inline_constraints<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = &'a ColumnConstraint> {
        self.columns.named_inline_constraints(name)
    }

    /// Look up an explicitly named table constraint.
    pub fn constraint(&self, name: &str) -> Option<&Constraint> {
        self.constraints.named_constraint(name)
    }
    pub(crate) fn infer_insert_arbiters(
        &self,
        destination: &TableName,
        columns: &[ColumnName],
    ) -> Vec<InsertArbiter> {
        let mut arbiters = self.constraints.insert_arbiters(destination, columns);
        // Named inline keys also occur in the table constraint collection.
        // Use a column identity only when no table key already identifies it.
        if arbiters.is_empty()
            && columns.len() == 1
            && let Some(column) = self.columns.get_column_def(&columns[0])
            && column.has_unique_key()
        {
            arbiters.push(InsertArbiter::column_constraint(&columns[0]));
        }
        arbiters
    }

    /// Column names in primary key order.
    pub fn primary_key_columns(&self) -> Vec<&ColumnName> {
        TableDeclaration::from_catalog_table(self).primary_key_columns()
    }
}

#[cfg(test)]
mod test_primary_key_columns {
    use crate::{context::TableInfoRead, names::ColumnName, test_helpers};

    #[rstest::rstest]
    #[case::unnamed_inline("id integer PRIMARY KEY", vec![ColumnName::from("id")])]
    #[case::named_inline("id integer CONSTRAINT pk PRIMARY KEY", vec![ColumnName::from("id")])]
    #[case::unnamed_table("id integer, PRIMARY KEY(id)", vec![ColumnName::from("id")])]
    #[case::named_table("id integer, CONSTRAINT pk PRIMARY KEY(id)", vec![ColumnName::from("id")])]
    #[case::composite("id integer, other integer, PRIMARY KEY(other, id)", vec![ColumnName::from("other"), ColumnName::from("id")])]
    #[case::absent("id integer", Vec::<ColumnName>::new())]
    fn primary_key_columns_cover_inline_and_table_declarations(
        #[case] definition: &str,
        #[case] expected: Vec<ColumnName>,
    ) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            &format!("CREATE TABLE a.parent({definition})"),
        );
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let table = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "parent").full_name())
            .unwrap();
        let actual: Vec<_> = table.primary_key_columns().into_iter().cloned().collect();
        assert_eq!(actual, expected);
    }
}

impl Table {
    pub(crate) fn push_drop_statement(&mut self, drop_table: &DropTable) {
        self.drop_statements.push(drop_table.clone());
    }
    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
    ) -> Result<(), AnalysisError> {
        let owned = owner == change.table().full_name();
        self.constraints
            .collect_drop_dependencies(context, change, owner, owned)?;
        self.columns
            .collect_drop_dependencies(context, change, owner, owned)?;
        Ok(())
    }
    pub(crate) fn partition_expressions(&self) -> impl Iterator<Item = &TableExpression> {
        self.relation
            .as_deref()
            .into_iter()
            .flat_map(Relation::partition_expressions)
    }

    /// Parent identities, including foreign parents, in declaration order.
    pub fn parents(&self) -> &[DependencyIdentity] {
        self.relation.as_deref().map_or(&[], Relation::parent_ids)
    }

    /// Bound partition keys in declaration order.
    pub fn partition_keys(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.relation
            .as_deref()
            .into_iter()
            .flat_map(Relation::partition_keys)
    }

    /// Explicit collation and operator class for each partition key.
    pub fn partition_key_modifiers(
        &self,
    ) -> impl Iterator<Item = (Option<&FullName>, Option<&FullName>)> {
        self.relation
            .as_deref()
            .into_iter()
            .flat_map(Relation::key_modifiers)
    }
    pub(crate) fn partition_modifier_dependencies(&self) -> Vec<DependencyIdentity> {
        let mut targets = Vec::new();
        for ((collation, _), class) in self
            .partition_key_modifiers()
            .zip(self.partition_class_dependencies())
        {
            if let Some(name) = collation {
                targets.push(DependencyIdentity::collation(name));
            }
            targets.extend(class);
        }
        targets
    }

    /// Inspect the supplied bound without comparing or folding expression values.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        self.relation.as_ref()?.partition_bound()
    }

    /// Analyzed bound expressions in LIST order or lower then upper RANGE order.
    pub fn partition_bound_expressions(&self) -> impl Iterator<Item = &SemScalarExpr> {
        self.relation.iter().flat_map(|r| r.bound_values())
    }

    /// Explicit transaction-end action, if supplied.
    pub fn on_commit_action(&self) -> Option<&'static str> {
        self.relation()?.on_commit_action()
    }

    /// Explicit UNLOGGED persistence.
    pub fn is_unlogged(&self) -> bool {
        self.relation().is_some_and(Relation::is_unlogged)
    }

    /// Explicit tablespace, if supplied.
    pub fn tablespace(&self) -> Option<&str> {
        self.relation()?.tablespace()
    }

    /// Storage parameters in declaration order.
    pub fn storage_parameters(&self) -> &[IndexStorageParameter] {
        self.relation().map_or(&[], Relation::storage_parameters)
    }

    /// Partitioning strategy of this table, independent of its parent.
    pub fn partition_strategy(&self) -> Option<&str> {
        self.partition_strategy_kind().map(PartitionStrategy::name)
    }

    /// Composite type supplied by OF.
    pub fn of_type(&self) -> Option<&TypeReference> {
        self.relation()?.of_type()
    }
    pub(crate) fn attach_foreign_keys(&mut self, parent: &Self) -> Result<(), AnalysisError> {
        self.constraints.attach_foreign_keys(&parent.constraints)
    }
    pub(crate) fn rebind_partition_expression(
        &self,
        expr: &mut SemScalarExpr,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), self.name());
        expr.walk(&mut ChildRow::new(&scope, context))
    }

    /// Column metadata including the current partition ancestors' NOT NULL constraints.
    pub fn effective_columns<'a>(
        &'a self,
        context: &impl ParseContext,
    ) -> Cow<'a, ColumnCollection> {
        let mut columns = Cow::Borrowed(self.declared_columns());
        for parent in self.partition_ancestors(context) {
            for (name, _) in parent.declared_columns().named_columns() {
                if parent
                    .inheritable_not_null(name)
                    .is_some_and(|n| n.is_validated())
                    && let Some(column) = columns.to_mut().get_column_mut(name)
                {
                    column.set_not_null(Some(true));
                }
            }
        }
        columns
    }
}

#[cfg(test)]
mod test_effective_columns {
    use crate::{context::TableInfoRead, test_helpers, test_helpers::apply_ownership_sql};

    #[test]
    fn partition_nullability_tracks_parent_changes() -> testresult::TestResult {
        use crate::{names::ColumnName, sem::Constraint};
        let mut context = test_helpers::schema(&[
            "CREATE TABLE p(i integer NOT NULL) PARTITION BY LIST(i)",
            "CREATE TABLE c PARTITION OF p FOR VALUES IN (1) PARTITION BY LIST(i)",
            "CREATE TABLE d PARTITION OF c FOR VALUES IN (1)",
        ])?;
        let d = test_helpers::name("d");
        let i = ColumnName::from("i");
        for (sql, required) in [
            ("ALTER TABLE p ALTER i DROP NOT NULL", false),
            ("ALTER TABLE p ALTER i SET NOT NULL", true),
            ("ALTER TABLE p DETACH PARTITION c", true),
            ("ALTER TABLE p ALTER i DROP NOT NULL", true),
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{sql}: {:?}",
                context.problems()
            );
            let leaf = context.get_table_impl(&d).unwrap();
            assert_eq!(
                leaf.effective_columns(&context)
                    .get_column_def(&i)
                    .unwrap()
                    .is_not_null()
                    == Some(true),
                required,
                "{sql}"
            );
            assert_eq!(
                leaf.effective_constraints(&context)?
                    .iter()
                    .any(|c| matches!(c, Constraint::NotNull(..))),
                required
            );
        }
        Ok(())
    }
}

impl Table {
    /// Local constraints and inherited declarations bound to this table.
    /// Incompatible same-name checks remain visible as rejected constraints.
    pub fn effective_constraints(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<Constraint>, AnalysisError> {
        let mut result = self
            .catalog_constraints()
            .into_iter()
            .map(|(_, c)| c.clone())
            .collect::<Vec<_>>();
        if !self.is_partition() {
            return Ok(result);
        }
        let mut row = PartitionRow::new(self);
        let local = inline_checks(self.declared_columns())
            .map(|c| row.bind(c))
            .collect::<Result<Vec<_>, _>>()?;
        for parent in self.partition_ancestors(context) {
            for (name, _) in parent.declared_columns().named_columns() {
                if self.inheritable_not_null(name).is_none()
                    && !result.iter().any(
                        |c| matches!(c, Constraint::NotNull(n, true) if n.column_name() == name),
                    )
                    && let Some(n) = parent.inheritable_not_null(name)
                {
                    result.push(Constraint::NotNull(n.for_partition(self.name()), true));
                }
            }
            for check in parent
                .checks()
                .cloned()
                .chain(inline_checks(parent.declared_columns()))
                .filter(|c| !c.no_inherit())
            {
                row.merge_check(check, &local, &mut result)?;
            }
        }
        result.sort_by(|a, b| a.name().cmp(b.name()));
        Ok(result)
    }
}

#[cfg(test)]
mod test_effective_constraints {
    use crate::{context::TableInfoRead, test_helpers, test_helpers::apply_ownership_sql};

    #[test]
    fn partition_checks_follow_ancestry_until_detach() -> testresult::TestResult {
        let mut context = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE c PARTITION OF p FOR VALUES IN (1)",
            "ALTER TABLE p ADD CONSTRAINT positive CHECK (i IS NOT NULL)",
        ])?;
        let c = test_helpers::name("c");
        let child = context.get_table_impl(&c).unwrap();
        assert!(child.checks().next().is_none());
        use crate::sem::{Constraint, SemScalarExpr};
        let constraints = child.effective_constraints(&context)?;
        let [Constraint::Check(check)] = constraints.as_slice() else {
            panic!("one inherited check")
        };
        assert_eq!(check.table_id(), Some(child.id()));
        let SemScalarExpr::NullTest(test) = check.expression() else {
            panic!("null test")
        };
        assert_eq!(
            test.argument().table_column_reference().unwrap().table_id(),
            child.id()
        );
        context = apply_ownership_sql(context, "ALTER TABLE p DETACH PARTITION c")?.into_context();
        let child = context.get_table_impl(&c).unwrap();
        assert_eq!(child.checks().next().unwrap().table_id(), Some(child.id()));
        Ok(())
    }
}

impl Table {
    pub(crate) fn partition_check_conflict(
        &self,
        context: &impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.is_partition() {
            for constraint in self.effective_constraints(context)? {
                if let Constraint::Check(check) = constraint
                    && !check.can_apply()
                {
                    return Ok(Some(format!(
                        "incompatible partition CHECK {}",
                        check.name()
                    )));
                }
            }
        }
        for child in self.direct_partitions(context) {
            if let Some(message) = child.partition_check_conflict(context)? {
                return Ok(Some(message));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod test_partition_check_conflict {
    use crate::{context::TableInfoRead, test_helpers, test_helpers::apply_ownership_sql};

    #[test]
    fn partition_check_conflict_rejects_parent_change() -> testresult::TestResult {
        let context = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE TABLE c(i integer,CONSTRAINT positive CHECK (i IS NOT NULL))",
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES IN (1)",
        ])?;
        let context = apply_ownership_sql(
            context,
            "ALTER TABLE p ADD CONSTRAINT positive CHECK (i IS NULL)",
        )?
        .into_context();
        assert!(!context.problems().is_empty());
        assert!(
            context
                .get_table_impl(&test_helpers::name("p"))
                .unwrap()
                .checks()
                .next()
                .is_none()
        );
        Ok(())
    }
}

impl Table {
    pub(crate) fn retain_detach_check(
        &mut self,
        parent: &Self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let scope =
            ScalarAnalysisContext::declared_table(self.declared_columns(), self.id(), self.name());
        let Some((table, _)) = context.get_table_by_id(self.id()) else {
            return Ok(());
        };
        let table = table.clone();
        if let Some(check) = parent.detach_check(
            self.partition_bound(),
            &scope,
            Some(self.id()),
            &table,
            context,
            |name| self.has_stored_constraint_name(name),
        )? {
            self.record_declared_constraint(&Constraint::Check(check))?;
        }
        Ok(())
    }
    pub(crate) fn materialize_partition_constraints(
        &mut self,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        for constraint in self.effective_constraints(context)? {
            match &constraint {
                Constraint::Check(check)
                    if !self.checks().any(|local| local.same_inherited_check(check)) =>
                {
                    self.record_declared_constraint(&constraint)?
                }
                Constraint::NotNull(n, true)
                    if self.inheritable_not_null(n.column_name()).is_none() =>
                {
                    self.apply_not_null_constraint(&constraint);
                    self.record_declared_constraint(&constraint)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Direct partition parent, excluding ordinary inheritance.
    pub fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.parents().first().filter(|_| self.partition)
    }
    pub(crate) fn apply_partition(&mut self, change: &PartitionChange) {
        let relation = self.relation.get_or_insert_default();
        self.partition = change.attach();
        change.apply_membership(relation);
    }
}

#[cfg(test)]
mod test_apply_partition {
    use crate::{
        context::{ParseContext, TableInfoRead},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[test]
    fn partition_changes_survive_layers() -> testresult::TestResult {
        use crate::context::{IndexInfoRead, dependency::DependencyIdentity};
        let frozen = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE INDEX pi ON p(i)",
            "CREATE TABLE c(i integer)",
            "CREATE INDEX ci ON c(i)",
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES IN (NULL)",
        ])?
        .freeze();
        let p = test_helpers::name("p");
        let c = test_helpers::name("c");
        let parent = DependencyIdentity::Table(frozen.get_table_impl(&p).unwrap().id());
        let child = frozen.get_table_impl(&c).unwrap();
        assert_eq!(child.partition_parent(), Some(&parent));
        assert_eq!(child.partition_bound_expressions().count(), 1);
        assert!(frozen.inheritance_children(&parent).is_empty());
        let index = frozen.get_index_impl(&test_helpers::name("ci")).unwrap();
        assert_eq!(
            index.partition_parent(),
            Some(
                &frozen
                    .get_index_impl(&test_helpers::name("pi"))
                    .unwrap()
                    .id()
            )
        );
        let mut context = test_helpers::child(&frozen);
        for sql in [
            "ALTER TABLE p DETACH PARTITION c CONCURRENTLY",
            "ALTER TABLE p DETACH PARTITION c FINALIZE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        assert_eq!(
            context.get_table_impl(&p).unwrap().alter_statements().len(),
            3
        );
        assert!(context.partition_children(&parent).is_empty());
        assert_eq!(frozen.partition_children(&parent).len(), 1);
        let detached = context.get_table_impl(&c).unwrap();
        assert_eq!(child.id(), detached.id());
        assert!(!detached.is_partition());
        assert!(detached.partition_bound().is_none());
        assert!(
            context
                .get_index_by_id(index.id())
                .unwrap()
                .partition_parent()
                .is_none()
        );
        Ok(())
    }
}

impl Table {
    pub(crate) fn apply_column_attributes(
        &mut self,
        column: &ColumnName,
        action: &ColumnAttributeAction,
    ) {
        let Some(definition) = self.columns.get_column_mut(column) else {
            return;
        };
        if action.not_null_value() == Some(false) {
            self.constraints.remove_explicit_not_null(column);
        }
        if action.not_null_value() == Some(true)
            && self.constraints.validate_explicit_not_null(column)
        {
            definition.set_not_null(Some(true));
            return;
        }
        self.inline_locations_dirty = true;
        action.apply(&self.name, definition);
    }

    pub(crate) fn apply_column_change(&mut self, change: &AlterColumnAttributes) {
        change.apply(self)
    }
    pub(crate) fn foreign_detach_check(
        &self,
        child: &ForeignTableDefinition,
        context: &mut impl ParseContext,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        child.detach_check_for_foreign(self, context)
    }
    pub(crate) fn partition_strategy_kind(&self) -> Option<PartitionStrategy> {
        self.relation()?.strategy()
    }
    pub(crate) fn validate_parent(
        &self,
        id: &DependencyIdentity,
        attach: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        if self.is_partition() || self.is_partitioned() || self.of_type().is_some() {
            return Ok(Some("table cannot participate in inheritance".into()));
        }
        if self.parents().contains(id) == attach {
            return Ok(Some(
                if attach {
                    "duplicate inheritance parent"
                } else {
                    "relation is not a parent"
                }
                .into(),
            ));
        }
        if !attach {
            return Ok(None);
        }
        if let Some((name, _)) = context.get_table_by_id(self.id()) {
            for trigger_name in self.triggers().names() {
                let identity = TriggerIdentity::postgres(name, trigger_name);
                if let Some(trigger) = context.trigger(&identity)
                    && trigger.granularity() == TriggerGranularity::Row
                    && !trigger.transitions().is_empty()
                {
                    return Ok(Some(format!(
                        "row trigger {trigger_name} with transition tables prevents inheritance"
                    )));
                }
            }
        }
        if InheritanceRow::would_cycle(DependencyIdentity::table(self.id()), id, context) {
            return Ok(Some("circular inheritance not allowed".into()));
        }
        self.validate_parent_row(id, false, context)
    }
    pub(crate) fn validate_attachment(
        &self,
        parent: &Self,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        let id = DependencyIdentity::Table(parent.id());
        if !self.parents().is_empty()
            || !context
                .inheritance_children(&DependencyIdentity::table(self.id()))
                .is_empty()
            || self.of_type().is_some()
            || InheritanceRow::would_cycle(DependencyIdentity::table(self.id()), &id, context)
        {
            return Ok(Some("invalid partition attachment".into()));
        }
        if self.temporary() != parent.temporary() {
            return Ok(Some("incompatible partition persistence".into()));
        }
        if self
            .declared_columns()
            .named_columns()
            .any(|(name, _)| parent.get_column_def(name).is_none())
        {
            return Ok(Some("partition has additional columns".into()));
        }
        self.validate_parent_row(&id, true, context)
    }
    pub(crate) fn has_default_partition(&self, context: &impl ParseContext) -> bool {
        self.partition_ids(context).any(|child| match child {
            PartitionChild::Table(id) => context.get_table_by_id(id).is_some_and(|(_, table)| {
                matches!(table.partition_bound(), Some(TablePartitionBound::Default))
            }),
            PartitionChild::ForeignTable(id) => {
                context.foreign_table_by_id(id).is_some_and(|table| {
                    matches!(table.partition_bound(), Some(TablePartitionBound::Default))
                })
            }
        })
    }
    pub(crate) fn partition_trigger_conflict(
        &self,
        name: &FullName,
        context: &impl ParseContext,
    ) -> bool {
        if context
            .trigger(&TriggerIdentity::on_table(self.id(), name))
            .is_some()
        {
            return true;
        }
        self.partition_ids(context)
            .any(|child| child.trigger_conflict(name, context))
    }
    pub(crate) fn inheritable_not_null(
        &self,
        name: &ColumnName,
    ) -> Option<ColumnNullabilityConstraint> {
        let column = self.get_column_def(name)?;
        let explicit = self.constraints.explicit_not_null(name);
        let declared = match explicit {
            Some(n) => Some(n),
            None => column
                .constraints()
                .iter()
                .filter_map(ColumnConstraint::as_nullability)
                .find(|n| n.is_not_null()),
        };
        if let Some(n) = declared {
            if n.no_inherit() {
                return None;
            }
            return Some(n.clone());
        }
        if column.is_not_null() == Some(true) {
            return Some(ColumnNullabilityConstraint::new(
                self.name(),
                name,
                true,
                None,
                None,
            ));
        }
        None
    }
    pub(crate) fn matching_temporal_key(
        &self,
        columns: &[ColumnName],
        primary_only: bool,
    ) -> Option<&str> {
        TableDeclaration::from_catalog_table(self).matching_temporal_key(columns, primary_only)
    }
    pub(crate) fn retained_primary_key_identity(&self) -> Option<&str> {
        TableDeclaration::from_catalog_table(self).retained_primary_key_identity()
    }
    pub(crate) fn reserve_constraint_names(&self, names: &mut ConstraintNames) {
        self.constraints.reserve_names(names);
        self.columns.reserve_check_names(names);
    }
    pub(crate) fn append_declared_column(&mut self, column: &ColumnDefinition) {
        self.inline_locations_dirty = true;
        self.columns.push(column);
    }
    pub(crate) fn named_not_null(
        &self,
        column: &ColumnName,
    ) -> Option<&ColumnNullabilityConstraint> {
        self.constraints.named_not_null(&self.columns, column)
    }
    pub(crate) fn permits_generated_sequence_creation(
        &self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        TableDeclaration::from_catalog_table(self)
            .permits_generated_sequence_creation(context, indexes)
    }
    pub(crate) fn has_constraint_name(&self, name: &str) -> bool {
        self.constraint(name).is_some()
            || self
                .columns
                .columns()
                .any(|column| column.has_check_name(name))
    }
    pub(crate) fn validate_added_not_null(
        &self,
        context: &mut impl ParseContext,
        target: &TableName,
        value: &ColumnNullabilityConstraint,
    ) -> Result<bool, AnalysisError> {
        if ConstraintNames::supports_named_not_null(context)
            && let Some(name) = value.name()
            && let Some(existing) = self.named_not_null(value.column_name())
            && !existing.accepts_redeclaration(value)
        {
            context.report_analysis_problem(AnalysisProblem::alter_column(
                target,
                value.column_name(),
                &AlterColumnProblem::not_null_conflict(name),
            ))?;
            return Ok(false);
        }
        Ok(true)
    }
    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        target: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        self.declared_columns()
            .check_reference_columns(context, target, columns)
    }
    pub(crate) fn declared_foreign_key(
        &self,
        ast: &AstTableConstraint,
        context: &mut impl ParseContext,
    ) -> Result<Option<Constraint>, AnalysisError> {
        Constraint::from_ast_declared_foreign_key(
            ast,
            context,
            TableDeclaration::from_catalog_table(self),
        )
    }
    pub(crate) fn column_foreign_key(
        &self,
        ast: &AstColumnConstraint,
        context: &mut impl ParseContext,
        name: &str,
        keys: &[ColumnName],
    ) -> Result<Option<Constraint>, AnalysisError> {
        Constraint::from_ast_column_foreign_key(
            ast,
            context,
            TableDeclaration::from_catalog_table(self),
            name,
            keys,
        )
    }

    pub(crate) fn apply_added_column(
        &mut self,
        column: &ColumnDefinition,
        constraints: &[Constraint],
    ) -> Result<(), AnalysisError> {
        self.append_declared_column(column);
        for constraint in constraints {
            self.record_declared_constraint(constraint)?;
        }
        Ok(())
    }

    fn apply_added_constraint(&mut self, constraint: &Constraint) -> Result<(), AnalysisError> {
        self.apply_not_null_constraint(constraint);
        if constraint.name().is_empty()
            || constraint.as_check().is_some()
            || matches!(constraint, Constraint::NotNull(..))
        {
            self.record_declared_constraint(constraint)?;
        } else {
            self.constraints
                .insert(constraint.name().into(), constraint.clone());
        }
        Ok(())
    }

    fn apply_analyzed_default(&mut self, default: &DefaultColumnConstraint) {
        if let Some(column) = self.columns.get_column_mut(default.column_name()) {
            self.inline_locations_dirty = true;
            column.replace_default(Some(default.clone()));
        }
    }

    pub(crate) fn apply_not_null_constraint(&mut self, constraint: &Constraint) {
        self.columns.apply_not_null_constraint(constraint);
    }

    pub(crate) fn apply_primary_key_nullability(&mut self) {
        self.columns.apply_inline_primary_key_nullability();
        let keys: Vec<_> = self.primary_key_columns().into_iter().cloned().collect();
        self.columns.set_primary_key_not_null(&keys);
    }

    fn catalog_constraints(&self) -> Vec<(&str, &Constraint)> {
        self.constraints.sorted()
    }

    fn change_of_type(&mut self, change: &TypedTableChange) {
        self.relation.get_or_insert_default().change_of_type(change);
    }

    fn change_parent(&mut self, change: &InheritanceChange) {
        self.relation.get_or_insert_default().change_parent(change);
    }

    fn change_storage(&mut self, change: &IndexStorageChange) {
        self.relation.get_or_insert_default().change_storage(change);
    }

    fn choose_column_constraint_name(
        &self,
        context: &impl ParseContext,
        identity: &FullName,
        column: &ColumnName,
        base: &str,
    ) -> String {
        ConstraintNames::available_column_constraint_name(context, identity, column, base, |name| {
            self.has_stored_constraint_name(name)
        })
    }

    pub(crate) fn detach_check(
        &self,
        bound: Option<TablePartitionBound<'_>>,
        scope: &ScalarAnalysisContext<'_>,
        id: Option<TableId>,
        table: &FullName,
        context: &mut impl ParseContext,
        occupied: impl Fn(&str) -> bool,
    ) -> Result<Option<CheckConstraint>, AnalysisError> {
        if context.postgres_version().is_none_or(|v| v.major() >= 19) {
            return Ok(None);
        }
        let mut keys = self.partition_keys().cloned().collect::<Vec<_>>();
        for key in &mut keys {
            key.walk(&mut ChildRow::new(scope, context))?;
        }
        let Some(key) = keys.first() else {
            return Ok(None);
        };
        let predicate = match bound {
            Some(TablePartitionBound::List(values)) => {
                let mut terms = Vec::new();
                for value in values {
                    let equality =
                        DistinctExpr::resolve(context, key.clone(), value.clone(), true)?;
                    terms.push(SemScalarExpr::distinct(equality));
                }
                SemScalarExpr::logical_or(&terms)
            }
            Some(TablePartitionBound::Range(lower, upper)) => {
                let mut terms = keys
                    .iter()
                    .map(|key| SemScalarExpr::null_test(key, true))
                    .collect::<Vec<_>>();
                for (tuple, is_lower) in [(&lower, true), (&upper, false)] {
                    if let Some(predicate) =
                        RangeComponent::endpoint(&keys, tuple, is_lower, context)?
                    {
                        terms.push(predicate);
                    }
                }
                SemScalarExpr::logical_and(&terms)
            }
            _ => return Ok(None),
        };
        let name = if let [SemScalarExpr::ColumnRef(column)] = keys.as_slice() {
            ConstraintNames::available_column_constraint_name(
                context,
                table,
                column.get_column_name(),
                "check",
                occupied,
            )
        } else {
            format!("{}_check", table.local_name())
        };
        CheckConstraint::analyze(context, id, &name, &predicate).map(Some)
    }

    fn direct_partitions<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = &'a Self> {
        context
            .partition_children(&DependencyIdentity::table(self.id()))
            .iter()
            .filter_map(|id| {
                let DependencyIdentity::Table(id) = id else {
                    return None;
                };
                Some(context.get_table_by_id(*id)?.1)
            })
    }

    fn inline_constraint_names(&self) -> impl Iterator<Item = (&str, &ColumnConstraint)> {
        self.columns.inline_constraint_names()
    }

    pub(crate) fn relation(&self) -> Option<&Relation> {
        self.relation.as_deref()
    }

    pub(crate) fn origins(&self) -> Option<&InheritedDeclarations> {
        self.relation().map(Relation::origins)
    }

    fn partition_ancestors<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = &'a Self> {
        let mut parent = self.partition_parent();
        std::iter::from_fn(move || {
            let DependencyIdentity::Table(id) = parent? else {
                return None;
            };
            let table = context.get_table_by_id(*id)?.1;
            parent = table.partition_parent();
            Some(table)
        })
    }

    pub(crate) fn partition_class_dependencies(
        &self,
    ) -> impl Iterator<Item = Option<DependencyIdentity>> + '_ {
        self.relation
            .as_deref()
            .into_iter()
            .flat_map(Relation::partition_class_dependencies)
    }

    fn partition_ids<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> impl Iterator<Item = PartitionChild> + 'a {
        context
            .partition_children(&DependencyIdentity::Table(self.id()))
            .iter()
            .filter_map(PartitionChild::from_dependency)
    }

    fn rename_identity(&mut self, new: &TableName) {
        let old = self.name.clone();
        self.rename_relation(&old, new);
        self.name = new.clone();
    }

    fn rename_inline_supporting_index(
        &mut self,
        location: Option<(usize, usize)>,
        old: &FullName,
        new: &FullName,
    ) {
        if let Some((i, j)) = location
            && let ColumnConstraint::ForeignKey(key) = self.columns.constraint_at_mut(i, j)
        {
            key.rename_supporting_index(old, new);
        }
    }

    fn rename_named_supporting_index(
        &mut self,
        name: &ConstraintName,
        old: &FullName,
        new: &FullName,
    ) {
        if let Some(Constraint::Foreign(key)) = self.constraints.get_mut(name) {
            key.rename_supporting_index(old, new);
            return;
        }
        self.rename_inline_supporting_index(self.inline_locations.get(name).copied(), old, new);
    }

    fn rename_slotted_supporting_index(&mut self, slot: usize, old: &FullName, new: &FullName) {
        self.rename_inline_supporting_index(self.inline_slots.get(&slot).copied(), old, new);
    }

    fn retain_access_method(&mut self, method: Option<String>) {
        self.access_method = method;
    }

    fn set_tablespace(&mut self, name: &str) {
        self.relation.get_or_insert_default().set_tablespace(name);
    }

    fn set_unlogged(&mut self, value: bool) {
        self.relation.get_or_insert_default().set_unlogged(value);
    }

    fn stage_added_constraint(
        &mut self,
        alter_table: &AlterTable,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        if self.reuses_not_null(constraint) || alter_table.reuses_added_column_not_null(constraint)
        {
            return Ok(());
        }
        if alter_table.addition_indexes().is_some() {
            self.apply_not_null_constraint(constraint);
            self.record_declared_constraint(constraint)
        } else {
            self.apply_added_constraint(constraint)
        }
    }

    fn stage_alter_command(
        &mut self,
        alter_table: &AlterTable,
        cmd: &AlterObjSubCommand,
    ) -> Result<(), AnalysisError> {
        match cmd {
            AlterObjSubCommand::ColumnStorage(..)
            | AlterObjSubCommand::ColumnCompression(..)
            | AlterObjSubCommand::DependsOnExtension(_)
            | AlterObjSubCommand::NoDependsOnExtension(_) => {
                return AnalysisError::raise_unexpected_input("materialized view command");
            }
            AlterObjSubCommand::Activation(_) => {}
            AlterObjSubCommand::Rejected(_) | AlterObjSubCommand::RejectedDefaultTarget(_) => {
                return AnalysisError::raise_unexpected_input("rejected ALTER TABLE command");
            }
            AlterObjSubCommand::ReplicaIdentity(change) => {
                self.replica_identity = change.identity().clone();
            }
            AlterObjSubCommand::RowSecurity(change) => change.action().apply(
                &mut self.row_security_enabled,
                &mut self.row_security_forced,
            ),
            AlterObjSubCommand::ChangeConstraint(change) => self.apply_constraint_change(change),
            AlterObjSubCommand::ColumnDefinition(_) | AlterObjSubCommand::ColumnType(_) => {
                todo!("ALTER COLUMN TYPE catalog application (#1057)")
            }
            AlterObjSubCommand::ColumnAttributes(change) => {
                cmd.apply_column_attributes(self);
                if alter_table.local_not_null()
                    && change.action().not_null_value() == Some(true)
                    && change
                        .binding()
                        .definition()
                        .is_some_and(|c| c.is_not_null() != Some(true))
                    && let Some(column) = self.columns.get_column_mut(change.column())
                {
                    column.exclude_required_children();
                }
            }
            AlterObjSubCommand::ChangeOwner(new_owner) => {
                if new_owner.can_apply() {
                    self.change_owner(new_owner);
                }
            }
            AlterObjSubCommand::SetColumnDefault(column_name, sem_scalar_expr) => {
                self.inline_locations_dirty = true;
                self.columns
                    .set_column_default(column_name, sem_scalar_expr);
            }
            AlterObjSubCommand::SetTableColumnDefault(default) => {
                self.apply_analyzed_default(default);
            }
            AlterObjSubCommand::DropColumnDefault(column) => self.clear_column_default(column),
            AlterObjSubCommand::AddConstraint(constraint) => {
                self.stage_added_constraint(alter_table, constraint)?;
            }
            AlterObjSubCommand::Partition(_) => (),
            AlterObjSubCommand::Inheritance(change) => self.change_parent(change),
            AlterObjSubCommand::TypedTable(change) => self.change_of_type(change),
            AlterObjSubCommand::DropCluster => self.cluster_on = None,
            AlterObjSubCommand::DropOids => (),
            AlterObjSubCommand::SetUnlogged(value) => self.set_unlogged(*value),
            AlterObjSubCommand::SetTablespace(name) => self.set_tablespace(name.name()),
            AlterObjSubCommand::SetAccessMethod(Ok(method)) => {
                self.retain_access_method(method.clone())
            }
            AlterObjSubCommand::SetAccessMethod(Err(_)) => {
                unreachable!("rejected access method")
            }
            AlterObjSubCommand::Storage(change) => self.change_storage(change),
            AlterObjSubCommand::ClusterOn(index_name) => self.cluster_on = Some(index_name.clone()),
            AlterObjSubCommand::RenameTo(_) if alter_table.schema_move().is_some() => {}
            AlterObjSubCommand::RenameTo(name) => self.rename_identity(name),
            AlterObjSubCommand::AddColumn(addition) => {
                addition.apply_to(self)?;
            }
            AlterObjSubCommand::AlterColumn(_, _) => {
                todo!()
            }
            AlterObjSubCommand::RenameConstraint(..) => {}
            AlterObjSubCommand::RenameColumn(rename) => {
                if rename.can_apply() {
                    self.columns.rename_column(rename);
                    if let Some(relation) = &mut self.relation {
                        relation.origins_mut().rename(rename);
                    }
                }
            }
            AlterObjSubCommand::DropColumn(change)
                if change.outcome() == ColumnDropOutcome::Skipped => {}
            AlterObjSubCommand::DropColumn(change) => {
                self.stage_column_removal(change.bound_column());
            }
        }
        Ok(())
    }

    fn validate_parent_row(
        &self,
        id: &DependencyIdentity,
        partition: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        InheritanceRow::for_table(self)
            .validate(id, partition, None, context)
            .map(|problem| problem.map(|p| p.to_string()))
    }

    fn apply_alter_commands(&mut self, alter_table: &AlterTable) -> Result<(), AnalysisError> {
        for cmd in alter_table.commands() {
            self.stage_alter_command(alter_table, cmd)?;
        }

        if alter_table.addition_indexes().is_some() {
            self.apply_primary_key_nullability();
        }
        Ok(())
    }
}
