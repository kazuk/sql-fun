use crate::{
    ast::{ColumnConstraint, Index as AstIndex, TableConstraint},
    catalog_objects::Table,
    names::{ConstraintName, FullName, LocalName, OperatorName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnRename, Constraint, CreateIndex,
        IndexElementWithOrder, IndexTargetBinding, OperatorIdentity, OperatorLookupService,
        ParseContext, PgBuiltInType, ScalarAnalysisContext, SemanticVisitor,
        operators::BinaryCastCandidate,
    },
};
use ::sql_fun_core::{
    IVec,
    analysis_problem::{IndexProblem, IndexProblemKind},
};

/// A comparison operator requested by an exclusion element.
#[derive(Debug, Clone)]
pub struct ExclusionOperator(OperatorName, Option<OperatorIdentity>);

impl ExclusionOperator {
    /// Name as requested, including any schema qualifier.
    pub const fn requested(&self) -> &OperatorName {
        &self.0
    }
    /// The selected overload, if resolution succeeded.
    pub const fn identity(&self) -> Option<&OperatorIdentity> {
        self.1.as_ref()
    }
}

/// A table exclusion and its ordered comparison operators.
#[derive(Debug, Clone)]
pub struct ExclusionConstraint {
    name: ConstraintName,
    index: CreateIndex,
    operators: IVec<ExclusionOperator>,
    tablespace: Option<String>,
    initially_deferred: bool,
    valid: bool,
}

impl Constraint {
    pub(crate) fn from_exclusion(
        ast: &TableConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        definition: Option<&Table>,
    ) -> Result<Option<Self>, AnalysisError> {
        if !matches!(ast.constraint(), ColumnConstraint::Exclusion) {
            return Ok(None);
        }
        let scope = definition
            .map(|row| {
                ScalarAnalysisContext::declared_table(row.declared_columns(), row.id(), table)
            })
            .unwrap_or_default();
        let value = ExclusionConstraint::analyze(
            ast,
            context,
            table,
            &scope,
            definition.is_some_and(Table::is_partitioned),
        )?;
        Ok(Some(Self::Exclusion(Box::new(value))))
    }
}

impl ExclusionConstraint {
    pub(crate) fn analyze(
        ast: &TableConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        scope: &ScalarAnalysisContext<'_>,
        partitioned: bool,
    ) -> Result<Self, AnalysisError> {
        let relation = table.full_name();
        let syntax = ast.exclusion_index(relation.name().as_str());
        let name = FullName::new(
            &relation.catalog().cloned(),
            &relation.schema().cloned(),
            &LocalName::from(syntax.name().as_str()),
        );
        let mut target = IndexTargetBinding::table(table, partitioned);
        if let Some(id) = scope.declared_table_id() {
            target.bind_table(id);
        } else {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(table))?;
        }
        let mut index = CreateIndex::analyze_definition(&syntax, context, &name, &target, scope)?;
        index.retain_ast_storage(&syntax, context)?;
        index.mark_constraint_owned();
        index.retain_deferrability(ast.extras().deferrable());
        if syntax.name().is_empty() {
            let slot = LocalName::from(index.id().unnamed_slot().as_str());
            index = index.with_name(&FullName::new(
                &relation.catalog().cloned(),
                &relation.schema().cloned(),
                &slot,
            ));
        }
        let (operators, valid) = Self::bind_elements(ast, &syntax, context, &name, &index)?;
        Ok(Self {
            name: syntax.name().as_str().into(),
            index,
            operators,
            tablespace: syntax.tablespace().map(str::to_owned),
            initially_deferred: ast.extras().initially_deferred(),
            valid: valid && scope.declared_table_id().is_some(),
        })
    }

    fn bind_elements(
        ast: &TableConstraint,
        syntax: &AstIndex,
        context: &mut impl ParseContext,
        name: &FullName,
        index: &CreateIndex,
    ) -> Result<(IVec<ExclusionOperator>, bool), AnalysisError> {
        let mut valid = index.is_applicable();
        let method = index.access_method();
        let mut operators = Vec::new();
        let capability = OperatorLookupService::new(context).exclusion_capability(method);
        if capability != Some(true) {
            valid = false;
            Self::report(
                context,
                name,
                match capability {
                    Some(false) => IndexProblemKind::ExclusionMethod,
                    _ => IndexProblemKind::UnknownExclusionMethod,
                },
            )?;
        }
        if index.overlapping_include() || (method == "hash" && index.includes().next().is_some()) {
            valid = false;
            Self::report(context, name, IndexProblemKind::InvalidExpression)?;
        }
        for ((key, operator), element) in index
            .keys()
            .zip(ast.exclusion_operators())
            .zip(syntax.keys())
        {
            if (method != "btree"
                && (element.descending().is_some() || element.nulls_first().is_some()))
                || (!element.collation().is_empty()
                    && (!key
                        .collation()
                        .is_some_and(|value| value.resolved_name().is_some())
                        || !key
                            .input_type()
                            .is_some_and(|ty| ty.collation_capability(context) == Some(true))))
            {
                valid = false;
                Self::report(context, name, IndexProblemKind::InvalidExpression)?;
            }
            let requested = match OperatorName::from_ast_name(operator) {
                Ok(name) => name,
                Err(problem) => {
                    problem.report_problem_to(context)?;
                    valid = false;
                    operators.push(ExclusionOperator(OperatorName::invalid(), None));
                    continue;
                }
            };
            let (identity, problem) = Self::resolve(context, key, &requested, method);
            if let Some(problem) = problem {
                valid = false;
                if capability == Some(true) && key.input_type().is_some() {
                    Self::report(context, name, problem)?;
                }
            }
            operators.push(ExclusionOperator(requested, identity));
        }
        Ok((operators.into(), valid))
    }

    fn report(
        context: &mut impl ParseContext,
        name: &FullName,
        kind: IndexProblemKind,
    ) -> Result<(), AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::index(&IndexProblem::target(name, kind)))
    }

    fn resolve(
        context: &impl ParseContext,
        key: &IndexElementWithOrder,
        name: &OperatorName,
        method: &str,
    ) -> (Option<OperatorIdentity>, Option<IndexProblemKind>) {
        let Some(ty) = key.input_type() else {
            return (None, Some(IndexProblemKind::ExclusionOperator));
        };
        let Some(class) = key.resolved_class() else {
            return (None, Some(IndexProblemKind::ExclusionClass));
        };
        let Some(definition) = context.operator_class_definition(class, method) else {
            return (None, Some(IndexProblemKind::ExclusionClass));
        };
        let input = definition.input_reference();
        let input = context.resolve_bound_type(&input).unwrap_or(input);
        if !context.same_catalog_type(&ty, &input) && !ty.is_binary_coercible_to(&input, context) {
            return (None, Some(IndexProblemKind::ExclusionClass));
        }
        let lookup = OperatorLookupService::new(context);
        let Some(visible) = lookup.visible(name, true, true) else {
            return (None, Some(IndexProblemKind::ExclusionOperator));
        };
        let Some(identity) = BinaryCastCandidate::compatible_pair(
            context,
            visible.binary_overloads().unwrap_or_default(),
            &ty,
        ) else {
            return (None, Some(IndexProblemKind::ExclusionOperator));
        };
        let problem = if !identity
            .result_type(context)
            .is_some_and(|result| context.same_catalog_type(result, &PgBuiltInType::bool()))
        {
            Some(IndexProblemKind::ExclusionOperator)
        } else if lookup.self_commutation(&identity) != Some(Some(true)) {
            Some(IndexProblemKind::ExclusionCommutator)
        } else if lookup
            .class_search_strategies(&identity, class, method)
            .is_none_or(|entries| entries.is_empty())
        {
            Some(IndexProblemKind::ExclusionFamily)
        } else {
            None
        };
        (Some(identity), problem)
    }

    /// The backing index, including key bindings, included columns and predicate.
    pub const fn index(&self) -> &CreateIndex {
        &self.index
    }
    /// Written operator and selected declaration for each key, in order.
    pub fn operators(&self) -> impl Iterator<Item = &ExclusionOperator> {
        self.operators.iter()
    }
    /// Explicit index tablespace.
    pub fn tablespace(&self) -> Option<&str> {
        self.tablespace.as_deref()
    }
    /// Whether checks start deferred.
    pub const fn initially_deferred(&self) -> bool {
        self.initially_deferred
    }
    /// Whether the declaration passed analysis.
    pub const fn valid(&self) -> bool {
        self.valid
    }
    pub(super) const fn name(&self) -> &str {
        self.name.as_str()
    }
    pub(super) fn identity(&self) -> String {
        self.index.name().name().as_str().to_owned()
    }
    pub(super) fn backing_index(&self, table: &TableName) -> CreateIndex {
        self.index.clone().with_table_identity(table.full_name())
    }
    pub(super) fn rename(&mut self, name: &str) {
        self.name = name.into();
        let old = self.index.name();
        let new = FullName::new(
            &old.catalog().cloned(),
            &old.schema().cloned(),
            &LocalName::from(name),
        );
        self.index = self.index.clone().with_name(&new);
    }
    pub(super) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.index.rename_column(rename)
    }
    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.index.rename_relation(old, new)
    }
    pub(super) fn visit(&self, visitor: &mut impl SemanticVisitor) -> Result<(), AnalysisError> {
        for operator in self.operators() {
            if let Some(identity) = operator.identity() {
                visitor.operator_overload(identity);
            }
        }
        self.index.visit_references(visitor)
    }
}
