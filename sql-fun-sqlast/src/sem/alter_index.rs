mod ddl;
#[cfg(test)]
mod tests;

use crate::{
    names::{ConstraintName, FullName, LocalName},
    sem::{
        AnalysisError, AnalysisProblem, CreateIndex, Kind, ParseContext,
        problem::{CreationProblem, IndexProblem, IndexProblemKind},
        search_path::expand_relation_search_path,
    },
};

/// Completed lookup of an ALTER INDEX target in the shared relation namespace.
#[derive(Clone, Debug)]
pub struct IndexTarget {
    requested: FullName,
    identity: Option<FullName>,
    kind: Option<Kind>,
}
impl IndexTarget {
    pub(super) fn resolve(context: &impl ParseContext, requested: &FullName) -> Self {
        let found = expand_relation_search_path(context, requested, |name| {
            let kind = context.object_kind(name)?;
            Some((name.clone(), kind))
        });
        let (identity, kind) = match found {
            Some((name, kind)) => (Some(name), Some(kind)),
            None => (None, None),
        };
        Self {
            requested: requested.clone(),
            identity,
            kind,
        }
    }
    /// Spelling requested by the statement, before search-path expansion.
    pub const fn requested(&self) -> &FullName {
        &self.requested
    }
    /// Qualified visible relation identity, including a wrong-kind target.
    pub const fn relation_name(&self) -> Option<&FullName> {
        self.identity.as_ref()
    }
    /// Actual relation kind; None records a completed missing-target lookup.
    pub const fn kind(&self) -> Option<Kind> {
        self.kind
    }
    /// Qualified index binding, present only for a correctly typed target.
    pub fn index_name(&self) -> Option<&FullName> {
        if self.kind == Some(Kind::index()) {
            self.identity.as_ref()
        } else {
            None
        }
    }
    /// Whether no relation was found.
    pub const fn is_missing(&self) -> bool {
        self.kind.is_none()
    }
}

/// One retained storage parameter in a SET or RESET list.
#[derive(Clone, Debug)]
pub struct IndexStorageParameter {
    namespace: Option<String>,
    name: String,
    value: Option<String>,
}
impl IndexStorageParameter {
    pub(crate) fn new(namespace: Option<&str>, name: &str, value: Option<&str>) -> Self {
        Self {
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
            value: value.map(str::to_owned),
        }
    }
    /// Explicit namespace, if supplied.
    pub fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }
    /// Parameter name after SQL identifier folding.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Requested value; None means a bare parameter. RESET rejects supplied values.
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }
    fn qualified_name(&self) -> String {
        match &self.namespace {
            Some(namespace) => format!("{namespace}.{}", self.name),
            None => self.name.clone(),
        }
    }
    fn problem(&self, target: &FullName, kind: IndexProblemKind) -> IndexProblem {
        IndexProblem::parameter(target, kind, &self.qualified_name(), self.value())
    }
}

/// A retained SET or RESET parameter list.
#[derive(Clone, Debug)]
pub struct IndexStorageChange {
    reset: bool,
    parameters: Vec<IndexStorageParameter>,
}
impl IndexStorageChange {
    pub(crate) fn new(reset: bool, parameters: &[IndexStorageParameter]) -> Self {
        Self {
            reset,
            parameters: parameters.to_vec(),
        }
    }
    /// Whether this is RESET rather than SET.
    pub const fn is_reset(&self) -> bool {
        self.reset
    }
    /// Parameters in statement order, including invalid ones.
    pub fn parameters(&self) -> &[IndexStorageParameter] {
        &self.parameters
    }
    pub(crate) fn evaluate(&self, index: &mut CreateIndex) -> Vec<IndexProblem> {
        if index.access_method() != "btree" {
            todo!("ALTER INDEX storage settings for non-B-tree access methods");
        }
        self.evaluate_parameters(index)
    }

    pub(crate) fn evaluate_parameters(&self, index: &mut CreateIndex) -> Vec<IndexProblem> {
        let mut problems = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for parameter in &self.parameters {
            if self.reset && parameter.value().is_some() {
                problems.push(parameter.problem(index.name(), IndexProblemKind::reset_value()));
                continue;
            }
            let namespace = parameter.namespace();
            if !self.reset && namespace.is_some_and(|namespace| namespace != "toast") {
                problems
                    .push(parameter.problem(index.name(), IndexProblemKind::invalid_namespace()));
                continue;
            }
            // SET ignores toast options on indexes; RESET ignores all namespaces.
            // Retain the parameter in the operation, without a catalog effect.
            if namespace.is_some() {
                continue;
            }
            if !self.reset && !seen.insert(parameter.name()) {
                problems
                    .push(parameter.problem(index.name(), IndexProblemKind::duplicate_parameter()));
                continue;
            }
            if let Err(kind) = index.apply_storage_parameter(parameter, self.reset) {
                problems.push(parameter.problem(index.name(), kind));
            }
        }
        problems
    }
}

/// Expression-column statistics alteration, retaining the requested and effective targets.
#[derive(Clone, Debug)]
pub struct IndexStatisticsChange {
    column: i32,
    requested: i32,
    effective: Option<i32>,
}
impl IndexStatisticsChange {
    pub(crate) const fn new(column: i32, requested: i32) -> Self {
        Self {
            column,
            requested,
            effective: None,
        }
    }
    /// Requested one-based column ordinal.
    pub const fn column(&self) -> i32 {
        self.column
    }
    /// Original statistics target, including -1 for reset.
    pub const fn requested_target(&self) -> i32 {
        self.requested
    }
    /// Validated target, including clamping and -1 for reset; None if invalid or skipped.
    pub const fn effective_target(&self) -> Option<i32> {
        self.effective
    }
    fn evaluate(&mut self, index: &mut CreateIndex) -> Vec<IndexProblem> {
        let invalid = if self.column <= 0 || self.column > 32767 {
            Some(IndexProblemKind::invalid_column())
        } else {
            index.statistics_column_problem(self.column)
        };
        if let Some(kind) = invalid {
            return vec![IndexProblem::statistics(
                index.name(),
                kind,
                self.column,
                self.requested,
            )];
        }
        if self.requested < -1 {
            return vec![IndexProblem::statistics(
                index.name(),
                IndexProblemKind::statistics_too_low(),
                self.column,
                self.requested,
            )];
        }
        let effective = self.requested.min(10000);
        self.effective = Some(effective);
        index.apply_statistics(self.column, effective);
        if effective != self.requested {
            vec![IndexProblem::statistics(
                index.name(),
                IndexProblemKind::statistics_clamped(),
                self.column,
                self.requested,
            )]
        } else {
            Vec::new()
        }
    }
}

/// An analyzed index command with its structured inputs.
#[derive(Clone, Debug)]
pub enum IndexAlteration {
    /// SET or RESET storage parameters.
    Storage(IndexStorageChange),
    /// Statistics on a numbered expression column.
    Statistics(IndexStatisticsChange),
    /// Rename the index to this identifier within its current schema.
    Rename(LocalName),
}
impl IndexAlteration {
    pub(crate) fn storage(reset: bool, parameters: &[IndexStorageParameter]) -> Self {
        Self::Storage(IndexStorageChange::new(reset, parameters))
    }
    pub(crate) const fn statistics(column: i32, target: i32) -> Self {
        Self::Statistics(IndexStatisticsChange::new(column, target))
    }
    /// Inspect a SET or RESET operation.
    pub const fn storage_change(&self) -> Option<&IndexStorageChange> {
        if let Self::Storage(change) = self {
            Some(change)
        } else {
            None
        }
    }
    /// Inspect a statistics operation.
    pub const fn statistics_change(&self) -> Option<&IndexStatisticsChange> {
        if let Self::Statistics(change) = self {
            Some(change)
        } else {
            None
        }
    }
    fn evaluate(&mut self, index: &mut CreateIndex) -> Vec<IndexProblem> {
        match self {
            Self::Storage(change) => change.evaluate(index),
            Self::Statistics(change) => change.evaluate(index),
            Self::Rename(_) => unreachable!("standalone rename"),
        }
    }
}

/// A completed ALTER INDEX analysis and its atomic catalog replacement, if applicable.
#[derive(Clone, Debug)]
pub struct AlterIndex {
    target: IndexTarget,
    if_exists: bool,
    operations: Vec<IndexAlteration>,
    problems: Vec<IndexProblem>,
    replacement: Option<CreateIndex>,
}
impl AlterIndex {
    pub(crate) fn resolve(
        context: &mut impl ParseContext,
        target: IndexTarget,
        if_exists: bool,
        operations: &[IndexAlteration],
    ) -> Result<Self, AnalysisError> {
        let requested = target.requested();
        if let [IndexAlteration::Rename(destination)] = operations {
            return Self::resolve_rename(context, target, if_exists, destination);
        }
        if operations
            .iter()
            .any(|operation| matches!(operation, IndexAlteration::Rename(_)))
        {
            return AnalysisError::raise_unexpected_input("index rename must stand alone");
        }
        let mut replacement = if let Some(name) = target.index_name() {
            let Some(index) = context.get_index_impl(name) else {
                return AnalysisError::raise_unexpected_none("resolved index definition");
            };
            Some(index.for_alter_analysis())
        } else {
            None
        };
        let mut operations = operations.to_vec();
        let mut problems = Vec::new();
        if let Some(index) = &mut replacement {
            for operation in &mut operations {
                problems.extend(operation.evaluate(index));
            }
        } else if !target.is_missing() {
            let Some(name) = target.relation_name() else {
                return AnalysisError::raise_unexpected_none("visible index target");
            };
            problems.push(IndexProblem::target(name, IndexProblemKind::wrong_kind()));
        } else if !if_exists {
            problems.push(IndexProblem::target(
                requested,
                IndexProblemKind::missing_target(),
            ));
        }
        for problem in &problems {
            if !problem.is_warning() {
                replacement = None;
            }
            context.report_analysis_problem(AnalysisProblem::index(problem))?;
        }
        Ok(Self {
            target,
            if_exists,
            operations,
            problems,
            replacement,
        })
    }
}

impl AlterIndex {
    fn resolve_rename(
        context: &mut impl ParseContext,
        target: IndexTarget,
        if_exists: bool,
        local: &LocalName,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            target,
            if_exists,
            operations: vec![IndexAlteration::Rename(local.clone())],
            problems: Vec::new(),
            replacement: None,
        };
        let Some(original) = statement.target.relation_name() else {
            if !if_exists {
                let problem = IndexProblem::target(
                    statement.target.requested(),
                    IndexProblemKind::missing_target(),
                );
                context.report_analysis_problem(AnalysisProblem::index(&problem))?;
                statement.problems.push(problem);
            }
            return Ok(statement);
        };
        let Some(index) = statement.target.index_name() else {
            let problem = IndexProblem::target(original, IndexProblemKind::wrong_kind());
            context.report_analysis_problem(AnalysisProblem::index(&problem))?;
            statement.problems.push(problem);
            return Ok(statement);
        };
        let Some(definition) = context
            .get_index_impl(index)
            .map(|index| index.for_alter_analysis())
        else {
            return AnalysisError::raise_unexpected_none("resolved index definition");
        };
        statement.replacement = Self::prepare_rename(context, definition, local)?;
        Ok(statement)
    }
    pub(crate) fn prepare_rename(
        context: &mut impl ParseContext,
        definition: CreateIndex,
        local: &LocalName,
    ) -> Result<Option<CreateIndex>, AnalysisError> {
        let original = definition.name();
        let destination = FullName::new(
            &original.catalog().cloned(),
            &original.schema().cloned(),
            local,
        );
        local.lint_identifier_length(context)?;
        if !context.permits_relation_creation(&destination, Kind::index(), false, false)? {
            return Ok(None);
        }
        if definition.owning_constraint().is_some()
            && let Some(table) = definition.target().current_name(context)
            && context.get_table_impl(table).is_some_and(|table| {
                table.constraint(local.as_str()).is_some()
                    || table
                        .indexed_inline(&ConstraintName::from(local.as_str()))
                        .is_some()
            })
        {
            let span = context
                .get_source_path_with_span()
                .map_or_else(Default::default, |source| *source.span());
            context.report_analysis_problem(AnalysisProblem::creation(
                CreationProblem::constraint(table, &destination, &span),
            ))?;
            return Ok(None);
        }
        Ok(Some(definition.with_name(&destination)))
    }
}

#[cfg(test)]
mod test_rename_scope {
    use crate::{
        names::{FullName, LocalName},
        sem::alter_index::{AlterIndex, IndexAlteration, IndexTarget},
        test_helpers,
    };

    #[rstest::rstest]
    #[case::available("New.Index", None)]
    #[case::existing_relation("items", Some("relation"))]
    #[case::current_name("idx", Some("relation"))]
    #[case::existing_constraint("occupied", Some("constraint"))]
    fn resolves_destination_and_retains_the_operation(
        #[case] local: &str,
        #[case] collision_namespace: Option<&str>,
    ) -> testresult::TestResult {
        let mut context = test_helpers::alter_index_seed(
            "CREATE TABLE app.items (id integer CONSTRAINT idx PRIMARY KEY, \
             CONSTRAINT occupied CHECK (TRUE))",
        )?;
        let old = FullName::with_schema("app", "idx");
        let target = IndexTarget::resolve(&context, &old);
        let statement =
            AlterIndex::resolve_rename(&mut context, target, false, &LocalName::from(local))?;

        assert_eq!(statement.target().index_name(), Some(&old));
        assert!(
            matches!(statement.operations(), [IndexAlteration::Rename(name)] if name.as_str() == local)
        );
        assert_eq!(statement.is_applicable(), collision_namespace.is_none());
        if let Some(replacement) = statement.replacement() {
            assert_eq!(replacement.name(), &FullName::with_schema("app", local));
            assert!(context.problems().is_empty());
        } else {
            let [problem] = context.problems() else {
                panic!("expected one collision diagnostic");
            };
            assert_eq!(
                problem
                    .creation_problem()
                    .map(|conflict| conflict.namespace()),
                collision_namespace,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_resolve_applicability {
    //! Enduring parser-to-semantics and schema-chain coverage without database dependencies.

    use crate::{
        sem::{
            ParseContext,
            alter_index::{AlterIndex, IndexAlteration, IndexStorageParameter, IndexTarget},
            problem::IndexProblemKind,
        },
        test_helpers,
    };

    #[test]
    fn rejected_alteration_is_inapplicable_even_when_diagnostics_are_suppressed()
    -> testresult::TestResult {
        let mut context = test_helpers::alter_index_catalog()?;
        context.begin_parameter_type_analysis();
        let target = IndexTarget::resolve(&context, &test_helpers::index_name());
        let statement = AlterIndex::resolve(
            &mut context,
            target,
            false,
            &[IndexAlteration::storage(
                false,
                &[IndexStorageParameter::new(None, "fillfactor", Some("2"))],
            )],
        )?;
        // Simulate a diagnostic policy discarding delivery, after semantic validation.
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        assert!(context.problems().is_empty());
        assert!(!statement.is_applicable());
        assert_eq!(
            statement.problems()[0].kind(),
            IndexProblemKind::invalid_value()
        );
        let context = context.apply_alter_index(&statement)?;
        assert_eq!(test_helpers::fillfactor(&context), None);
        assert!(
            test_helpers::alter(context, "SET (fillfactor=85)")?
                .ast()
                .as_alter_index()
                .unwrap()
                .is_applicable()
        );
        Ok(())
    }
}

impl AlterIndex {
    /// Completed typed lookup outcome.
    pub const fn target(&self) -> &IndexTarget {
        &self.target
    }
    /// Whether IF EXISTS was explicitly supplied.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    /// Retained operations in application order.
    pub fn operations(&self) -> &[IndexAlteration] {
        &self.operations
    }
    /// Validation outcomes, including non-fatal warnings.
    pub fn problems(&self) -> &[IndexProblem] {
        &self.problems
    }
    /// Whether validation permits this statement's catalog replacement.
    pub const fn is_applicable(&self) -> bool {
        self.replacement.is_some()
    }
    /// Whether an absent target was explicitly allowed by IF EXISTS.
    pub const fn is_skipped(&self) -> bool {
        self.if_exists && self.target.is_missing()
    }
    /// Validated replacement. Application must publish this definition without repeating analysis.
    pub const fn replacement(&self) -> Option<&CreateIndex> {
        self.replacement.as_ref()
    }
}
