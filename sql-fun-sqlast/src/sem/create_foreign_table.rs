//! Foreign-table binding and catalog publication decisions.
use crate::names::AliasName;
use crate::sem::{Constraint, CreateSequence, Kind, SemScalarExpr};
use crate::{
    ast::{ColumnConstraint as AstConstraint, FdwOption, ForeignTable},
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CheckConstraint, ColumnCollection, ColumnDefinition,
        ForeignServerDefinition, ScalarAnalysisContext, create_table::GeneratedSequences,
        traversal::SemanticVisitor,
    },
};
use std::{
    borrow::Cow,
    sync::atomic::{AtomicU64, Ordering},
};

/// Stable identity within an in-memory catalog lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignTableId(u64);
impl ForeignTableId {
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

/// An independently stored foreign relation.
#[derive(Debug, Clone)]
pub struct ForeignTableDefinition {
    id: ForeignTableId,
    name: FullName,
    server: ForeignServerDefinition,
    columns: ColumnCollection,
    parents: Vec<DependencyIdentity>,
    like_sources: Vec<DependencyIdentity>,
    sequences: Vec<CreateSequence>,
    checks: Vec<CheckConstraint>,
    options: Vec<FdwOption>,
    column_options: Vec<(ColumnName, Vec<FdwOption>)>,
}
impl ForeignTableDefinition {
    /// Logical relation identity.
    pub const fn id(&self) -> ForeignTableId {
        self.id
    }
    /// Qualified catalog key.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// Resolved server and wrapper.
    pub const fn server(&self) -> &ForeignServerDefinition {
        &self.server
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
        &self.checks
    }
    /// Foreign server options declared for this relation.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
    /// Explicit column option lists.
    pub fn column_options(&self) -> &[(ColumnName, Vec<FdwOption>)] {
        &self.column_options
    }
    pub(crate) fn visit_references(
        &self,
        v: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        self.columns.visit_references(v)?;
        for check in &self.checks {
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
    Reject(FullName, String),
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
    fn reject(
        context: &mut impl ParseContext,
        name: FullName,
        reason: String,
    ) -> Result<Self, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::query_analysis(
            sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
            &format!("invalid foreign table {name}: {reason}"),
        ))?;
        Ok(Self::Reject(name, reason))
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
        if !context.permits_relation_creation(&name, Kind::ForeignTable, false, false)? {
            return Ok(Self::Reject(name, "name conflict".into()));
        }
        let Some(server) = context.foreign_server(ast.server()).cloned() else {
            return Self::reject(
                context,
                name,
                format!("server {} does not exist", ast.server()),
            );
        };
        for options in
            std::iter::once(ast.options()).chain(ast.elements().iter().map(|e| e.fdw_options()))
        {
            if let Some(key) = FdwOption::duplicate_names(options).next() {
                return Self::reject(context, name, format!("duplicate option {key}"));
            }
        }
        let mut table = ForeignTableDefinition {
            id: ForeignTableId::allocate(),
            name: name.clone(),
            server,
            columns: ColumnCollection::default(),
            parents: vec![],
            like_sources: vec![],
            sequences: vec![],
            checks: vec![],
            options: ast.options().to_vec(),
            column_options: vec![],
        };
        if let Some(error) = table.resolve_columns(ast, context)? {
            return Self::reject(context, name, error);
        }
        if !table.resolve_checks(ast, context)? || !table.columns.declarations_can_apply() {
            return Self::reject(context, name, "invalid column or constraint".into());
        }
        Ok(Self::Apply(Box::new(table)))
    }
}

impl ForeignTableDefinition {
    fn resolve_columns(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        let target = TableName::from(self.name.clone());
        let mut sequences = GeneratedSequences::default();
        let mut columns = Vec::new();
        let overrides = ast
            .elements()
            .iter()
            .filter_map(|element| element.column())
            .filter(|column| {
                column
                    .constraints()
                    .iter()
                    .any(|c| matches!(c.constraint(), AstConstraint::Default(_)))
            })
            .map(|column| ColumnName::from(column.name().as_str()))
            .collect::<Vec<_>>();
        for parent in ast.parents() {
            if let Some(error) =
                self.copy_source(context, parent, None, &mut columns, &overrides)?
            {
                return Ok(Some(error));
            }
        }
        let inherited = columns.len();
        let mut explicit = std::collections::HashSet::new();
        for element in ast.elements() {
            if let Some(like) = element.like_clause()
                && let Some(error) = self.copy_source(
                    context,
                    like.source(),
                    Some(like.options()),
                    &mut columns,
                    &[],
                )?
            {
                return Ok(Some(error));
            }
            let Some(column) = element.column() else {
                continue;
            };
            let name = ColumnName::from(column.name().as_str());
            if !explicit.insert(name.clone()) {
                return Ok(Some(format!("duplicate column {name}")));
            }
            if !element.fdw_options().is_empty() {
                self.column_options
                    .push((name.clone(), element.fdw_options().to_vec()));
            }
            if GeneratedSequences::integer_for_ast_column(column, context).is_some() {
                columns.push(ColumnDefinition::from_ast_serial(
                    column,
                    context,
                    &target,
                    false,
                    &mut sequences,
                )?);
                continue;
            }
            if !sequences.stage_identity(context, &target, false, column)? {
                return Ok(Some("invalid identity sequence".into()));
            }
            let ty = ColumnDefinition::type_from_ast(column, context, &target, &name)?;
            let mut definition =
                ColumnDefinition::new(&Some(name.clone()), ty.as_ref(), column.not_null(), &[]);
            ColumnDefinition::retain_ast_declaration(column, context, &mut definition)?;
            if ty.is_none() {
                return Ok(Some(format!("invalid foreign column {name}")));
            }
            if let Some(prior) = columns[..inherited]
                .iter_mut()
                .find(|c| c.name().as_ref() == Some(&name))
            {
                if prior.get_type() != definition.get_type()
                    || prior.declaration_collation() != definition.declaration_collation()
                {
                    return Ok(Some(format!("incompatible inherited column {name}")));
                }
                if overrides.contains(&name) {
                    prior.replace_default(None);
                }
            } else {
                columns.push(definition);
            }
        }
        self.columns = ColumnCollection::new(columns);
        self.sequences = sequences.into_foreign_sequences(self.id);
        self.validate_declarations(ast, context, &target)
    }

    fn validate_declarations(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
        target: &TableName,
    ) -> Result<Option<String>, AnalysisError> {
        let mut sequence_names = std::collections::HashSet::new();
        for seq in &self.sequences {
            if seq.name() == &self.name
                || !sequence_names.insert(seq.name())
                || !context.permits_relation_creation(seq.name(), Kind::sequence(), false, false)?
            {
                return Ok(Some(format!("conflicting sequence {}", seq.name())));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for name in self.columns.names() {
            if !seen.insert(name.clone()) {
                return Ok(Some(format!("duplicate column {name}")));
            }
        }
        self.resolve_column_constraints(ast, context, target)
    }
    fn resolve_column_constraints(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
        target: &TableName,
    ) -> Result<Option<String>, AnalysisError> {
        let scope = ScalarAnalysisContext::declared_columns(
            Cow::Owned(self.columns.check_scope_columns()),
            target,
            None,
        );
        for syntax in ast.elements().iter().filter_map(|e| e.column()) {
            if GeneratedSequences::integer_for_ast_column(syntax, context).is_some() {
                continue;
            }
            let name = ColumnName::from(syntax.name().as_str());
            let column = self.columns.get_column_mut(&name).expect("declared column");
            let required = column.is_not_null() == Some(true);
            ColumnDefinition::resolve_constraints_in(
                syntax,
                context,
                target,
                &name,
                column,
                Some(&scope),
            )?;
            if !column.permits_foreign_declaration() {
                return Ok(Some(format!("invalid constraint on {name}")));
            }
            if required || column.has_identity() {
                column.set_not_null(Some(true));
            }
            column.validate_added_default(context, target)?;
        }
        self.resolve_not_null(ast, target)
    }
    fn resolve_not_null(
        &mut self,
        ast: &ForeignTable,
        target: &TableName,
    ) -> Result<Option<String>, AnalysisError> {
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
                return Ok(Some("unsupported foreign table constraint".into()));
            }
            let keys = Constraint::columns_from_ast(constraint);
            let [key] = keys.as_slice() else {
                return Ok(Some("invalid NOT NULL constraint".into()));
            };
            let Some(column) = self.columns.get_column_mut(key) else {
                return Ok(Some(format!("unknown column {key}")));
            };
            column.apply_attribute_nullability(target, true);
        }
        Ok(None)
    }
    fn copy_source(
        &mut self,
        context: &impl ParseContext,
        parts: &[String],
        options: Option<u32>,
        columns: &mut Vec<ColumnDefinition>,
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
                    columns.push(column.foreign_copy(Some(0)));
                }
            }
            return Ok(None);
        }
        let (id, source, checks) = if let Some(table) = context.get_table_impl(&key) {
            (
                DependencyIdentity::Table(table.id()),
                table.declared_columns(),
                table.checks().collect::<Vec<_>>(),
            )
        } else if let Some(table) = context.foreign_table(&key) {
            (
                DependencyIdentity::ForeignTable(table.id()),
                table.columns(),
                table.checks.iter().collect(),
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
        let mask = options.unwrap_or(u32::MAX);
        if mask & 4 != 0 {
            self.checks.extend(
                checks
                    .into_iter()
                    .filter(|check| options.is_some() || !check.no_inherit())
                    .cloned(),
            );
        }
        for (name, column) in source.named_columns() {
            if options.is_none()
                && let Some(existing) = columns.iter_mut().find(|c| c.name().as_ref() == Some(name))
            {
                if let Some(error) =
                    existing.merge_foreign_parent(column, name, overrides.contains(name))
                {
                    return Ok(Some(error));
                }
                continue;
            }
            columns.push(column.foreign_copy(options));
        }
        Ok(None)
    }
    fn resolve_checks(
        &mut self,
        ast: &ForeignTable,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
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
                self.checks.push(CheckConstraint::from_ast_expression(
                    constraint, context, &scope, false,
                )?);
            }
            if let Some(column) = element.column() {
                for check in column.constraints().iter().filter(|c| c.is_check()) {
                    self.checks.push(CheckConstraint::from_ast_expression(
                        check, context, &scope, false,
                    )?);
                }
            }
        }
        let mut names = std::collections::HashSet::new();
        if self
            .checks
            .iter()
            .any(|check| !check.name().is_empty() && !names.insert(check.name()))
        {
            return Ok(false);
        }
        let mut row = DestinationRow {
            id: self.id,
            alias: AliasName::from(self.name.name().as_str()),
            columns: self.columns.check_scope_columns(),
            valid: true,
        };
        for check in &mut self.checks {
            check.bind_foreign_row();
            check.walk(&mut row)?;
        }
        for (_, column) in self.columns.named_columns() {
            if let Some(generated) = column.generated_constraint() {
                let mut validation = GenerationScope {
                    columns: &self.columns,
                    context,
                    valid: true,
                };
                generated.expression().visit(&mut validation)?;
                if !validation.valid || !column.accepts_expression(context, generated.expression())
                {
                    return Ok(false);
                }
            }
        }
        for expr in self.columns.expressions_mut() {
            expr.edit().walk(&mut row)?;
        }
        Ok(row.valid && self.checks.iter().all(CheckConstraint::can_apply))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ForeignTableInfoRead, TableInfoRead, TypeInfoRead,
            dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName},
        test_helpers::{
            column_attributes,
            ownership::{apply_ownership_sql, ownership_context},
            statements::schema_postgres,
        },
    };

    #[test]
    fn like_retains_source_identity_without_parent_dependency() -> testresult::TestResult {
        let context=schema_postgres("
CREATE FOREIGN DATA WRAPPER wrapper;
CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
CREATE TABLE original(i integer NOT NULL);
CREATE FOREIGN TABLE copied(first_col integer,LIKE original INCLUDING ALL,last_col integer) SERVER srv;
",column_attributes::context("18"))?;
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
            ["first_col", "i", "last_col"].map(ColumnName::from)
        );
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
        assert_eq!(table.server().name(), "srv");
        assert_eq!(table.columns().names(), [ColumnName::from("i")]);
        Ok(())
    }
}

/// Rebind references in copied expressions to the completed destination row.
struct DestinationRow {
    id: ForeignTableId,
    alias: AliasName,
    columns: ColumnCollection,
    valid: bool,
}
impl crate::sem::traversal::SemanticVisitorMut for DestinationRow {
    fn walk_source_column_values(&self) -> bool {
        false
    }
    fn enter_query(&mut self) {
        self.valid = false;
    }
    fn expression(&mut self, expr: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        use crate::sem::{ColumnReferenceExpr, SemScalarExpr, scalar_expr::SubQueryColumnRef};
        if let SemScalarExpr::ColumnRef(reference) = expr {
            let name = reference.get_column_name();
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
