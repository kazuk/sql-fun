mod column_def;
mod ddl;
mod generated_sequences;
mod relation;

#[cfg(test)]
pub(crate) use self::relation::InheritedRow;
pub use self::{
    column_def::{ColumnCollation, ColumnDefinition},
    relation::{
        InheritanceChange, InheritanceProblem, PartitionChange, PartitionChild, RangeComponent,
        TablePartitionBound, TypedTableChange,
    },
};
pub(crate) use self::{
    generated_sequences::GeneratedSequences,
    relation::{InheritanceSource, InheritedDeclarations, Relation, Strategy},
};
use crate::{
    names::ConstraintName,
    sem::{PartitionIndexPlan, TablespaceReference},
};

use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    ast::{CreateTableMode, Dialect},
    catalog_objects::{Index, Table, TablespaceId},
    context::{GetSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterConstraint, AlterTable, AnalysisError, AnalysisProblem, CheckConstraint,
        ColumnAttributeAction, ColumnConstraint, ColumnConstraintTrait, ColumnDrop,
        ColumnDropOutcome, ColumnNullabilityConstraint, ColumnRename, Constraint, ConstraintAction,
        ConstraintChangeOutcome, ConstraintNames, ConstraintTarget, CreateIndex, CreateSequence,
        DefaultColumnConstraint, ForeignKeyColumnConstraint, ForeignKeyConstraint, IndirectionExpr,
        InsertArbiter, Kind, ObjectPrivilegeDeclaration, OperatorIdentity, OwnerSpecification,
        ReplicaIdentity, RuleIdentity, RuleReferences, SemScalarExpr, SemanticVisitor,
        SemanticVisitorMut, SequenceId, SourcePathWithSpan, SystemColumnRef, TableExpression,
        TriggerReferences, TypeReference,
        alter_table::AlterObjSubCommand,
        problem::{AlterColumnProblem, CreationProblem},
        traversal::RelationRenamer,
    },
};
use std::collections::{HashMap, HashSet};

/// columns in table
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColumnCollection(Vec<ColumnDefinition>);

impl ColumnCollection {
    fn set_column_default(&mut self, name: &ColumnName, expression: &SemScalarExpr) {
        if let Some(column) = self.get_column_mut(name) {
            column.set_default(expression);
        }
    }

    pub(crate) fn remove_column(&mut self, name: &ColumnName) {
        self.0.retain(|c| c.name().as_ref() != Some(name));
    }
    /// Retained columns in declaration order, including unnamed outputs.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.0.iter()
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for column in &self.0 {
            column.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn check_scope_columns(&self) -> Self {
        // Bind CHECK to row fields, not recursively retained column CHECK bodies.
        Self(
            self.0
                .iter()
                .map(|column| {
                    ColumnDefinition::new(
                        column.name(),
                        column.get_type(),
                        column.is_not_null(),
                        &[],
                    )
                })
                .collect(),
        )
    }

    pub(crate) fn with_declared_column(mut self, column: &ColumnDefinition) -> Self {
        if let Some(name) = column.name()
            && let Some(existing) = self.get_column_mut(name)
        {
            *existing = column.clone();
            return self;
        }
        self.0.push(column.clone());
        self
    }

    pub(crate) fn common_function_shape(outputs: &[Self]) -> Option<Self> {
        let first = outputs.first()?;
        if outputs.iter().any(|output| output.names() != first.names()) {
            return None;
        }
        Some(Self(
            first
                .0
                .iter()
                .enumerate()
                .map(|(index, column)| {
                    let ty = column.get_type().filter(|ty| {
                        !ty.is_simple_infer_arg()
                            && !ty.is_common_infer_arg()
                            && outputs
                                .iter()
                                .all(|output| output.0[index].get_type() == Some(*ty))
                    });
                    ColumnDefinition::new(column.name(), ty, column.is_not_null(), &[])
                })
                .collect(),
        ))
    }

    pub(crate) fn refresh_function_output(&mut self, columns: &Self) {
        // Ordinality belongs to the invocation and follows the function's fields.
        let trailing = self.0.get(columns.0.len()..).unwrap_or_default().to_vec();
        *self = columns.clone();
        self.0.extend(trailing);
    }

    pub(crate) fn fmt_type_shape(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "row(")?;
        for (index, column) in self.0.iter().enumerate() {
            if index > 0 {
                write!(f, ", ")?;
            }
            if let Some(ty) = column.get_type() {
                write!(f, "{ty}")?;
            } else {
                write!(f, "?")?;
            }
        }
        write!(f, ")")
    }

    fn inline_primary_key_columns(&self) -> Vec<&ColumnName> {
        self.0
            .iter()
            .filter(|column| column.has_inline_primary_key())
            .filter_map(|column| column.name().as_ref())
            .collect()
    }

    pub(crate) fn project_expression(
        &self,
        base: &SemScalarExpr,
    ) -> Vec<(ColumnName, SemScalarExpr)> {
        self.0
            .iter()
            .map(|field| {
                (
                    field.name().as_ref().expect("composite field name").clone(),
                    IndirectionExpr::projected_member(base, field),
                )
            })
            .collect()
    }

    pub(crate) fn find_column(&self, name: &ColumnName, sqlite: bool) -> Option<&ColumnDefinition> {
        self.0.iter().find(|column| {
            column.name().as_ref().is_some_and(|candidate| {
                if sqlite {
                    candidate.as_str().eq_ignore_ascii_case(name.as_str())
                } else {
                    candidate == name
                }
            })
        })
    }
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) {
        for column in &mut self.0 {
            column.rename_column_name(rename);
        }
    }

    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.0.iter().all(ColumnDefinition::declaration_can_apply)
    }

    fn rename_expressions(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        for column in &mut self.0 {
            column.rename_expressions(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for column in &mut self.0 {
            column.rename_relation(old, new);
        }
    }

    pub(crate) fn column_at(&self, index: usize) -> Option<&ColumnDefinition> {
        self.0.get(index)
    }

    /// add column
    #[must_use]
    pub const fn new(columns: Vec<ColumnDefinition>) -> Self {
        Self(columns)
    }

    /// Ordered field targets, only when every declaration has a resolved type.
    pub(crate) fn field_types(&self) -> Option<Vec<TypeReference>> {
        self.0
            .iter()
            .map(ColumnDefinition::get_type_cloned)
            .collect()
    }

    pub(crate) fn matches_type_structure_with(
        &self,
        other: &Self,
        matches: impl Fn(&TypeReference, &TypeReference) -> bool,
    ) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|(left, right)| {
                match (left.get_type_cloned(), right.get_type_cloned()) {
                    (Some(left), Some(right)) => matches(&left, &right),
                    _ => false,
                }
            })
    }

    /// Whether the collection contains no columns.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn explicit_postgres_collations(
        &self,
    ) -> impl Iterator<Item = (&ColumnName, &FullName)> {
        self.0.iter().filter_map(|column| {
            Some((
                column.name().as_ref()?,
                column.declaration_collation().lookup()?.resolved_name()?,
            ))
        })
    }

    pub(crate) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.0
            .iter_mut()
            .flat_map(ColumnDefinition::expressions_mut)
    }

    pub(crate) fn named_columns(&self) -> impl Iterator<Item = (&ColumnName, &ColumnDefinition)> {
        self.0
            .iter()
            .filter_map(|column| Some((column.name().as_ref()?, column)))
    }

    pub(crate) fn named_types(&self) -> impl Iterator<Item = (&ColumnName, &TypeReference)> {
        self.0
            .iter()
            .filter_map(|column| Some((column.name().as_ref()?, column.get_type()?)))
    }

    /// Named columns in declaration order, preserving duplicate names.
    #[must_use]
    pub fn names(&self) -> Vec<ColumnName> {
        self.0
            .iter()
            .filter_map(|column| column.name().clone())
            .collect()
    }
}

#[cfg(test)]
mod column_collection_tests {
    use crate::{
        names::ColumnName,
        sem::create_table::{ColumnCollection, ColumnDefinition},
    };

    #[test]
    fn names_keep_order_and_duplicates_without_unnamed_columns() {
        let b = ColumnName::from("b");
        let a = ColumnName::from("a");
        let columns = ColumnCollection::new(vec![
            ColumnDefinition::new(&Some(b.clone()), None, None, &[]),
            ColumnDefinition::new(&None, None, None, &[]),
            ColumnDefinition::new(&Some(a.clone()), None, None, &[]),
            ColumnDefinition::new(&Some(b.clone()), None, None, &[]),
        ]);
        assert_eq!(columns.names(), vec![b.clone(), a, b]);
        assert!(ColumnCollection::default().names().is_empty());
    }
}

impl ColumnCollection {
    pub(crate) fn scalar_function_output(name: &ColumnName, ty: &TypeReference) -> Self {
        Self(vec![ColumnDefinition::new(
            &Some(name.clone()),
            Some(ty),
            None,
            &[],
        )])
    }

    pub(crate) fn row_type_columns(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|column| {
                    ColumnDefinition::new(
                        column.name(),
                        column.get_type_cloned().as_ref(),
                        None,
                        &[],
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod test_table_row_returns_do_not_inherit_storage_constraints {
    use crate::{
        sem::PgBuiltInType,
        test_helpers::{output_type, table_function_query},
    };

    #[test]
    fn table_row_returns_do_not_inherit_storage_constraints() {
        use crate::{
            context::BaseParseContext,
            names::{ColumnName, FullName, TableName},
        };
        let (query, context) = table_function_query("SELECT r.a FROM row_fun() r", false);
        assert_eq!(
            context.reported_problem_count(),
            0,
            "{:?}",
            context.reported_problems()
        );
        assert_eq!(output_type(&query, "a"), Some(PgBuiltInType::int4()));
        let column = ColumnName::from("a");
        assert_eq!(
            query.get_result_column_def(&column).unwrap().is_not_null(),
            None
        );
        let table = context
            .get_table(&TableName::from(FullName::with_schema(
                "public", "row_item",
            )))
            .unwrap();
        assert_eq!(
            table.get_column_def(&column).unwrap().is_not_null(),
            Some(true)
        );
    }
}

impl ColumnCollection {
    /// find mutateble column by name
    pub fn get_column_mut(&mut self, column_name: &ColumnName) -> Option<&mut ColumnDefinition> {
        self.0
            .iter_mut()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    /// get column definition by name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.0
            .iter()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    /// test column existing
    #[must_use]
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.0.iter().any(|c| c.name().as_ref() == Some(column))
    }

    /// get column definition by index
    #[must_use]
    pub fn get_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.0.get(column_index)
    }

    /// get column definition with skip count
    #[must_use]
    pub fn get_column_def_with_skip_count(
        &self,
        column_name: &ColumnName,
        skip_count: usize,
    ) -> Option<&ColumnDefinition> {
        self.0[skip_count..]
            .iter()
            .find(|c| c.name().as_ref() == Some(column_name))
    }

    fn apply_inline_primary_key_nullability(&mut self) {
        for column in &mut self.0 {
            column.apply_primary_key_nullability();
        }
    }

    pub(crate) fn copy_foreign_columns(
        &mut self,
        source: &Self,
        options: Option<u32>,
        overrides: &[ColumnName],
    ) -> Option<String> {
        for (name, column) in source.named_columns() {
            let copy = column.foreign_copy(options);
            if options.is_none()
                && let Some(existing) = self.get_column_mut(name)
            {
                if let Some(error) =
                    existing.merge_foreign_parent(&copy, name, overrides.contains(name))
                {
                    return Some(error);
                }
            } else {
                self.0.push(copy);
            }
        }
        None
    }
    /// PostgreSQL checks duplicates within the expanded declaration before
    /// merging it into the inherited prefix, preserving the parent's ordinal.
    pub(crate) fn merge_foreign_declarations(
        &mut self,
        declared: Self,
        overrides: &[ColumnName],
        failures: &mut Vec<String>,
    ) {
        let mut seen = HashSet::new();
        for column in declared.0 {
            let Some(name) = column.name() else { continue };
            if !seen.insert(name.clone()) {
                failures.push(format!("duplicate column {name}"));
                self.0.push(column);
                continue;
            }
            if let Some(parent) = self.get_column_mut(name) {
                failures.extend(parent.merge_foreign_declaration(column, overrides));
            } else {
                self.0.push(column);
            }
        }
    }
    /// append column definition
    pub fn push(&mut self, column: &ColumnDefinition) {
        self.0.push(column.clone());
    }
}

/// Identity of a logical table within an in-memory catalog lineage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TableId(u64);

impl TableId {
    #[cfg(test)]
    pub(crate) const fn for_test(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn storage_id(self) -> u64 {
        self.0
    }
    pub(crate) fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("table identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

#[derive(Debug, Clone)]
enum GeneratedSequence {
    Staged(Box<CreateSequence>),
    Published(SequenceId),
}

impl GeneratedSequence {
    fn staged(definition: CreateSequence) -> Self {
        Self::Staged(Box::new(definition))
    }

    const fn published(id: SequenceId) -> Self {
        Self::Published(id)
    }

    fn staged_definition(&self) -> Option<&CreateSequence> {
        match self {
            Self::Staged(definition) => Some(definition.as_ref()),
            Self::Published(_) => None,
        }
    }

    fn publish(&mut self) {
        *self = Self::published(self.id());
    }

    fn id(&self) -> SequenceId {
        match self {
            Self::Staged(sequence) => sequence.id(),
            Self::Published(id) => *id,
        }
    }
}

/// `create table` SQL statement
#[derive(Debug, Clone)]
pub struct CreateTable {
    id: TableId,
    generated_sequences: Vec<GeneratedSequence>,
    generated_sequences_rejected: bool,
    target_rejected: bool,
    name: TableName,
    columns: ColumnCollection,
    triggers: TriggerReferences,
    rules: RuleReferences,
    alter_statements: Vec<AlterTable>,
    drop_statements: Vec<DropTable>,
    owner: Option<OwnerSpecification>,
    cluster_on: Option<String>,
    access_method: Option<String>,
    relation: Option<Box<relation::Relation>>,
    resolved_tablespace: Option<TablespaceReference>,
    partitioned: bool,
    partition: bool,
    row_security_enabled: bool,
    replica_identity: ReplicaIdentity,
    row_security_forced: bool,
    constraints: HashMap<ConstraintName, Constraint>,
    inline_locations_dirty: bool,
    inline_slots: HashMap<usize, (usize, usize)>,
    inline_locations: HashMap<ConstraintName, (usize, usize)>,
    mode: CreateTableMode,
    temporary: bool,
    source: SourcePathWithSpan,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    row_type_privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

#[cfg(test)]
mod test_create_table_clone {
    use crate::{
        catalog_objects::Table,
        context::{BaseParseContext, TableInfoWrite},
        names::ColumnName,
        sem::ParseContext,
        test_helpers,
        test_helpers::{TestParseContext, schema_layer},
    };
    use std::path::Path;

    #[test]
    fn clone_and_catalog_insertion_preserve_primary_key_columns() -> testresult::TestResult {
        let table = test_helpers::table_with_primary_key()?;
        let id = ColumnName::from("id");
        assert_eq!(table.primary_key_columns(), vec![&id]);

        let cloned = table.clone();
        assert_eq!(cloned.primary_key_columns(), vec![&id]);

        let mut context = schema_layer(
            Path::new("schema.sql"),
            &TestParseContext::default().freeze(),
        );
        let cloned = Table::from_create_table(&cloned, &context);
        context.insert_create_table(cloned.name().full_name(), &cloned);
        let inserted = context.get_table(cloned.name()).expect("inserted table");
        assert_eq!(inserted.primary_key_columns(), vec![&id]);
        Ok(())
    }
}

struct PreparedTableCreation {
    name: FullName,
    table: Table,
    indexes: Vec<CreateIndex>,
    partition_indexes: PartitionIndexPlan,
    tablespace: ValidatedTableTablespace,
}

impl PreparedTableCreation {
    fn publish<C: ParseContext>(self, mut context: C) -> Result<C, AnalysisError> {
        let Self {
            name,
            table: create_table,
            indexes,
            partition_indexes,
            tablespace,
        } = self;
        for sequence in create_table.staged_generated_sequences() {
            context = context.apply_create_sequence(sequence)?;
        }
        context.insert_create_table(&name, &create_table);
        // when create table, define composite type as table
        if context.dialect() == Dialect::postgres() {
            context.insert_table_ref_type(&TableName::from(name.clone()), create_table.id());
        }
        tablespace.register(create_table.id(), &mut context);
        for index in indexes {
            context = context.apply_create_index(&index)?;
        }
        context.register_created_table_dependencies(&name, &create_table, &partition_indexes)?;
        Ok(context)
    }
}

pub(crate) enum ValidatedTableTablespace {
    NotApplicable,
    Resolved(TablespaceId),
}

impl ValidatedTableTablespace {
    pub(crate) const fn id(&self) -> Option<TablespaceId> {
        if let Self::Resolved(id) = self {
            Some(*id)
        } else {
            None
        }
    }

    pub(crate) fn register(self, id: TableId, context: &mut impl ParseContext) {
        if let Self::Resolved(tablespace) = self {
            context.register_relation_tablespace(DependencyIdentity::Table(id), tablespace);
        }
    }
}

impl CreateTable {
    pub(crate) fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    pub(super) fn retain_access_method(&mut self, method: Option<String>) {
        self.access_method = method;
    }
}

impl GetSourcePathWithSpan for CreateTable {
    fn get_source_path_with_span(&self) -> &SourcePathWithSpan {
        &self.source
    }
}

impl CreateTable {
    /// Whether this table is partitioned.
    pub const fn is_partitioned(&self) -> bool {
        self.partitioned
    }

    /// Whether this table is itself a partition.
    pub const fn is_partition(&self) -> bool {
        self.partition
    }

    /// Privilege declarations on the type generated for this table's rows.
    #[must_use]
    pub fn row_type_privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.row_type_privilege_declarations
    }

    pub(crate) fn append_row_type_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.row_type_privilege_declarations
            .push(declaration.clone());
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.columns.visit_references(visitor)?;
        for constraint in self.constraints.values() {
            constraint.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn for_alter_analysis(&self, target: &TableName) -> Self {
        let mut table = self.clone();
        table.name = target.clone();
        table
    }

    pub(crate) fn record_added_sequences(&mut self, sequences: &[CreateSequence]) {
        self.generated_sequences.extend(
            sequences
                .iter()
                .map(|sequence| GeneratedSequence::published(sequence.id())),
        );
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

    pub(crate) fn reserve_constraint_names(&self, names: &mut ConstraintNames) {
        for constraint in self.constraints.values() {
            names.reserve(constraint.name());
        }
        for column in &self.columns.0 {
            column.reserve_check_names(names);
        }
    }

    pub(crate) fn append_declared_column(&mut self, column: &ColumnDefinition) {
        self.inline_locations_dirty = true;
        self.columns.0.push(column.clone());
    }

    pub(crate) fn has_non_generated_column_after_drop(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        self.columns.0.iter().any(|column| {
            !column.has_generation()
                && column
                    .name()
                    .as_ref()
                    .is_some_and(|name| !change.matches_name(context, name))
        })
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

    pub(crate) fn has_constraint_name(&self, name: &str) -> bool {
        self.constraint(name).is_some()
            || self
                .columns
                .0
                .iter()
                .any(|column| column.has_check_name(name))
    }

    pub(crate) fn replace_declared_column(&mut self, column: &ColumnDefinition) {
        let name = column.name().as_ref().expect("declared column name");
        self.inline_locations_dirty = true;
        *self.columns.get_column_mut(name).expect("declared column") = column.clone();
    }

    pub(crate) fn find_column(&self, name: &ColumnName, sqlite: bool) -> Option<&ColumnDefinition> {
        self.columns.find_column(name, sqlite)
    }
    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        for column in &mut self.columns.0 {
            column.rename_column_dependencies(rename, owned)?;
        }
        for constraint in self.constraints.values_mut() {
            constraint.rename_column(rename, owned)?;
        }
        Ok(())
    }

    pub(crate) fn retain_generated_sequences(&mut self, sequences: Vec<CreateSequence>) {
        self.generated_sequences = sequences
            .into_iter()
            .map(GeneratedSequence::staged)
            .collect();
    }

    pub(crate) fn permits_generated_sequence_creation(
        &self,
        context: &mut impl ParseContext,
        indexes: &[CreateIndex],
    ) -> Result<bool, AnalysisError> {
        let table = context.creation_name(self.name().full_name(), self.temporary())?;
        let mut names = HashSet::new();
        for sequence in self.staged_generated_sequences() {
            let conflict = if sequence.name() == &table {
                Some(Kind::table())
            } else if !names.insert(sequence.name()) {
                Some(Kind::sequence())
            } else {
                None
            };
            if let Some(kind) = conflict {
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    sequence.name(),
                    Kind::sequence(),
                    kind,
                    self.source.span(),
                )))?;
                return Ok(false);
            }
            if !context.permits_relation_creation(
                sequence.name(),
                Kind::sequence(),
                false,
                false,
            )? {
                return Ok(false);
            }
            if CreateIndex::contains_name(indexes, sequence.name()) {
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    sequence.name(),
                    Kind::index(),
                    Kind::sequence(),
                    self.source.span(),
                )))?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn staged_generated_sequences(&self) -> impl Iterator<Item = &CreateSequence> {
        self.generated_sequences
            .iter()
            .filter_map(GeneratedSequence::staged_definition)
    }

    pub(crate) fn generated_sequence_ids(&self) -> impl Iterator<Item = SequenceId> + '_ {
        self.generated_sequences.iter().map(GeneratedSequence::id)
    }

    pub(crate) fn publish_generated_sequences(&mut self) {
        for sequence in &mut self.generated_sequences {
            sequence.publish();
        }
    }

    /// Whether analyzed declarations and generated sequences permit catalog application.
    pub(crate) fn declarations_can_apply(&self) -> bool {
        !self.target_rejected
            && !self.generated_sequences_rejected
            && self.relation.as_ref().is_none_or(|r| r.valid())
            && self.columns.declarations_can_apply()
            && self.constraints.values().all(|constraint| {
                if let Constraint::Foreign(key) = constraint {
                    key.can_publish_to_postgres_catalog()
                } else {
                    constraint.declaration_validation_passed()
                }
            })
    }

    pub(crate) fn rename_expressions(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        self.columns.rename_expressions(&mut visitor)?;
        for constraint in self.constraints.values_mut() {
            if let Constraint::Exclusion(value) = constraint {
                value.rename_relation(old, new)?;
            }
            constraint.walk_check(&mut visitor)?;
        }
        Ok(())
    }

    /// Retained columns in catalog order.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnDefinition> {
        self.columns.columns()
    }

    /// Retained named table constraints in name order.
    pub fn named_constraints(&self) -> Vec<(&str, &Constraint)> {
        self.catalog_constraints()
            .into_iter()
            .filter(|(_, key)| !key.name().is_empty())
            .collect()
    }

    fn catalog_constraints(&self) -> Vec<(&str, &Constraint)> {
        let mut constraints: Vec<_> = self
            .constraints
            .iter()
            .map(|(name, constraint)| (name.as_str(), constraint))
            .collect();
        constraints.sort_unstable_by(|left, right| left.0.cmp(right.0));
        constraints
    }

    /// Catalog identities owned by this table and eligible for dependency lookup.
    pub fn dependency_identities(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        let table_constraints = self
            .catalog_constraints()
            .into_iter()
            .map(|(constraint, _)| DependencyIdentity::Constraint(self.id(), constraint.into()));
        let inline_foreign_keys = self
            .columns()
            .flat_map(ColumnDefinition::constraints)
            .filter_map(ColumnConstraint::as_foreign_key)
            .filter_map(|key| {
                if let Some(constraint) = key.name() {
                    Some(DependencyIdentity::Constraint(self.id(), constraint.into()))
                } else {
                    key.catalog_slot()
                        .map(|slot| DependencyIdentity::InlineForeignKey(self.id(), slot))
                }
            });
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
        for constraint in self.constraints.values_mut() {
            constraint.rename_relation(old, new);
        }
    }

    fn rename_identity(&mut self, new: &TableName) {
        let old = self.name.clone();
        self.rename_relation(&old, new);
        self.name = new.clone();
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

    /// In-memory identity of this logical table.
    #[must_use]
    pub const fn id(&self) -> TableId {
        self.id
    }

    /// new instance with column definitions
    #[must_use]
    pub fn new(
        name: &TableName,
        columns: Vec<ColumnDefinition>,
        mode: CreateTableMode,
        temporary: bool,
        source: &SourcePathWithSpan,
    ) -> Self {
        Self {
            name: name.clone(),
            id: TableId::allocate(),
            generated_sequences: Vec::new(),
            generated_sequences_rejected: false,
            target_rejected: false,
            triggers: TriggerReferences::default(),
            rules: RuleReferences::default(),
            columns: ColumnCollection(columns),
            alter_statements: Default::default(),
            drop_statements: Default::default(),
            owner: Default::default(),
            privilege_declarations: Vec::new(),
            row_type_privilege_declarations: Vec::new(),
            cluster_on: Default::default(),
            access_method: None,
            relation: None,
            resolved_tablespace: None,
            partitioned: false,
            partition: false,
            row_security_enabled: false,
            replica_identity: ReplicaIdentity::default(),
            row_security_forced: false,
            constraints: Default::default(),
            inline_locations_dirty: true,
            inline_slots: Default::default(),
            inline_locations: Default::default(),
            mode,
            temporary,
            source: source.clone(),
        }
    }

    pub(crate) fn bind_tablespace(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == Dialect::postgres() {
            self.resolved_tablespace = Some(self.resolve_tablespace(context)?);
        }
        Ok(())
    }

    pub(crate) fn resolve_tablespace(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<TablespaceReference, AnalysisError> {
        if let Some(resolved_tablespace) = &self.resolved_tablespace {
            return Ok(resolved_tablespace.clone());
        }
        let inherited = match self.partition_parent() {
            Some(DependencyIdentity::Table(parent)) => {
                if let Some((_, parent)) = context.get_table_by_id(*parent) {
                    parent.resolved_tablespace()
                } else {
                    None
                }
            }
            _ => None,
        };
        TablespaceReference::for_creation(
            self.tablespace(),
            self.temporary(),
            inherited,
            self.is_partitioned(),
            context,
        )
    }

    pub(crate) fn analyze_and_publish<C: ParseContext>(
        &self,
        mut context: C,
    ) -> Result<C, AnalysisError> {
        let Some(plan) = self.prepare_publication(&mut context)? else {
            return Ok(context);
        };
        plan.publish(context)
    }

    fn prepare_publication(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<Option<PreparedTableCreation>, AnalysisError> {
        let mut create_table = Table::from_create_table(self, context);
        if context.dialect() == Dialect::postgres() && !create_table.declarations_can_apply() {
            return Ok(None);
        }
        let name =
            context.creation_name(create_table.name().full_name(), create_table.temporary())?;
        if !context.permits_relation_creation(
            &name,
            Kind::table(),
            create_table.mode().if_not_exists(),
            false,
        )? {
            return Ok(None);
        }
        let mut indexes = if context.dialect() == Dialect::postgres() {
            create_table.declared_indexes(&name)?
        } else {
            Vec::new()
        };
        for index in &indexes {
            if index.name() == &name {
                let span = *GetSourcePathWithSpan::get_source_path_with_span(&create_table).span();
                context.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    &name,
                    Kind::index(),
                    Kind::table(),
                    &span,
                )))?;
                return Ok(None);
            }
            if !context.permits_relation_creation(index.name(), Kind::index(), false, false)? {
                return Ok(None);
            }
        }
        let Some(tablespace) = create_table
            .definition()
            .validate_tablespaces(&mut indexes, context)?
        else {
            return Ok(None);
        };
        let partition_indexes = if let Some(DependencyIdentity::Table(parent)) =
            create_table.partition_parent()
            && let Some((_, parent)) = context.get_table_by_id(*parent)
        {
            let parent = parent.clone();
            let Some(plan) =
                PartitionIndexPlan::analyze(&parent, &name, &create_table, &indexes, context)?
            else {
                return Ok(None);
            };
            plan
        } else {
            PartitionIndexPlan::default()
        };
        if let Some(id) = tablespace.id() {
            create_table.set_resolved_tablespace(id);
        }
        Ok(Some(PreparedTableCreation {
            name,
            table: create_table,
            indexes,
            partition_indexes,
            tablespace,
        }))
    }

    pub(crate) fn validate_tablespaces(
        &self,
        indexes: &mut [CreateIndex],
        context: &mut impl ParseContext,
    ) -> Result<Option<ValidatedTableTablespace>, AnalysisError> {
        if context.dialect() != Dialect::postgres() {
            return Ok(Some(ValidatedTableTablespace::NotApplicable));
        }
        let tablespace = self.resolve_tablespace(context)?.id();
        let mut indexes_valid = true;
        for index in indexes {
            indexes_valid &= index.bind_tablespace(self.temporary(), context)?;
        }
        if indexes_valid {
            Ok(tablespace.map(ValidatedTableTablespace::Resolved))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn declared_indexes(
        &self,
        name: &FullName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        let mut indexes = Vec::new();
        for constraint in self.constraints.values() {
            if constraint.is_index_backed() {
                for change in constraint.implicit_changes(&TableName::from(name.clone()))? {
                    indexes.push(
                        change
                            .into_index()
                            .with_table_identity(name)
                            .with_bound_table(self.id()),
                    );
                }
            }
        }
        // Constraint lookup uses a hash map. Publish in declaration order.
        indexes.sort_unstable_by_key(CreateIndex::id);
        Ok(indexes)
    }

    /// get table name
    #[must_use]
    pub const fn name(&self) -> &TableName {
        &self.name
    }

    /// get [`CreateTableMode`]
    pub const fn mode(&self) -> &CreateTableMode {
        &self.mode
    }

    /// is temporary table
    pub const fn temporary(&self) -> bool {
        self.temporary
    }

    /// get column definition by column name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<&ColumnDefinition> {
        self.columns.get_column_def(column_name)
    }

    /// Look up a column definition by *original* column name, ignoring the first `skip_count` columns.
    ///
    /// This is used to implement `PostgreSQL`'s behavior for a table alias with a column alias list:
    ///
    /// ```sql
    /// SELECT ... FROM users AS u(id, name);
    /// ```
    ///
    /// When a column alias list is present, the original names of the first N columns (N = the length
    /// of the alias list) are not visible through that alias. Only the alias names are visible for
    /// those columns. Columns after the first N keep their original names.
    ///
    /// For example, if `users` has at least two columns and the 1st column is named `user_id`,
    /// then `u.user_id` is not accessible when `skip_count >= 1` (e.g. `u(id, name)` makes `skip_count = 2`).
    /// However, columns after the first `skip_count` columns are still accessible by their original names.
    ///
    #[must_use]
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

    /// get column definition by index
    #[must_use]
    pub fn get_column_at(&self, column_index: usize) -> Option<&ColumnDefinition> {
        self.columns.get_at(column_index)
    }

    fn apply_analyzed_default(&mut self, default: &DefaultColumnConstraint) {
        if let Some(column) = self.columns.get_column_mut(default.column_name()) {
            self.inline_locations_dirty = true;
            column.replace_default(Some(default.clone()));
        }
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

    /// check column existing
    #[must_use]
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.columns.has_column(column)
    }

    pub(crate) fn apply_column_attributes(
        &mut self,
        column: &ColumnName,
        action: &ColumnAttributeAction,
    ) {
        let Some(definition) = self.columns.get_column_mut(column) else {
            return;
        };
        if action.not_null_value() == Some(false) {
            self.constraints.retain(|_, constraint| {
                !matches!(constraint, Constraint::NotNull(value, true) if value.column_name() == column)
            });
        }
        if action.not_null_value() == Some(true)
            && let Some(value) =
                self.constraints
                    .values_mut()
                    .find_map(|constraint| match constraint {
                        Constraint::NotNull(value, true) if value.column_name() == column => {
                            Some(value)
                        }
                        _ => None,
                    })
        {
            value.mark_validated();
            definition.set_not_null(Some(true));
            return;
        }
        self.inline_locations_dirty = true;
        action.apply(&self.name, definition);
    }

    /// Whether `PostgreSQL` row-level security is enabled on this table.
    pub const fn row_security_enabled(&self) -> bool {
        self.row_security_enabled
    }

    /// Whether the table owner is subject to row-level security when enabled.
    /// Retained name of the index selected for clustering.
    pub fn clustered_on(&self) -> Option<&str> {
        self.cluster_on.as_deref()
    }

    /// This flag remains independent of whether row-level security is enabled.
    pub const fn row_security_forced(&self) -> bool {
        self.row_security_forced
    }

    /// The configured PostgreSQL replica identity.
    pub const fn replica_identity(&self) -> &ReplicaIdentity {
        &self.replica_identity
    }
}

impl CreateTable {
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

impl CreateTable {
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

    fn rename_inline_supporting_index(
        &mut self,
        location: Option<(usize, usize)>,
        old: &FullName,
        new: &FullName,
    ) {
        if let Some((i, j)) = location
            && let ColumnConstraint::ForeignKey(key) = self.columns.0[i].constraint_mut(j)
        {
            key.rename_supporting_index(old, new);
        }
    }

    pub(crate) fn clear_replica_identity_index(&mut self, index: &FullName) -> bool {
        self.replica_identity.clear_index(index)
    }

    /// apply `alter table` statement
    pub(crate) fn stage_alter(&mut self, alter_table: &AlterTable) -> Result<(), AnalysisError> {
        self.stage_alter_pass(alter_table, Some(alter_table))
    }

    pub(crate) fn stage_alter_pass(
        &mut self,
        alter_table: &AlterTable,
        history: Option<&AlterTable>,
    ) -> Result<(), AnalysisError> {
        if let Some(statement) = history {
            self.alter_statements.push(statement.clone());
        }
        for cmd in alter_table.commands() {
            self.stage_alter_command(alter_table, cmd)?;
        }

        if alter_table.addition_indexes().is_some() {
            self.apply_primary_key_nullability();
        }
        Ok(())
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
                    let remaining = self.constraints.values().filter(|other| {
                        other.is_inline_key() && other.unique_key_columns().first() == Some(key)
                    });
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

    pub(crate) fn apply_primary_key_nullability(&mut self) {
        self.columns.apply_inline_primary_key_nullability();
        let keys: Vec<_> = self.primary_key_columns().into_iter().cloned().collect();
        for key in keys {
            if let Some(column) = self.columns.get_column_mut(&key) {
                column.set_not_null(Some(true));
            }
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
        if !ConstraintNames::supports_named_not_null(context) {
            return;
        }
        let unnamed_table_constraints: HashMap<_, _> = self
            .constraints
            .iter()
            .filter_map(|(key, constraint)| match constraint {
                Constraint::NotNull(value, true) if value.name().is_none() => {
                    Some((value.column_name().clone(), key.clone()))
                }
                _ => None,
            })
            .collect();
        for column in self.columns.names() {
            let unnamed_inline = self
                .get_column_def(&column)
                .is_some_and(ColumnDefinition::has_unnamed_not_null);
            let unnamed_table_key = unnamed_table_constraints.get(&column);
            if (!unnamed_inline && unnamed_table_key.is_none())
                || self.named_not_null(&column).is_some()
            {
                continue;
            }
            if unnamed_inline {
                let name =
                    self.choose_column_constraint_name(context, identity, &column, "not_null");
                if let Some(definition) = self.columns.get_column_mut(&column) {
                    self.inline_locations_dirty = true;
                    definition.name_unnamed_not_null(&name);
                }
            } else if let Some(key) = unnamed_table_key {
                let name =
                    self.choose_column_constraint_name(context, identity, &column, "not_null");
                if let Some(Constraint::NotNull(mut value, applicable)) =
                    self.constraints.remove(key)
                {
                    value.retain_declaration(Some(&name), value.no_inherit());
                    self.constraints
                        .insert(name.into(), Constraint::NotNull(value, applicable));
                }
            }
        }
    }

    fn choose_column_constraint_name(
        &self,
        context: &impl ParseContext,
        identity: &FullName,
        column: &ColumnName,
        base: &str,
    ) -> String {
        Self::available_column_constraint_name(context, identity, column, base, |name| {
            self.has_stored_constraint_name(name)
        })
    }
    fn available_column_constraint_name(
        context: &impl ParseContext,
        identity: &FullName,
        column: &ColumnName,
        base: &str,
        occupied: impl Fn(&str) -> bool,
    ) -> String {
        let table_name = identity.local_name();
        let column_name = column.as_str();
        for pass in 0.. {
            let label = if pass == 0 {
                base.to_owned()
            } else {
                format!("{base}{pass}")
            };
            let mut table_len = table_name.len();
            let mut column_len = column_name.len();
            let available = 63 - label.len() - 2;
            while table_len + column_len > available {
                if table_len > column_len {
                    table_len -= 1;
                } else {
                    column_len -= 1;
                }
            }
            let table = &table_name[..table_name.floor_char_boundary(table_len)];
            let column = &column_name[..column_name.floor_char_boundary(column_len)];
            let candidate = format!("{table}_{column}_{label}");
            if !occupied(&candidate)
                && !context.constraint_name_exists_in_namespace(identity, &candidate)
            {
                return candidate;
            }
        }
        unreachable!()
    }

    /// Whether a table or inline constraint has this SQL-visible name.
    pub fn has_stored_constraint_name(&self, name: &str) -> bool {
        self.constraint(name).is_some() || self.named_inline_constraints(name).next().is_some()
    }

    pub(crate) fn named_not_null(
        &self,
        column: &ColumnName,
    ) -> Option<&ColumnNullabilityConstraint> {
        if let Some(definition) = self.get_column_def(column)
            && let Some(constraint) = definition.named_not_null()
        {
            return Some(constraint);
        }
        self.constraints
            .values()
            .find_map(|constraint| match constraint {
                Constraint::NotNull(value, true)
                    if value.column_name() == column && value.name().is_some() =>
                {
                    Some(value)
                }
                _ => None,
            })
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

    pub(crate) fn reuses_not_null(&self, constraint: &Constraint) -> bool {
        matches!(constraint, Constraint::NotNull(value, true)
            if self.named_not_null(value.column_name()).is_some_and(|existing|
                existing.accepts_redeclaration(value)))
    }

    pub(crate) fn apply_not_null_constraint(&mut self, constraint: &Constraint) {
        if let Constraint::NotNull(value, true) = constraint
            && value.is_validated()
            && let Some(column) = self.columns.get_column_mut(value.column_name())
        {
            column.set_not_null(Some(true));
        }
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

    pub(crate) fn record_declared_constraint(
        &mut self,
        constraint: &Constraint,
    ) -> Result<(), AnalysisError> {
        let key = if let Some(identity) = constraint.key_identity() {
            identity
        } else if constraint.name().is_empty() {
            // An internal map slot identifies an unnamed declaration; it is never
            // exposed as a fabricated SQL constraint/index name.
            let mut slot = self.constraints.len();
            loop {
                let candidate = format!("<unnamed:{slot}>");
                if !self.constraints.contains_key(candidate.as_str()) {
                    break candidate;
                }
                slot += 1;
            }
        } else {
            constraint.name().to_owned()
        };
        let key = if self.constraints.contains_key(key.as_str())
            && constraint
                .as_check()
                .is_some_and(|check| !check.can_apply())
        {
            format!("<rejected-check:{}>", self.constraints.len())
        } else {
            key
        };
        if self.constraints.contains_key(key.as_str()) {
            return Err(AnalysisError::unexpected_input_error(
                "duplicate constraint name",
            ));
        }
        self.constraints.insert(key.into(), constraint.clone());
        Ok(())
    }
}

#[cfg(test)]
mod test_create_result_and_catalog_retain_composite_and_unnamed_foreign_keys {
    use crate::{
        context::TableInfoRead, names::ColumnName, test_helpers, test_helpers::apply_ownership_sql,
    };

    #[test]
    fn create_result_and_catalog_retain_composite_and_unnamed_foreign_keys()
    -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE a.parent(x integer, y integer, PRIMARY KEY(x,y), UNIQUE(y,x))",
        );
        let pair = apply_ownership_sql(
            context,
            "CREATE TABLE a.child(x integer, y integer, CONSTRAINT fk FOREIGN KEY(y,x) REFERENCES parent(y,x), FOREIGN KEY(x,y) REFERENCES parent, FOREIGN KEY(y,x) REFERENCES parent(y,x))",
        )?;
        let result = pair.ast().as_create_table().unwrap();
        assert_eq!(result.foreign_keys().count(), 3);
        let constraint = result.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.source_columns(),
            &[ColumnName::from("y"), ColumnName::from("x")]
        );
        assert_eq!(
            constraint.target_columns(),
            Some([ColumnName::from("y"), ColumnName::from("x")].as_slice())
        );
        let context = pair.into_context();
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        assert_eq!(child.foreign_keys().count(), 3);
        assert_eq!(
            child
                .foreign_keys()
                .filter(|key| key.name().is_empty())
                .count(),
            2
        );
        assert!(child.foreign_keys().any(|key| key.target_columns()
            == Some([ColumnName::from("x"), ColumnName::from("y")].as_slice())));
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["foreign_key_supporting_index_ambiguous"; 2]
        );
        Ok(())
    }
}

impl CreateTable {
    /// Inspect analyzed table CHECK constraints, including unnamed and rejected definitions.
    pub fn checks(&self) -> impl Iterator<Item = &CheckConstraint> {
        self.constraints.values().filter_map(Constraint::as_check)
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
        for column in &mut self.columns.0 {
            column.remove_named_check(name);
        }
    }

    pub(crate) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.constraints
            .values_mut()
            .filter_map(Constraint::retained_check_mut)
            .chain(self.columns.expressions_mut())
            .chain(self.relation.iter_mut().flat_map(|r| r.expressions_mut()))
    }

    pub(crate) fn table_check_expressions(&self) -> impl Iterator<Item = (&str, &TableExpression)> {
        self.constraints.iter().filter_map(|(name, constraint)| {
            let check = constraint.as_check().filter(|check| check.can_apply())?;
            Some((name.as_str(), check.retained_expression()))
        })
    }

    /// Inspect retained table-level foreign keys, including unnamed declarations.
    ///
    /// Iteration order is unspecified; column order within each key is retained.
    pub fn foreign_keys(&self) -> impl Iterator<Item = &ForeignKeyConstraint> {
        self.constraints
            .values()
            .filter_map(Constraint::as_foreign_key)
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
        self.constraints
            .iter()
            .filter_map(|(identity, constraint)| {
                Some((identity.as_str(), constraint.as_foreign_key()?))
            })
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
        match self.columns.0[column].constraint_mut(constraint) {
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
        self.columns
            .0
            .iter()
            .flat_map(ColumnDefinition::constraints)
            .filter_map(ColumnConstraint::as_foreign_key)
    }

    pub(crate) fn remove_catalog_inline_foreign_key(
        &mut self,
        name: Option<&str>,
        slot: Option<usize>,
    ) -> bool {
        let target = self
            .columns
            .0
            .iter()
            .flat_map(ColumnDefinition::constraints)
            .find(|entry| {
                entry.as_foreign_key().is_some_and(|key| {
                    slot.map_or_else(
                        || key.name() == name,
                        |slot| key.catalog_slot() == Some(slot),
                    )
                })
            })
            .cloned();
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
            .values()
            .map(Constraint::name)
            .filter(|name| !name.is_empty())
            .chain(self.inline_constraint_names().map(|(name, _)| name))
    }

    // Called by SchemaCatalog::store_table before publication. Initial installation
    // and edits that can shift a column or declaration invalidate both position
    // maps. A rename changes only a key, so cloned layers retain their positions.
    pub(crate) fn index_inline_constraints(&mut self) {
        if !self.inline_locations_dirty {
            return;
        }
        self.inline_locations_dirty = false;
        self.inline_locations.clear();
        self.inline_slots.clear();
        for (i, column) in self.columns.0.iter().enumerate() {
            for (j, item) in column.constraints().iter().enumerate() {
                if let Some(key) = item.as_foreign_key()
                    && let Some(slot) = key.catalog_slot()
                {
                    self.inline_slots.insert(slot, (i, j));
                }
                let name = item.catalog_constraint_name();
                if let Some(name) = name {
                    self.inline_locations.insert(name.into(), (i, j));
                }
            }
        }
    }
    pub(crate) fn indexed_inline(&self, name: &ConstraintName) -> Option<&ColumnConstraint> {
        let &(i, j) = self.inline_locations.get(name)?;
        Some(&self.columns.0[i].constraints()[j])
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
        self.columns.0[i].constraint_mut(j).rename_constraint(new)?;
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

impl CreateTable {
    fn inline_constraint_names(&self) -> impl Iterator<Item = (&str, &ColumnConstraint)> {
        self.columns
            .0
            .iter()
            .flat_map(ColumnDefinition::constraints)
            .filter_map(|constraint| {
                let name = constraint.catalog_constraint_name();
                Some((name?, constraint))
            })
    }

    pub(crate) fn named_inline_constraints(
        &self,
        name: &str,
    ) -> impl Iterator<Item = &ColumnConstraint> {
        self.inline_constraint_names()
            .filter_map(move |(key, constraint)| if key == name { Some(constraint) } else { None })
    }

    /// Look up an explicitly named table constraint.
    pub fn constraint(&self, name: &str) -> Option<&Constraint> {
        self.constraints
            .get(name)
            .filter(|constraint| constraint.name() == name)
    }

    pub(crate) fn infer_insert_arbiters(
        &self,
        destination: &TableName,
        columns: &[ColumnName],
    ) -> Vec<InsertArbiter> {
        let mut arbiters = Vec::new();
        for constraint in self.constraints.values() {
            if constraint.matches_unique_columns(columns)
                && !(constraint.is_inline_key() && constraint.name().is_empty())
            {
                arbiters.push(InsertArbiter::table_constraint(destination, constraint));
            }
        }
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

    pub(crate) fn matching_temporal_key(
        &self,
        columns: &[ColumnName],
        primary_only: bool,
    ) -> Option<&str> {
        self.constraints
            .iter()
            .filter(|(_, constraint)| {
                if (primary_only && !constraint.is_primary_key_constraint())
                    || constraint.period_column().is_none()
                    || constraint.period_column() != columns.last()
                {
                    return false;
                }
                let key_columns = constraint.unique_key_columns();
                key_columns.len() == columns.len()
                    && key_columns.iter().all(|column| columns.contains(column))
            })
            .map(|(identity, _)| identity.as_str())
            .min()
    }

    pub(crate) fn retained_primary_key_identity(&self) -> Option<&str> {
        self.constraints
            .iter()
            .find(|(_, key)| key.is_primary_key_constraint())
            .map(|(identity, _)| identity.as_str())
    }

    /// get primary key column names
    #[must_use]
    pub fn primary_key_columns(&self) -> Vec<&ColumnName> {
        if let Some(pk) = self
            .constraints
            .iter()
            .find_map(|(_, c)| c.as_primary_key_constraint())
        {
            pk.keys().iter().collect()
        } else {
            self.columns.inline_primary_key_columns()
        }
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

impl CreateTable {
    pub(crate) fn push_drop_statement(&mut self, drop_table: &DropTable) {
        self.drop_statements.push(drop_table.clone());
    }
}

/// `DROP TABLE` statement
#[derive(Debug, Clone)]
pub struct DropTable {
    plan: Option<ddl::PostgresDropTable>,
    if_exists: bool,
    table_names: Vec<TableName>,
    cascade: bool,
}

impl DropTable {
    /// Create a `DROP TABLE` statement.
    #[must_use]
    pub fn new(table_names: &[TableName], if_exists: bool, cascade: bool) -> Self {
        Self {
            if_exists,
            plan: None,
            table_names: table_names.to_vec(),
            cascade,
        }
    }

    pub(crate) const fn postgres_plan(&self) -> Option<&ddl::PostgresDropTable> {
        self.plan.as_ref()
    }

    /// True when `IF EXISTS` or same meaning specified.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// get target table name.
    pub fn table_names(&self) -> &[TableName] {
        &self.table_names
    }

    /// get cascade
    pub const fn cascade(&self) -> bool {
        self.cascade
    }

    /// get restrict
    pub const fn restrict(&self) -> bool {
        !self.cascade
    }
}

impl CreateTable {
    pub(crate) fn resolve_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        explicit: Option<&[ColumnName]>,
    ) -> Result<(Vec<ColumnName>, bool), AnalysisError> {
        let columns = if let Some(columns) = explicit {
            columns.to_vec()
        } else {
            self.primary_key_columns().into_iter().cloned().collect()
        };
        // SQLite checks parent-key validity when preparing DML, not CREATE TABLE.
        let valid = if context.dialect() == Dialect::postgres() {
            if explicit.is_none() && columns.is_empty() {
                context.report_analysis_problem(
                    AnalysisProblem::foreign_key_referenced_primary_key_missing(requested),
                )?;
                return Ok((columns, false));
            }
            self.check_reference_columns(context, requested, &columns)?
        } else {
            true
        };
        Ok((columns, valid))
    }

    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        self.declared_columns()
            .check_reference_columns(context, requested, columns)
    }
}
impl ColumnCollection {
    pub(crate) fn check_reference_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        columns: &[ColumnName],
    ) -> Result<bool, AnalysisError> {
        let mut valid = true;
        for column in columns {
            if self
                .find_column(column, context.dialect() == Dialect::sqlite())
                .is_none()
            {
                valid = false;
                context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                    requested, column,
                ))?;
            }
        }
        Ok(valid)
    }
}

#[cfg(test)]
mod test_foreign_key_reference_columns {
    use crate::{context::TableInfoRead, test_helpers, test_helpers::apply_ownership_sql};

    #[test]
    fn omitted_reference_columns_require_a_postgres_primary_key() -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE a.parent(id integer)",
        );
        let pair = apply_ownership_sql(
            context,
            "CREATE TABLE a.child(parent_id integer, FOREIGN KEY(parent_id) REFERENCES parent)",
        )?;
        let context = pair.into_context();
        assert_eq!(
            context.problems().len(),
            1,
            "missing primary key must produce a structured diagnostic"
        );
        assert_eq!(
            context.problems()[0].code(),
            "foreign_key_referenced_primary_key_missing"
        );
        assert!(
            context
                .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
                .is_none()
        );
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_foreign_key_source_columns_ignore_ascii_case() -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply_sqlite(
            test_helpers::foreign_keys_sqlite_context(),
            "CREATE TABLE parent(id PRIMARY KEY)",
        );
        let sql =
            r#"CREATE TABLE child("ID", CONSTRAINT fk FOREIGN KEY("id") REFERENCES parent(id))"#;
        let context = test_helpers::foreign_keys_apply_sqlite(context, sql);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("main", "child").full_name())
            .unwrap();
        assert!(
            child
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .reference_validation_passed()
        );
        let oracle = ::rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch("CREATE TABLE parent(id PRIMARY KEY)")?;
        oracle.execute_batch(sql)?;
        Ok(())
    }
}

impl CreateTable {
    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
    ) -> Result<(), AnalysisError> {
        let owned = owner == change.table().full_name();
        for (identity, constraint) in &self.constraints {
            constraint.collect_drop_dependencies(context, change, owner, identity, owned)?;
        }
        for column in &self.columns.0 {
            column.collect_drop_dependencies(context, change, owner, owned)?;
        }
        Ok(())
    }
}
