use crate::{
    ast::{ColumnConstraint, Index as AstIndex, Name, TableConstraint},
    catalog_objects::{Index, Table},
    context::{IndexInfoRead, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName, LocalName, OperatorName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CatalogNameLookup, ColumnCollection, ColumnRename,
        Constraint, CreateIndex, IndexElementWithOrder, IndexTargetBinding, OperatorIdentity,
        OperatorLookupService, ParseContext, PgBuiltInType, ScalarAnalysisContext, SemScalarExpr,
        SemanticVisitor, TableDeclaration, TypeReference, operators::BinaryCastCandidate,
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
        let value = ExclusionConstraint::analyze(ast, context, table, &scope, definition)?;
        Ok(Some(Self::Exclusion(Box::new(value))))
    }
}

struct PartitionComparison<'a> {
    column: &'a ColumnName,
    inherited: Option<&'a FullName>,
    collation: Option<&'a FullName>,
    equality: OperatorIdentity,
}

impl<'a> PartitionComparison<'a> {
    fn resolve(
        context: &impl ParseContext,
        columns: &'a ColumnCollection,
        partition: &'a SemScalarExpr,
        method: &str,
        collation: Option<&'a FullName>,
        class: Option<DependencyIdentity>,
    ) -> Option<Self> {
        let column = partition.index_column_name()?;
        let definition = columns.find_column(column, false)?;
        let inherited = Self::resolved_collation(definition.declaration_collation().lookup());
        let equality = OperatorLookupService::new(context).partition_equality(
            &partition.get_type()?,
            method,
            class.as_ref(),
        )?;
        Some(Self {
            column,
            inherited,
            collation: collation.or(inherited),
            equality,
        })
    }

    fn resolved_collation(lookup: Option<&CatalogNameLookup>) -> Option<&FullName> {
        lookup?.resolved_name()
    }

    fn matches(&self, key: &IndexElementWithOrder, operator: &ExclusionOperator) -> bool {
        let collation = Self::resolved_collation(key.collation()).or(self.inherited);
        key.element().column_name() == Some(self.column)
            && collation == self.collation
            && operator.identity() == Some(&self.equality)
    }
}

impl ExclusionConstraint {
    pub(crate) fn analyze(
        ast: &TableConstraint,
        context: &mut impl ParseContext,
        table: &TableName,
        scope: &ScalarAnalysisContext<'_>,
        definition: Option<&impl TableDeclaration>,
    ) -> Result<Self, AnalysisError> {
        let relation = table.full_name();
        let syntax = ast.exclusion_index(relation.name().as_str());
        let name = FullName::new(
            &relation.catalog().cloned(),
            &relation.schema().cloned(),
            &LocalName::from(syntax.name().as_str()),
        );
        let partitioned = definition.is_some_and(TableDeclaration::is_partitioned);
        let index = Self::construct_index(ast, &syntax, context, table, scope, partitioned, &name)?;
        let (operators, valid) = Self::bind_elements(ast, &syntax, context, &name, &index)?;
        let covered = definition
            .is_none_or(|table| Self::covers_partitions(context, table, &index, &operators));
        if !covered {
            Self::report(context, &name, IndexProblemKind::InvalidExpression)?;
        }
        Ok(Self {
            name: syntax.name().as_str().into(),
            index,
            operators,
            tablespace: syntax.tablespace().map(str::to_owned),
            initially_deferred: ast.extras().initially_deferred(),
            valid: covered && valid && scope.declared_table_id().is_some(),
        })
    }

    fn construct_index(
        ast: &TableConstraint,
        syntax: &AstIndex,
        context: &mut impl ParseContext,
        table: &TableName,
        scope: &ScalarAnalysisContext<'_>,
        partitioned: bool,
        name: &FullName,
    ) -> Result<CreateIndex, AnalysisError> {
        let relation = table.full_name();
        let mut target = IndexTargetBinding::table(table, partitioned);
        if let Some(id) = scope.declared_table_id() {
            target.bind_table(id);
        } else {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(table))?;
        }
        let mut index = CreateIndex::analyze_definition(syntax, context, name, &target, scope)?;
        index.retain_ast_storage(syntax, context)?;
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
        Ok(index)
    }

    fn covers_partitions(
        context: &impl ParseContext,
        table: &impl TableDeclaration,
        index: &CreateIndex,
        operators: &[ExclusionOperator],
    ) -> bool {
        let Some(relation) = table.relation() else {
            return true;
        };
        let Some(strategy) = relation.strategy() else {
            return true;
        };
        for ((partition, (collation, _)), class) in relation
            .partition_keys()
            .zip(relation.key_modifiers())
            .zip(relation.partition_class_dependencies())
        {
            let Some(required) = PartitionComparison::resolve(
                context,
                table.declared_columns(),
                partition,
                strategy.method(),
                collation,
                class,
            ) else {
                return false;
            };
            if !index
                .keys()
                .zip(operators)
                .any(|(key, operator)| required.matches(key, operator))
            {
                return false;
            }
        }
        true
    }

    fn validate_method(
        context: &mut impl ParseContext,
        name: &FullName,
        index: &CreateIndex,
        capability: Option<bool>,
    ) -> Result<bool, AnalysisError> {
        let mut valid = index.is_applicable();
        let method = index.access_method();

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
        if (matches!(method, "hash" | "spgist") && index.keys().count() > 1)
            || index.overlapping_include()
            || (method == "hash" && index.includes().next().is_some())
        {
            valid = false;
            Self::report(context, name, IndexProblemKind::InvalidExpression)?;
        }
        Ok(valid)
    }

    fn valid_modifiers(
        context: &impl ParseContext,
        key: &IndexElementWithOrder,
        ordered: bool,
        collated: bool,
        method: &str,
    ) -> bool {
        if ordered && method != "btree" {
            return false;
        }
        !collated
            || (key
                .collation()
                .is_some_and(|lookup| lookup.resolved_name().is_some())
                && key
                    .input_type()
                    .is_some_and(|ty| ty.collation_capability(context) == Some(true)))
    }

    fn requested_operator(
        context: &mut impl ParseContext,
        operator: &Name,
    ) -> Result<OperatorName, AnalysisError> {
        match OperatorName::from_ast_name(operator) {
            Ok(value) => Ok(value),
            Err(problem) => problem
                .report_problem_to(context)
                .map(|_| OperatorName::invalid()),
        }
    }

    fn bind_elements(
        ast: &TableConstraint,
        syntax: &AstIndex,
        context: &mut impl ParseContext,
        name: &FullName,
        index: &CreateIndex,
    ) -> Result<(IVec<ExclusionOperator>, bool), AnalysisError> {
        let method = index.access_method();
        let capability = OperatorLookupService::new(context).exclusion_capability(method);
        let mut valid = Self::validate_method(context, name, index, capability)?;
        let mut operators = Vec::new();
        for ((key, operator), element) in index
            .keys()
            .zip(ast.exclusion_operators())
            .zip(syntax.keys())
        {
            let ordered = element.descending().is_some() || element.nulls_first().is_some();
            if !Self::valid_modifiers(
                context,
                key,
                ordered,
                !element.collation().is_empty(),
                method,
            ) {
                valid = false;
                Self::report(context, name, IndexProblemKind::InvalidExpression)?;
            }
            let requested = Self::requested_operator(context, operator)?;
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
        if !Self::compatible_class(context, class, method, &ty) {
            return (None, Some(IndexProblemKind::ExclusionClass));
        }
        let Some(identity) = Self::overload(context, name, &ty) else {
            return (None, Some(IndexProblemKind::ExclusionOperator));
        };
        let problem = Self::registration_problem(context, &identity, class, method);
        (Some(identity), problem)
    }

    fn compatible_class(
        context: &impl ParseContext,
        class: &FullName,
        method: &str,
        ty: &TypeReference,
    ) -> bool {
        let Some(definition) = context.operator_class_definition(class, method) else {
            return false;
        };
        let input = definition.input_reference();
        let input = context.resolve_bound_type(&input).unwrap_or(input);
        context.same_catalog_type(ty, &input) || ty.is_binary_coercible_to(&input, context)
    }

    fn overload(
        context: &impl ParseContext,
        name: &OperatorName,
        ty: &TypeReference,
    ) -> Option<OperatorIdentity> {
        let lookup = OperatorLookupService::new(context);
        let visible = lookup.visible(name, true, true)?;
        BinaryCastCandidate::compatible_pair(
            context,
            visible.binary_overloads().unwrap_or_default(),
            ty,
        )
    }

    fn registration_problem(
        context: &impl ParseContext,
        identity: &OperatorIdentity,
        class: &FullName,
        method: &str,
    ) -> Option<IndexProblemKind> {
        let lookup = OperatorLookupService::new(context);
        if !identity
            .result_type(context)
            .is_some_and(|result| context.same_catalog_type(result, &PgBuiltInType::bool()))
        {
            return Some(IndexProblemKind::ExclusionOperator);
        }
        let (id, settings) = lookup
            .settings(identity)
            .expect("resolved exclusion operator has no binding or settings");
        if !settings.self_commutation(id) {
            Some(IndexProblemKind::ExclusionCommutator)
        } else if lookup
            .class_search_strategies(identity, class, method)
            .is_none_or(|entries| entries.is_empty())
        {
            Some(IndexProblemKind::ExclusionFamily)
        } else {
            None
        }
    }

    /// Declaration with bound names. ALTER INDEX settings live in the catalog.
    pub const fn declared_index(&self) -> &CreateIndex {
        &self.index
    }

    /// Installed index, including changes made since declaration.
    pub fn current_index<'a>(&self, catalog: &'a impl IndexInfoRead) -> Option<&'a Index> {
        catalog.get_index_by_id(self.index.id())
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
    pub(crate) fn rename_operator(&mut self, old: &OperatorIdentity, new: &OperatorIdentity) {
        for operator in &mut self.operators {
            if operator.identity() == Some(old) {
                operator.1 = Some(new.clone());
            }
        }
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
