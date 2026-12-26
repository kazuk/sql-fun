//! Foreign-table binding and catalog publication decisions.
mod alter;
pub(in crate::sem) use self::alter::ActionResult;
pub use self::alter::{
    AlterForeignTable, ForeignAction, ForeignActions, ForeignAlterProblem, ForeignOperation,
    ForeignOptionChange,
};
use crate::{
    ast::{ColumnConstraint as AstConstraint, FdwOption, ForeignTable},
    catalog_objects::Table,
    context::{ForeignServerId, ParseContext, dependency::DependencyIdentity},
    names::{AliasName, ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckConstraint, ColumnCollection, ColumnDefinition,
        ColumnRename, Constraint, ConstraintNames, CreateSequence, Kind, OwnerSpecification,
        PartitionChange, ScalarAnalysisContext, SemScalarExpr, SemanticVisitor, SourcePathWithSpan,
        TablePartitionBound, TriggerReferences, TypeStorage,
        create_table::{GeneratedSequences, InheritedDeclarations, Relation},
    },
};
use ::indexmap::IndexMap;
use std::{
    borrow::Cow,
    sync::atomic::{AtomicU64, Ordering},
};

/// Stable identity within an in-memory catalog lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignTableId(u64);
impl ForeignTableId {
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
                .expect("foreign table identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// A foreign table references a server absent from the effective catalog.
#[derive(Clone, Debug, thiserror::Error)]
#[error("server {0} does not exist")]
pub struct MissingForeignServer(String);

impl MissingForeignServer {
    /// Name written in the SERVER clause.
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// An analyzed foreign table definition for catalog publication.
#[derive(Debug, Clone)]
pub struct ForeignTableDefinition {
    id: ForeignTableId,
    name: FullName,
    server: Result<ForeignServerId, MissingForeignServer>,
    columns: ColumnCollection,
    parents: Vec<DependencyIdentity>,
    inherited: InheritedDeclarations,
    inherited_alter_sources: Vec<SourcePathWithSpan>,
    like_sources: Vec<DependencyIdentity>,
    sequences: Vec<CreateSequence>,
    checks: ForeignChecks,
    options: Vec<FdwOption>,
    owner: Option<OwnerSpecification>,
    storage: Vec<(ColumnName, TypeStorage)>,
    triggers: TriggerReferences,
    partition: Option<Box<Relation>>,
    column_options: ForeignColumnOptions,
}
impl ForeignTableDefinition {
    pub(crate) fn record_inherited_alter(&mut self, source: &SourcePathWithSpan) {
        source.append_distinct(&mut self.inherited_alter_sources);
    }
    pub(crate) fn inherited_alter_sources(&self) -> &[SourcePathWithSpan] {
        &self.inherited_alter_sources
    }

    pub(crate) const fn origins(&self) -> &InheritedDeclarations {
        &self.inherited
    }
    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.inherited.clone_from(origins);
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
            check.walk(&mut self.destination_row(None))?;
            self.checks.items.push(check);
        }
        self.partition = change.membership();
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
    /// Directly associated triggers.
    pub const fn triggers(&self) -> &TriggerReferences {
        &self.triggers
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.triggers.associate(name);
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.triggers.dissociate(name);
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
        &self.checks.items
    }
    pub(crate) fn rename_check(&mut self, position: usize, new: &ConstraintName) {
        self.inherited.rename_check(
            &ConstraintName::from(self.checks.items[position].name()),
            new,
        );
        self.checks.items[position].rename_constraint(new);
    }
    /// Foreign server options declared for this relation.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
    #[cfg(test)]
    pub(crate) fn column_option_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.column_options.0.keys()
    }
    /// Options for one column, empty when no options are declared.
    pub fn column_options(&self, name: &ColumnName) -> &[FdwOption] {
        self.column_options.for_column(name)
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

/// Completed CREATE FOREIGN TABLE outcome.
#[derive(Debug, Clone)]
pub enum CreateForeignTable {
    /// Ready for publication.
    Apply(Box<ForeignTableDefinition>),
    /// Existing relation retained.
    Skip(FullName),
    /// Invalid declaration with its reported reason.
    Reject(Box<ForeignTableDefinition>, Vec<String>),
}
impl CreateForeignTable {
    /// The definition to publish, if any.
    pub fn definition(&self) -> Option<&ForeignTableDefinition> {
        if let Self::Apply(table) = self {
            Some(table)
        } else {
            None
        }
    }
    /// Completed binding outcomes, including declarations rejected before publication.
    pub fn analyzed_definition(&self) -> Option<&ForeignTableDefinition> {
        match self {
            Self::Apply(table) | Self::Reject(table, _) => Some(table),
            Self::Skip(_) => None,
        }
    }
    pub(crate) fn analyze(
        ast: &ForeignTable,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        if ast.is_partition() {
            todo!("foreign partitions (#1645)")
        }
        let name = context.creation_name(&FullName::from_identifier_parts(ast.name())?, false)?;
        if ast.if_not_exists() && context.object_kind(&name).is_some() {
            return Ok(Self::Skip(name));
        }
        let permitted =
            context.permits_relation_creation(&name, Kind::ForeignTable, false, false)?;
        let server = context
            .foreign_server(ast.server())
            .map(|binding| binding.id())
            .ok_or_else(|| MissingForeignServer(ast.server().to_owned()));
        let mut failures = Vec::new();
        if let Err(missing) = &server {
            failures.push(missing.to_string());
        }
        for options in
            std::iter::once(ast.options()).chain(ast.elements().iter().map(|e| e.fdw_options()))
        {
            failures.extend(
                FdwOption::duplicate_names(options).map(|key| format!("duplicate option {key}")),
            );
        }
        let mut table = ForeignTableDefinition {
            id: ForeignTableId::allocate(),
            name: name.clone(),
            server,
            columns: ColumnCollection::default(),
            parents: vec![],
            inherited: InheritedDeclarations::default(),
            inherited_alter_sources: Vec::new(),
            like_sources: vec![],
            sequences: vec![],
            checks: ForeignChecks::default(),
            options: ast.options().to_vec(),
            owner: None,
            storage: Vec::new(),
            triggers: Default::default(),
            partition: None,
            column_options: ForeignColumnOptions::default(),
        };
        table.resolve_columns(ast, context, &mut failures)?;
        table.resolve_checks(ast, context, &mut failures)?;
        if !table.columns.declarations_can_apply() && failures.is_empty() {
            failures.push("invalid column or constraint".into());
        }
        for reason in &failures {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                &format!("invalid foreign table {name}: {reason}"),
            ))?;
        }
        if !permitted {
            failures.push("name conflict".into());
        }
        if !failures.is_empty() {
            return Ok(Self::Reject(Box::new(table), failures));
        }
        Ok(Self::Apply(Box::new(table)))
    }
}

impl ForeignTableDefinition {
    fn resolve_columns(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
        failures: &mut Vec<String>,
    ) -> Result<(), AnalysisError> {
        let target = TableName::from(self.name.clone());
        let mut sequences = GeneratedSequences::default();
        let mut declared = ColumnCollection::default();
        let mut inherited = ColumnCollection::default();
        let overrides = ast
            .elements()
            .iter()
            .filter_map(|e| e.column())
            .filter(|c| {
                c.constraints()
                    .iter()
                    .any(|constraint| matches!(constraint.constraint(), AstConstraint::Default(_)))
            })
            .map(|c| ColumnName::from(c.name().as_str()))
            .collect::<Vec<_>>();
        for parent in ast.parents() {
            failures.extend(self.copy_source(context, parent, None, &mut inherited, &overrides)?);
        }
        self.checks.finish_inheritance();
        for element in ast.elements() {
            if let Some(like) = element.like_clause() {
                failures.extend(self.copy_source(
                    context,
                    like.source(),
                    Some(like.options()),
                    &mut declared,
                    &[],
                )?);
            }
            let Some(column) = element.column() else {
                continue;
            };
            let name = ColumnName::from(column.name().as_str());
            self.column_options.record(&name, element.fdw_options());
            if GeneratedSequences::integer_for_ast_column(column, context).is_some() {
                declared.push(&ColumnDefinition::from_ast_serial(
                    column,
                    context,
                    &target,
                    false,
                    &mut sequences,
                )?);
                continue;
            }
            if !sequences.stage_identity(context, &target, false, column)? {
                failures.push("invalid identity sequence".into());
            }
            let ty = ColumnDefinition::type_from_ast(column, context, &target, &name)?;
            let mut definition =
                ColumnDefinition::new(&Some(name.clone()), ty.as_ref(), column.not_null(), &[]);
            ColumnDefinition::retain_ast_declaration(column, context, &mut definition)?;
            if ty.is_none() {
                definition.reject_declaration();
                failures.push(format!("invalid foreign column {name}"));
            }
            declared.push(&definition);
        }
        failures.extend(sequences.foreign_name_conflict(context, &self.name)?);
        self.sequences = sequences.into_foreign_sequences(self.id);
        self.inherited = InheritedDeclarations::from_columns(&inherited, &declared);
        for check in self.checks.items.iter().take(self.checks.inherited) {
            self.inherited
                .inherit_check(&ConstraintName::from(check.name()));
        }
        inherited.merge_foreign_declarations(declared, &overrides, failures);
        self.columns = inherited;
        self.resolve_column_constraints(ast, context, &target, failures)?;
        self.resolve_not_null(ast, &target, failures);
        Ok(())
    }
    fn resolve_column_constraints(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
        target: &TableName,
        failures: &mut Vec<String>,
    ) -> Result<(), AnalysisError> {
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            target,
            None,
        );
        for syntax in ast.elements().iter().filter_map(|e| e.column()) {
            let name = ColumnName::from(syntax.name().as_str());
            let column = self.columns.get_column_mut(&name).expect("declared column");
            if !column.resolve_foreign_constraints(syntax, context, target, &name, &scope)? {
                failures.push(format!("invalid constraint on {name}"));
            }
        }
        Ok(())
    }
    fn resolve_not_null(
        &mut self,
        ast: &ForeignTable,
        target: &TableName,
        failures: &mut Vec<String>,
    ) {
        for constraint in ast
            .elements()
            .iter()
            .filter_map(|e| e.constraint())
            .filter(|c| !c.is_check())
        {
            if !matches!(
                constraint.constraint(),
                AstConstraint::Nullability(true, ..)
            ) {
                failures.push("unsupported foreign table constraint".into());
                continue;
            }
            let keys = Constraint::columns_from_ast(constraint);
            let [key] = keys.as_slice() else {
                failures.push("invalid NOT NULL constraint".into());
                continue;
            };
            let Some(column) = self.columns.get_column_mut(key) else {
                failures.push(format!("unknown column {key}"));
                continue;
            };
            column.apply_attribute_nullability(target, true);
        }
    }
    fn copy_source(
        &mut self,
        context: &impl ParseContext,
        parts: &[String],
        options: Option<u32>,
        columns: &mut ColumnCollection,
        overrides: &[ColumnName],
    ) -> Result<Option<String>, AnalysisError> {
        let requested = FullName::from_identifier_parts(parts)?;
        let Some(key) = context.resolve_relation_name(&requested) else {
            return Ok(Some(format!("relation {requested} does not exist")));
        };
        if options.is_some()
            && let Some(view) = context.get_view_impl(&key)
        {
            self.like_sources.push(DependencyIdentity::View(view.id()));
            for name in view.result_columns().names() {
                if let Some(column) = view.get_column_def(&name) {
                    columns.push(&column.foreign_copy(Some(0)));
                }
            }
            return Ok(None);
        }
        let effective;
        let constraints;
        let (id, source, checks) = if let Some(table) = context.get_table_impl(&key) {
            effective = table.effective_columns(context);
            constraints = table.effective_constraints(context)?;
            (
                DependencyIdentity::Table(table.id()),
                effective.as_ref(),
                constraints
                    .iter()
                    .filter_map(|c| c.as_check())
                    .collect::<Vec<_>>(),
            )
        } else if let Some(table) = context.foreign_table(&key) {
            (
                DependencyIdentity::ForeignTable(table.id()),
                table.columns(),
                table.checks().iter().collect(),
            )
        } else {
            return Ok(Some(format!("invalid source {key}")));
        };
        if options.is_none() {
            if self.parents.contains(&id) {
                return Ok(Some(format!("duplicate parent {key}")));
            }
            self.parents.push(id);
        } else {
            self.like_sources.push(id);
        }
        self.checks.copy_from(source, checks, options);
        Ok(columns.copy_foreign_columns(source, options, overrides))
    }
    fn resolve_checks(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
        failures: &mut Vec<String>,
    ) -> Result<(), AnalysisError> {
        let target = TableName::from(self.name.clone());
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            &target,
            None,
        );
        for element in ast.elements() {
            if let Some(constraint) = element.constraint() {
                if !constraint.is_check() {
                    continue;
                }
                self.checks.items.push(CheckConstraint::from_ast_expression(
                    constraint, context, &scope, false,
                )?);
            }
            if let Some(column) = element.column() {
                for check in column.constraints().iter().filter(|c| c.is_check()) {
                    self.checks.items.push(CheckConstraint::from_ast_expression(
                        check, context, &scope, false,
                    )?);
                }
            }
        }
        let mut problems = Vec::new();
        self.bind_expressions(context, &mut problems, None)?;
        failures.extend(problems.iter().map(ToString::to_string));
        Ok(())
    }

    pub(in crate::sem) fn destination_row<'a>(
        &self,
        rename: Option<&'a ColumnRename>,
    ) -> DestinationRow<'a> {
        DestinationRow {
            rename,
            id: self.id,
            alias: AliasName::from(self.name.name().as_str()),
            columns: self.columns.check_scope_columns(),
            valid: true,
        }
    }

    fn bind_expressions(
        &mut self,
        context: &mut impl ParseContext,
        failures: &mut Vec<ForeignAlterProblem>,
        rename: Option<&ColumnRename>,
    ) -> Result<(), AnalysisError> {
        let mut row = self.destination_row(rename);
        for check in &mut self.checks.items {
            check.bind_foreign_row();
            row.valid = true;
            check.walk(&mut row)?;
            if !row.valid {
                check.disallow();
            }
        }
        for expr in self.columns.expressions_mut() {
            row.valid = true;
            expr.edit().walk(&mut row)?;
            if !row.valid {
                failures.push(ForeignAlterProblem::expression());
            }
        }
        self.validate_generated_columns(context, failures)?;
        self.checks.merge_and_validate(failures);
        Ok(())
    }

    fn validate_generated_columns(
        &mut self,
        context: &impl ParseContext,
        failures: &mut Vec<ForeignAlterProblem>,
    ) -> Result<(), AnalysisError> {
        let mut invalid = Vec::new();
        for (name, column) in self.columns.named_columns() {
            if let Some(generated) = column.generated_constraint() {
                let mut validation = GenerationScope {
                    columns: &self.columns,
                    context,
                    valid: true,
                };
                generated.expression().visit(&mut validation)?;
                if !validation.valid || !column.accepts_expression(context, generated.expression())
                {
                    invalid.push(name.clone());
                }
            }
        }
        for name in invalid {
            self.columns
                .get_column_mut(&name)
                .expect("generated column")
                .reject_declaration();
            failures.push(ForeignAlterProblem::generation(&name));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ForeignServerInfoRead, ForeignTableInfoRead, SequenceInfoRead,
            TableInfoRead, TypeInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName},
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_context, schema_postgres},
    };

    #[test]
    fn partition_source_is_available_before_foreign_dispatch() -> testresult::TestResult {
        use crate::{
            ast::StatementNode, sem::create_table::InheritedRow, test_helpers::ownership_statement,
        };
        let mut context = schema_postgres(
            "CREATE TABLE p(i integer NOT NULL CHECK(i IS NOT NULL)) PARTITION BY LIST(i);",
            ownership_context(),
        )?;
        let StatementNode::ForeignTable(ast) = ownership_statement(
            "CREATE FOREIGN TABLE f PARTITION OF p FOR VALUES IN (1) SERVER srv",
        )?
        else {
            panic!("foreign table")
        };
        let row = InheritedRow::resolve(ast.extras(), false, &[], &mut context)?;
        assert!(row.relation().valid());
        let parent = context
            .get_table_impl(&FullName::with_schema("public", "p"))
            .unwrap();
        assert_eq!(
            row.relation().parent_ids(),
            [DependencyIdentity::Table(parent.id())]
        );
        assert_eq!(row.columns().names(), [ColumnName::from("i")]);
        assert_eq!(row.checks().len(), 1);
        assert!(row.constraints().is_empty());
        assert_eq!(row.relation().bound_values().count(), 1);
        assert!(
            context
                .foreign_table(&FullName::with_schema("public", "f"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn rejected_serial_retains_bindings_without_publishing_objects() -> testresult::TestResult {
        use crate::sem::{CreateForeignTable, SemAst};
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER srv FOREIGN DATA WRAPPER w;",
            test_helpers::serial_context(),
        )?;
        let result = apply_ownership_sql(
            context,
            "CREATE FOREIGN TABLE f(id serial PRIMARY KEY, extra integer,
              bad integer GENERATED ALWAYS AS (bad) STORED,
              good integer GENERATED ALWAYS AS (extra) STORED,
              UNIQUE(extra), UNIQUE(id), CHECK(extra), CHECK(id),
              CONSTRAINT c CHECK(extra IS NULL), CONSTRAINT c CHECK(id IS NULL),
              CHECK(extra IS NOT NULL)
            ) SERVER srv",
        )?;
        let SemAst::CreateForeignTable(statement) = result.ast() else {
            panic!("foreign statement")
        };

        assert!(statement.definition().is_none());
        let table = statement.analyzed_definition().unwrap();
        assert_eq!(
            table.server().unwrap(),
            result.context().foreign_server("srv").unwrap().id()
        );
        assert_eq!(
            table.columns().names(),
            ["id", "extra", "bad", "good"].map(ColumnName::from)
        );
        assert!(!table.columns().get_at(0).unwrap().declaration_can_apply());
        let CreateForeignTable::Reject(_, failures) = statement.as_ref() else {
            panic!("expected rejected foreign table")
        };
        assert_eq!(
            failures
                .iter()
                .filter(|s| s.contains("unsupported foreign"))
                .count(),
            2
        );
        assert!(!table.columns().get_at(2).unwrap().declaration_can_apply());
        let good = table.columns().get_at(3).unwrap();
        assert!(good.declaration_can_apply());
        assert!(matches!(good.generated_constraint().unwrap().expression(),
            crate::sem::SemScalarExpr::ColumnRef(crate::sem::ColumnReferenceExpr::ForeignColumn(id, _)) if *id == table.id()));
        assert_eq!(
            table
                .checks()
                .iter()
                .map(crate::sem::CheckConstraint::can_apply)
                .collect::<Vec<_>>(),
            [false, false, true, false, true]
        );
        let catalog = result.context();
        assert!(catalog.foreign_table(table.name()).is_none());
        assert!(catalog.get_type_impl(table.name()).is_none());
        assert!(
            catalog
                .get_sequence_impl(&FullName::with_schema("public", "f_id_seq"))
                .is_none()
        );
        assert!(
            catalog
                .dependency_targets(&DependencyIdentity::ForeignTable(table.id()))
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn rejected_check_keeps_bound_row_and_expression() -> testresult::TestResult {
        use crate::sem::SemAst;
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER srv FOREIGN DATA WRAPPER w;",
            ownership_context(),
        )?;
        let result = apply_ownership_sql(
            context,
            "CREATE FOREIGN TABLE invalid_check(id integer, CHECK (id)) SERVER srv",
        )?;
        let SemAst::CreateForeignTable(statement) = result.ast() else {
            panic!("foreign statement")
        };
        assert!(statement.definition().is_none());
        let table = statement.analyzed_definition().unwrap();
        let [check] = table.checks() else {
            panic!("one retained check")
        };
        assert!(!check.can_apply());
        assert!(check.expression().get_type().is_some());
        assert!(result.context().foreign_table(table.name()).is_none());
        Ok(())
    }

    #[test]
    fn like_retains_source_identity_without_parent_dependency() -> testresult::TestResult {
        let context=schema_postgres("
CREATE FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE TABLE original(i integer NOT NULL, g integer GENERATED ALWAYS AS (i) STORED);
CREATE FOREIGN TABLE copied(first_col integer,LIKE original INCLUDING ALL,last_col integer) SERVER srv;
",test_helpers::column_attributes_context("18"))?;
        let original = context
            .get_table_impl(&FullName::with_schema("public", "original"))
            .unwrap();
        let table = context
            .foreign_table(&FullName::with_schema("public", "copied"))
            .unwrap();
        let source = DependencyIdentity::Table(original.id());
        assert_eq!(table.like_sources(), std::slice::from_ref(&source));
        assert!(
            !context
                .dependency_targets(&DependencyIdentity::ForeignTable(table.id()))
                .contains(&source)
        );
        assert_eq!(
            table.columns().names(),
            ["first_col", "i", "g", "last_col"].map(ColumnName::from)
        );
        let generated = table
            .columns()
            .get_column_def(&ColumnName::from("g"))
            .unwrap()
            .generated_constraint()
            .unwrap();
        assert!(matches!(generated.expression(),
            crate::sem::SemScalarExpr::ColumnRef(reference @ crate::sem::ColumnReferenceExpr::ForeignColumn(id, _))
                if *id == table.id() && reference.get_column_name() == &ColumnName::from("i")));
        Ok(())
    }

    #[test]
    fn rejection_and_skip_do_not_change_bindings() -> testresult::TestResult {
        let mut context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER wrapper; CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;",
            ownership_context(),
        )?;
        for sql in [
            "CREATE FOREIGN TABLE broken(i integer) SERVER missing",
            "CREATE FOREIGN TABLE f(i integer) SERVER srv",
            "CREATE FOREIGN TABLE IF NOT EXISTS f(j text) SERVER missing",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert_eq!(context.problems().len(), 1);
        let rejected = FullName::with_schema("public", "broken");
        assert!(context.foreign_table(&rejected).is_none());
        assert!(context.get_type_impl(&rejected).is_none());
        let table = context
            .foreign_table(&FullName::with_schema("public", "f"))
            .unwrap();
        assert_eq!(
            table.server().unwrap(),
            context.foreign_server("srv").unwrap().id()
        );
        assert_eq!(table.columns().names(), [ColumnName::from("i")]);
        Ok(())
    }
}

/// Rebind references in copied expressions to the completed destination row.
pub(in crate::sem) struct DestinationRow<'a> {
    rename: Option<&'a ColumnRename>,
    id: ForeignTableId,
    alias: AliasName,
    columns: ColumnCollection,
    valid: bool,
}
impl crate::sem::SemanticVisitorMut for DestinationRow<'_> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.valid = false;
    }
    fn expression(&mut self, expr: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        use crate::sem::{ColumnReferenceExpr, SemScalarExpr, scalar_expr::SubQueryColumnRef};
        if let SemScalarExpr::ColumnRef(reference) = expr {
            let mut name = reference.get_column_name();
            if let Some(rename) = self.rename
                && rename.requested() == name
            {
                name = rename.destination();
            }
            let definition = self.columns.get_column_def(name);
            self.valid &= definition.is_some() && reference.get_column_def().is_some();
            *reference = ColumnReferenceExpr::ForeignColumn(
                self.id,
                SubQueryColumnRef::new(&self.alias, name, definition, false),
            );
        }
        self.valid &= expr.check_references_resolved() && !matches!(expr, SemScalarExpr::Param(_));
        Ok(())
    }
}

struct GenerationScope<'a, C> {
    columns: &'a ColumnCollection,
    context: &'a C,
    valid: bool,
}
impl<C: ParseContext> SemanticVisitor for GenerationScope<'_, C> {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.valid = false;
    }
    fn expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        self.valid &= expression.permits_schema_default(self.context);
        if let SemScalarExpr::ColumnRef(reference) = expression {
            self.valid &= self
                .columns
                .get_column_def(reference.get_column_name())
                .is_some_and(|column| !column.has_generation());
        }
        Ok(())
    }
}

/// Keep inherited checks separate until expression references use the destination row.
#[derive(Clone, Debug, Default)]
struct ForeignChecks {
    items: Vec<CheckConstraint>,
    inherited: usize,
}
impl ForeignChecks {
    const fn finish_inheritance(&mut self) {
        self.inherited = self.items.len();
    }
    fn copy_from(
        &mut self,
        source: &ColumnCollection,
        checks: Vec<&CheckConstraint>,
        options: Option<u32>,
    ) {
        if options.is_some_and(|mask| mask & 4 == 0) {
            return;
        }
        self.items.extend(
            checks
                .into_iter()
                .filter(|check| options.is_some() || !check.no_inherit())
                .cloned(),
        );
        for (_, column) in source.named_columns() {
            self.items.extend(
                column
                    .constraints()
                    .iter()
                    .filter_map(|c| c.as_check())
                    .filter(|check| options.is_some() || !check.no_inherit())
                    .map(CheckConstraint::from_foreign_inline),
            );
        }
    }
    fn merge_and_validate(&mut self, failures: &mut Vec<ForeignAlterProblem>) {
        let mut names = ConstraintNames::default();
        let mut duplicates = Vec::new();
        for index in 0..self.items.len() {
            let check = &self.items[index];
            if !check.can_apply() {
                failures.push(ForeignAlterProblem::invalid_check(index + 1));
                continue;
            }
            if names.reserve(check.name()) {
                continue;
            }
            if index >= self.inherited
                || !self.items[..index]
                    .iter()
                    .any(|prior| prior.same_inherited_check(check))
            {
                self.items[index].disallow();
                failures.push(ForeignAlterProblem::conflicting_check(index + 1));
                continue;
            }
            duplicates.push(index);
        }
        for index in duplicates.into_iter().rev() {
            self.items.remove(index);
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ForeignColumnOptions(IndexMap<ColumnName, Vec<FdwOption>>);

impl ForeignColumnOptions {
    fn for_column(&self, name: &ColumnName) -> &[FdwOption] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }
    fn record(&mut self, name: &ColumnName, options: &[FdwOption]) {
        if !options.is_empty() {
            self.0.insert(name.clone(), options.to_vec());
        }
    }
    fn get_or_insert(&mut self, column: &ColumnName) -> &mut Vec<FdwOption> {
        self.0.entry(column.clone()).or_default()
    }
    fn rename(&mut self, rename: &ColumnRename) {
        if let Some(index) = self.0.get_index_of(rename.requested()) {
            self.0
                .replace_index(index, rename.destination().clone())
                .expect("validated column rename");
        }
    }
    fn remove(&mut self, names: &[ColumnName]) {
        for name in names {
            self.0.shift_remove(name);
        }
    }
    fn remove_empty(&mut self, column: &ColumnName) {
        if self.0.get(column).is_some_and(Vec::is_empty) {
            self.0.shift_remove(column);
        }
    }
}

#[cfg(test)]
mod test_column_options_keep_order_across_rename_and_removal {
    use crate::{
        context::ForeignTableInfoRead,
        names::{ColumnName, FullName},
        test_helpers::foreign_schema,
    };
    #[test]
    fn column_options_keep_order_across_rename_and_removal() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE FOREIGN TABLE f(i integer OPTIONS (field 'original'),
                 k integer OPTIONS (field 'k'),
                 z integer OPTIONS (field 'z'),
                 retained text OPTIONS (field 'last')) SERVER srv;
             ALTER FOREIGN TABLE f RENAME COLUMN i TO n;
             ALTER FOREIGN TABLE f ALTER COLUMN n OPTIONS (SET field 'updated');
             ALTER FOREIGN TABLE f ALTER COLUMN k OPTIONS (DROP field);
             ALTER FOREIGN TABLE f DROP COLUMN z;",
        )?;
        let key = FullName::with_schema("public", "f");
        let table = context.foreign_table(&key).unwrap();
        assert_eq!(
            table
                .column_option_names()
                .map(ColumnName::as_str)
                .collect::<Vec<_>>(),
            ["n", "retained"]
        );
        assert_eq!(
            table.column_options(&ColumnName::from("n"))[0].value(),
            "updated"
        );
        Ok(())
    }
}
