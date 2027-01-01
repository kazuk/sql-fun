mod ddl;
#[cfg(test)]
mod tests;

use crate::{
    catalog_objects::{Index, TablespaceId, TablespaceMember},
    context::ExtensionId,
    names::{ConstraintName, FullName, LocalName},
    sem::{
        AnalysisError, AnalysisProblem, CreateIndex, IndexId, IndexStorageValue, Kind, OwnerMatch,
        OwnerSpecification, ParseContext, TablespaceReference,
        problem::{CreationProblem, IndexProblem, IndexProblemKind},
        search_path::expand_relation_search_path,
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

/// Completed lookup of an ALTER INDEX target in the shared relation namespace.
#[derive(Clone, Debug)]
pub struct IndexTarget {
    requested: FullName,
    identity: Option<FullName>,
    index_id: Option<IndexId>,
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
        let index_id = if let Some(name) = &identity
            && kind == Some(Kind::index())
        {
            context.get_index_impl(name).map(Index::id)
        } else {
            None
        };
        Self {
            requested: requested.clone(),
            identity,
            index_id,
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
    /// Bound index identity.
    pub const fn index_id(&self) -> Option<IndexId> {
        self.index_id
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

pub(crate) trait IndexStorageTarget {
    fn name(&self) -> &FullName;
    fn apply_storage_parameter(
        &mut self,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind>;
}

impl IndexStorageTarget for CreateIndex {
    fn name(&self) -> &FullName {
        self.name()
    }
    fn apply_storage_parameter(
        &mut self,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind> {
        self.apply_storage_parameter(parameter, reset)
    }
}

/// A retained SET or RESET parameter list.
#[derive(Clone, Debug)]
pub struct IndexStorageChange {
    reset: bool,
    parameters: Vec<IndexStorageParameter>,
    effects: Vec<(String, Option<IndexStorageValue>)>,
}
impl IndexStorageChange {
    pub(crate) fn new(reset: bool, parameters: &[IndexStorageParameter]) -> Self {
        Self {
            reset,
            parameters: parameters.to_vec(),
            effects: Vec::new(),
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
    fn evaluate(&mut self, index: &mut Index) -> Vec<IndexProblem> {
        if index.access_method() != "btree" {
            todo!("ALTER INDEX storage settings for non-B-tree access methods");
        }
        let problems = index.evaluate_storage_change(self);
        self.effects = self
            .parameters
            .iter()
            .filter(|p| p.namespace().is_none())
            .map(|p| {
                (
                    p.name().to_owned(),
                    index.storage_parameter(p.name()).cloned(),
                )
            })
            .collect();
        problems
    }

    pub(crate) fn effects(&self) -> impl Iterator<Item = (&str, Option<&IndexStorageValue>)> {
        self.effects
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_ref()))
    }

    pub(crate) fn evaluate_parameters(
        &self,
        index: &mut impl IndexStorageTarget,
    ) -> Vec<IndexProblem> {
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
    fn evaluate(&mut self, index: &mut Index) -> Vec<IndexProblem> {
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
    /// Move the index to a requested tablespace.
    SetTablespace(IndexTablespaceChange),
    /// Add or remove an automatic extension dependency.
    ExtensionDependency(IndexExtensionChange),
}

/// Bound automatic extension dependency change.
#[derive(Clone, Debug)]
pub struct IndexExtensionChange {
    name: String,
    extension: Option<ExtensionId>,
    lookup_attempted: bool,
    remove: bool,
}

impl IndexExtensionChange {
    /// Requested extension name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Resolved installation identity, absent if lookup did not succeed.
    pub const fn extension(&self) -> Option<ExtensionId> {
        self.extension
    }
    /// Whether the extension lookup was attempted.
    pub const fn lookup_attempted(&self) -> bool {
        self.lookup_attempted
    }
    /// Whether to remove the dependency.
    pub const fn is_remove(&self) -> bool {
        self.remove
    }
}

/// Requested index placement and its lookup, if the target was eligible.
#[derive(Clone, Debug)]
pub struct IndexTablespaceChange {
    name: String,
    reference: Option<TablespaceReference>,
}

impl IndexTablespaceChange {
    pub(crate) fn resolve(
        name: &str,
        target_resolved: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let reference = if target_resolved {
            Some(TablespaceReference::destination(name, context)?)
        } else {
            None
        };
        Ok(Self {
            name: name.to_owned(),
            reference,
        })
    }
    /// Requested destination name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Lookup outcome, absent when target validation skipped destination lookup.
    pub const fn reference(&self) -> Option<&TablespaceReference> {
        self.reference.as_ref()
    }
    pub(crate) const fn id(&self) -> Option<TablespaceId> {
        if let Some(reference) = &self.reference {
            reference.id()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod test_index_tablespace_change {
    use crate::{sem::IndexAlteration, test_helpers};

    #[test]
    fn skipped_target_does_not_resolve_the_destination() -> testresult::TestResult {
        let result = test_helpers::alter_index_statement(
            test_helpers::alter_index_catalog()?,
            "ALTER INDEX IF EXISTS absent SET TABLESPACE absent_space",
        )?;
        let statement = result.ast().as_alter_index().unwrap();
        assert!(statement.is_skipped());
        assert!(!statement.is_applicable());
        let [IndexAlteration::SetTablespace(change)] = statement.operations() else {
            panic!("expected tablespace change");
        };
        assert_eq!(change.name(), "absent_space");
        assert!(change.reference().is_none());
        assert!(result.context().problems().is_empty());
        Ok(())
    }

    #[test]
    fn missing_destination_retains_failed_lookup() -> testresult::TestResult {
        let context =
            test_helpers::postgres("CREATE TABLE t (id int); CREATE INDEX ix ON t (id);")?;
        let result = test_helpers::apply_ownership_sql(
            context,
            "ALTER INDEX ix SET TABLESPACE absent_space",
        )?;
        let statement = result.ast().as_alter_index().unwrap();
        assert!(!statement.is_applicable());
        let [IndexAlteration::SetTablespace(change)] = statement.operations() else {
            panic!("expected tablespace change");
        };
        assert_eq!(change.name(), "absent_space");
        assert!(change.reference().unwrap().id().is_none());
        assert!(!result.context().problems().is_empty());
        Ok(())
    }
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
    fn evaluate(&mut self, index: &mut Index) -> Vec<IndexProblem> {
        match self {
            Self::Storage(change) => change.evaluate(index),
            Self::Statistics(change) => change.evaluate(index),
            Self::SetTablespace(_) | Self::ExtensionDependency(_) => Vec::new(),
            Self::Rename(_) => unreachable!("standalone rename"),
        }
    }
}

/// A completed ALTER INDEX analysis with its resolved operations.
#[derive(Clone, Debug)]
pub struct AlterIndex {
    target: Option<IndexTarget>,
    bulk: Option<IndexTablespaceMove>,
    if_exists: bool,
    operations: Vec<IndexAlteration>,
    applicable: bool,
    rename_destination: Option<FullName>,
}

/// An analyzed bulk index tablespace change.
#[derive(Clone, Debug)]
pub struct IndexTablespaceMove {
    source: TablespaceReference,
    destination: TablespaceReference,
    owners: Vec<OwnerSpecification>,
    nowait: bool,
    targets: Vec<IndexId>,
    indeterminate_owner: Option<FullName>,
}

impl IndexTablespaceMove {
    /// Selected index identities.
    pub fn targets(&self) -> &[IndexId] {
        &self.targets
    }
    /// Resolved destination tablespace.
    pub const fn destination(&self) -> &TablespaceReference {
        &self.destination
    }
    /// Resolved source tablespace.
    pub const fn source(&self) -> &TablespaceReference {
        &self.source
    }
    /// Owner filter.
    pub fn owners(&self) -> &[OwnerSpecification] {
        &self.owners
    }
    /// Whether NOWAIT was specified.
    pub const fn nowait(&self) -> bool {
        self.nowait
    }
    /// An index whose owner could not be compared with the filter.
    pub const fn indeterminate_owner(&self) -> Option<&FullName> {
        self.indeterminate_owner.as_ref()
    }
}
impl AlterIndex {
    pub(crate) fn move_all(
        context: &mut impl ParseContext,
        source_name: &str,
        destination_name: &str,
        owners: Vec<OwnerSpecification>,
        nowait: bool,
    ) -> Result<Self, AnalysisError> {
        let source = TablespaceReference::destination(source_name, context)?;
        let destination = TablespaceReference::destination(destination_name, context)?;
        let mut applicable = source.id().is_some()
            && destination.id().is_some()
            && owners.iter().all(OwnerSpecification::can_apply);
        let mut targets = Vec::new();
        let mut indeterminate = None;
        if applicable
            && source.id() != destination.id()
            && let Some(source_id) = source.id()
            && let Some(space) = context.tablespace_by_id(source_id)
        {
            space.visit_members(context, &mut |member| {
                let TablespaceMember::Index(index) = member else {
                    return;
                };
                match index.matches_tablespace_move(&owners, context) {
                    OwnerMatch::Matches => targets.push(index.id()),
                    OwnerMatch::DoesNotMatch => {}
                    OwnerMatch::Indeterminate => indeterminate = Some(index.name().clone()),
                }
            });
        }
        if let Some(name) = &indeterminate {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                &format!("cannot determine owner for index {name}"),
            ))?;
            applicable = false;
        }
        Ok(Self {
            target: None,
            bulk: Some(IndexTablespaceMove {
                source,
                destination,
                owners,
                nowait,
                targets,
                indeterminate_owner: indeterminate,
            }),
            if_exists: false,
            operations: Vec::new(),
            applicable,
            rename_destination: None,
        })
    }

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
        let mut candidate = if let Some(name) = target.index_name() {
            let Some(index) = context.get_index_impl(name) else {
                return AnalysisError::raise_unexpected_none("resolved index definition");
            };
            Some(index.clone())
        } else {
            None
        };
        let mut operations = operations.to_vec();
        let mut applicable = candidate.is_some();
        if let Some(index) = &mut candidate {
            if operations
                .iter()
                .filter(|operation| matches!(operation, IndexAlteration::SetTablespace(_)))
                .count()
                > 1
            {
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    "cannot have multiple SET TABLESPACE subcommands",
                ))?;
                applicable = false;
            }
            for operation in &mut operations {
                if let IndexAlteration::SetTablespace(change) = operation {
                    applicable &= change.id().is_some();
                }
                if let IndexAlteration::ExtensionDependency(change) = operation {
                    applicable &= change.extension().is_some();
                }
                for problem in operation.evaluate(index) {
                    applicable &= problem.is_warning();
                    context.report_analysis_problem(AnalysisProblem::index(&problem))?;
                }
            }
        } else if !target.is_missing() {
            let Some(name) = target.relation_name() else {
                return AnalysisError::raise_unexpected_none("visible index target");
            };
            let problem = IndexProblem::target(name, IndexProblemKind::wrong_kind());
            context.report_analysis_problem(AnalysisProblem::index(&problem))?;
        } else if !if_exists {
            let problem = IndexProblem::target(requested, IndexProblemKind::missing_target());
            context.report_analysis_problem(AnalysisProblem::index(&problem))?;
        }
        Ok(Self {
            target: Some(target),
            bulk: None,
            if_exists,
            operations,
            applicable,
            rename_destination: None,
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
            target: Some(target),
            bulk: None,
            if_exists,
            operations: vec![IndexAlteration::Rename(local.clone())],
            applicable: false,
            rename_destination: None,
        };
        let target = statement.target.as_ref().expect("single-index target");
        let Some(original) = target.relation_name() else {
            if !if_exists {
                let problem =
                    IndexProblem::target(target.requested(), IndexProblemKind::missing_target());
                context.report_analysis_problem(AnalysisProblem::index(&problem))?;
            }
            return Ok(statement);
        };
        let Some(index) = target.index_name() else {
            let problem = IndexProblem::target(original, IndexProblemKind::wrong_kind());
            context.report_analysis_problem(AnalysisProblem::index(&problem))?;
            return Ok(statement);
        };
        let Some(definition) = context.get_index_impl(index).cloned() else {
            return AnalysisError::raise_unexpected_none("resolved index definition");
        };
        statement.rename_destination = Self::prepare_rename(context, &definition, local)?;
        statement.applicable = statement.rename_destination.is_some();
        Ok(statement)
    }
    pub(crate) fn prepare_rename(
        context: &mut impl ParseContext,
        definition: &Index,
        local: &LocalName,
    ) -> Result<Option<FullName>, AnalysisError> {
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
        Ok(Some(destination))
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

        assert_eq!(statement.target().unwrap().index_name(), Some(&old));
        assert!(
            matches!(statement.operations(), [IndexAlteration::Rename(name)] if name.as_str() == local)
        );
        assert_eq!(statement.is_applicable(), collision_namespace.is_none());
        if let Some(destination) = statement.rename_destination() {
            assert_eq!(destination, &FullName::with_schema("app", local));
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
        context::IndexInfoWrite,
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
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(
            problems[0].index_problem().unwrap().kind(),
            IndexProblemKind::invalid_value()
        );
        context.finish_analysis(Ok(()))?;
        assert!(context.problems().is_empty());
        assert!(!statement.is_applicable());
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
    pub const fn target(&self) -> Option<&IndexTarget> {
        self.target.as_ref()
    }
    /// Bulk move, when this statement does not target a single index.
    pub const fn bulk(&self) -> Option<&IndexTablespaceMove> {
        self.bulk.as_ref()
    }
    /// Whether IF EXISTS was explicitly supplied.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    /// Retained operations in application order.
    pub fn operations(&self) -> &[IndexAlteration] {
        &self.operations
    }
    /// Whether validation permits this statement to change the catalog.
    pub const fn is_applicable(&self) -> bool {
        self.applicable
    }
    /// Whether an absent target was explicitly allowed by IF EXISTS.
    pub const fn is_skipped(&self) -> bool {
        self.if_exists && matches!(&self.target, Some(target) if target.is_missing())
    }
    pub(crate) const fn rename_destination(&self) -> Option<&FullName> {
        self.rename_destination.as_ref()
    }
}
