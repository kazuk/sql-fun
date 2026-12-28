mod ddl;
use std::sync::Arc;

use crate::{
    ast::AlterRelationKind,
    names::ConstraintName,
    sem::{
        AlterForeignTable, DescendantChange, InheritanceChange, PartitionChange, SemAst, TableId,
        TypedTableChange,
    },
};

use crate::{
    AstAndContextPair, StringSpan,
    ast::{AlterRelation as AstAlterRelation, Dialect, Statement, StatementNode},
    catalog_objects::{Table, TablespaceId, View},
    context::{AlterTableApplicationError, GetSourcePathWithSpan, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        ActivationChange, ActivationOutcome, AlterColumnAttributes, AlterColumnDefinition,
        AlterColumnType, AlterConstraint, AnalysisError, AnalysisProblem, ColumnAddition,
        ColumnConstraintTrait, ColumnDefinition, ColumnDrop, ColumnDropOutcome, ColumnRename,
        Constraint, ConstraintChangeOutcome, ConstraintNames, CreateIndex, CreateSequence,
        DefaultColumnConstraint, ForeignKeyCandidate, IndexStorageChange, Kind, OwnerSpecification,
        ParseContext, ReplicaIdentityChange, ReplicaIdentityOutcome, RowSecurityChange,
        RowSecurityOutcome, SemScalarExpr, SemanticVisitor, SourcePathWithSpan, TableAlterRequest,
        TablespaceReference, ViewId,
        problem::{CreationProblem, ViewProblem},
    },
};

use crate::{
    context::TypeId,
    sem::{IndexId, SequenceId, search_path::postgres_creation_schema},
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

#[derive(Debug, Clone, derive_getters::Getters)]
pub(crate) struct TableSchemaMove {
    row: TypeId,
    array: Option<FullName>,
    indexes: Vec<(IndexId, FullName, FullName)>,
    sequences: Vec<(SequenceId, FullName, FullName)>,
}

impl TableSchemaMove {
    fn resolve(
        context: &mut impl ParseContext,
        table: TableId,
        original: &FullName,
        destination: &FullName,
    ) -> Result<Option<Self>, AnalysisError> {
        let Some(schema) = postgres_creation_schema(context, destination.schema()) else {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                &format!("schema {} does not exist", destination.schema().unwrap()),
            ))?;
            return Ok(None);
        };
        if !context.permits_relation_creation(destination, Kind::table(), false, false)? {
            return Ok(None);
        }
        let Some(row) = context.type_id_impl(original) else {
            return AnalysisError::raise_unexpected_none("table row type");
        };
        let array = context
            .generated_array_name_impl(row)
            .map(|name| name.replace_schema(&schema));
        if let Some(name) = &array
            && !context.permits_type_creation(name)?
        {
            return Ok(None);
        }
        if !Self::array_names_available(context, destination, array.as_ref())? {
            return Ok(None);
        }
        let mut plan = Self {
            row,
            array,
            indexes: Vec::new(),
            sequences: Vec::new(),
        };
        for index in context.indexes_for_table_id(table) {
            let Some(old) = context.index_name_by_id(index.id()) else {
                return AnalysisError::raise_unexpected_none("table index");
            };
            plan.indexes
                .push((index.id(), old.clone(), old.replace_schema(&schema)));
        }
        for sequence in context.sequences_owned_by_table(table) {
            let Some((old, _)) = context.get_sequence_by_id(sequence.id()) else {
                return AnalysisError::raise_unexpected_none("owned sequence");
            };
            plan.sequences
                .push((sequence.id(), old.clone(), old.replace_schema(&schema)));
        }
        if plan.destinations_available(context)? {
            Ok(Some(plan))
        } else {
            Ok(None)
        }
    }

    // CREATE can displace a generated array alias. SET SCHEMA must preserve it.
    fn array_names_available(
        context: &mut impl ParseContext,
        destination: &FullName,
        array: Option<&FullName>,
    ) -> Result<bool, AnalysisError> {
        for name in std::iter::once(destination).chain(array) {
            if context.array_type_by_catalog_name(name).is_some() {
                let span = context
                    .get_source_path_with_span()
                    .map_or_else(StringSpan::default, |source| *source.span());
                context.report_problem(AnalysisProblem::creation(CreationProblem::named(
                    name, "type", &span,
                )))?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn destinations_available(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        for (_, _, target) in &self.indexes {
            if !context.permits_relation_creation(target, Kind::index(), false, false)? {
                return Ok(false);
            }
        }
        for (_, _, target) in &self.sequences {
            if !context.permits_relation_creation(target, Kind::sequence(), false, false)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// analyzed alter table statement
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct AlterTable {
    table: TableName,
    commands: Vec<AlterObjSubCommand>,
    source_span: SourcePathWithSpan,
    #[getter(skip)]
    analysis_rejected: bool,
    #[getter(skip)]
    skipped: bool,
    #[getter(skip)]
    resolved_target: Option<AlterTableTarget>,
    #[getter(skip)]
    addition_indexes: Option<Vec<CreateIndex>>,
    #[getter(skip)]
    addition_sequences: Vec<CreateSequence>,
    #[getter(skip)]
    adopted_indexes: IndexAdoptions,
    #[getter(skip)]
    passes: Vec<Self>,
    #[getter(skip)]
    implicit_indexes: Vec<CreateIndex>,
    #[getter(skip)]
    schema_move: Option<Box<TableSchemaMove>>,
    #[getter(skip)]
    // A parent's history is retained by each affected ordinary child.
    // Share the validated replay list across those statement copies.
    descendants: Arc<[DescendantChange]>,
    #[getter(skip)]
    local_not_null: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct IndexAdoption {
    id: IndexId,
    original: FullName,
    destination: FullName,
    deferrable: bool,
}

impl IndexAdoption {
    pub(crate) const fn id(&self) -> IndexId {
        self.id
    }
    pub(crate) const fn destination(&self) -> &FullName {
        &self.destination
    }
    pub(crate) const fn deferrable(&self) -> bool {
        self.deferrable
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct IndexAdoptions(Vec<IndexAdoption>);

impl IndexAdoptions {
    pub(crate) fn entries(&self) -> &[IndexAdoption] {
        &self.0
    }
    pub(crate) fn destinations(&self) -> impl Iterator<Item = &FullName> {
        self.0.iter().map(IndexAdoption::destination)
    }

    pub(crate) fn foreign_key_candidates<'a>(
        &'a self,
        context: &'a impl ParseContext,
        columns: &'a [ColumnName],
        primary: Option<&'a str>,
    ) -> impl Iterator<Item = ForeignKeyCandidate<'a>> {
        self.0.iter().filter_map(move |adoption| {
            if primary.is_some_and(|name| name != adoption.destination().name().as_str()) {
                return None;
            }
            let index = context.get_index_by_id(adoption.id())?;
            let candidate = index.foreign_key_candidate(columns, None)?;
            Some(candidate.adopted(adoption.destination(), adoption.deferrable()))
        })
    }

    pub(crate) fn push(
        &mut self,
        id: IndexId,
        original: &FullName,
        destination: &FullName,
        deferrable: bool,
    ) {
        self.0.push(IndexAdoption {
            id,
            original: original.clone(),
            destination: destination.clone(),
            deferrable,
        });
    }

    pub(crate) fn contains_source(&self, id: IndexId) -> bool {
        self.0.iter().any(|adoption| adoption.id == id)
    }

    pub(crate) fn contains_destination(&self, name: &FullName) -> bool {
        self.0.iter().any(|adoption| &adoption.destination == name)
    }

    pub(crate) fn contains_constraint(&self, name: &str) -> bool {
        self.0
            .iter()
            .any(|adoption| adoption.destination.name().as_str() == name)
    }

    pub(crate) fn reuses_index_name(&self, name: &FullName) -> bool {
        for adoption in &self.0 {
            if &adoption.original == name {
                return true;
            }
            if &adoption.destination == name {
                break;
            }
        }
        false
    }

    pub(crate) fn is_ast_relation(ast: &AstAlterRelation) -> bool {
        ast.commands()
            .iter()
            .filter_map(Constraint::added_ast_constraint)
            .any(|constraint| constraint.extras().index_name().is_some())
    }
}

#[derive(Debug, Clone)]
enum AlterTableTarget {
    Pending(TableName),
    Bound(TableId),
}

impl GetSourcePathWithSpan for AlterTable {
    fn get_source_path_with_span(&self) -> &SourcePathWithSpan {
        &self.source_span
    }
}

impl AlterTable {
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.table_id() {
            visitor.schema_table(id)?;
        }
        for command in &self.commands {
            command.visit_references(visitor, None, self.table_id())?;
        }
        Ok(())
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn column_additions(
        requested: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
        applicable: bool,
        indexes: &[CreateIndex],
        sequences: &[CreateSequence],
        adopted_indexes: IndexAdoptions,
    ) -> Self {
        let mut statement = Self::new(requested, commands, source);
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected |= target.is_none() || !applicable;
        statement.addition_indexes = Some(indexes.to_vec());
        statement.addition_sequences = sequences.to_vec();
        statement.adopted_indexes = adopted_indexes;
        statement
    }

    // Allocate index identities once, before the validation and publication passes.
    pub(crate) fn resolve_indexes(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.analysis_rejected || self.is_no_op() || !self.passes.is_empty() {
            return Ok(());
        }
        if self.addition_indexes.is_none() && self.implicit_indexes.is_empty() {
            for command in &self.commands {
                if let Some(constraint) = command.added_constraint() {
                    for change in constraint.implicit_changes(&self.table)? {
                        self.implicit_indexes.push(change.into_index());
                    }
                }
            }
        }
        let target = if let Some(id) = self.table_id() {
            context.get_table_by_id(id).map(|(_, table)| table)
        } else {
            context.get_table(&self.table)
        };
        let Some(temporary) = target.map(Table::temporary) else {
            return Ok(());
        };
        if let Some(indexes) = &mut self.addition_indexes {
            for index in indexes {
                self.analysis_rejected |= !index.bind_tablespace(temporary, context)?;
            }
        } else {
            for index in &mut self.implicit_indexes {
                self.analysis_rejected |= !index.bind_tablespace(temporary, context)?;
            }
        }
        Ok(())
    }

    pub(crate) fn implicit_indexes(&self) -> &[CreateIndex] {
        &self.implicit_indexes
    }

    pub(crate) fn addition_indexes(&self) -> Option<&[CreateIndex]> {
        self.addition_indexes.as_deref()
    }
    pub(crate) const fn adoptions(&self) -> &IndexAdoptions {
        &self.adopted_indexes
    }

    pub(crate) fn addition_sequences(&self) -> &[CreateSequence] {
        &self.addition_sequences
    }

    /// Analyze ALTER TABLE or ALTER FOREIGN TABLE without applying it to the schema catalog.
    ///
    /// The context supplies the selected engine, catalog, diagnostics and source
    /// association. The returned statement retains command analysis outcomes.
    /// Catalog application performs any remaining validation.
    /// Other statement kinds are rejected as an invalid API input.
    pub fn analyze<TContext: ParseContext>(
        statement: &Statement,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let StatementNode::AlterRelation(relation) = statement.node() else {
            return AnalysisError::raise_unexpected_input("expected ALTER TABLE");
        };
        if !relation.kind().supports_table_column_attributes()
            && !matches!(relation.kind(), AlterRelationKind::ForeignTable)
        {
            return AnalysisError::raise_unexpected_input("expected ALTER TABLE relation kind");
        }
        if statement.dialect() != context.dialect() {
            return AnalysisError::raise_unexpected_input("statement and context dialects differ");
        }
        if let Some(change) = AlterForeignTable::analyze(relation, &mut context)? {
            if let AlterForeignTable::Apply(table, actions) = &change
                && actions.has_inheritance(table, &context)?
            {
                let source = context.get_source_path_with_span().cloned();
                let statement = context.execute_table_alter(
                    TableAlterRequest::new(relation, source.as_ref(), false).with_foreign(change),
                )?;
                return Ok(AstAndContextPair::new(statement, context));
            }
            return Ok(AstAndContextPair::new(
                SemAst::AlterForeignTable(Box::new(change)),
                context,
            ));
        }
        let source = context.get_source_path_with_span().cloned();
        let analyzed = context.execute_table_alter(TableAlterRequest::new(
            relation,
            source.as_ref(),
            false,
        ))?;
        Ok(AstAndContextPair::new(analyzed, context))
    }
}

#[cfg(test)]
mod analysis_only_tests {
    use crate::{ast::Dialect, context::BaseParseContext, sem::AlterTable, test_helpers};

    #[rstest::rstest]
    #[case::applicable("ALTER TABLE t ALTER COLUMN a SET NOT NULL", true)]
    #[case::rejected("ALTER TABLE t ALTER COLUMN missing SET NOT NULL", false)]
    fn analysis_retains_outcomes_without_catalog_application(
        #[case] sql: &str,
        #[case] applicable: bool,
    ) -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
        let statement = test_helpers::public_analysis_statement(sql, Dialect::postgres());
        let result = AlterTable::analyze(&statement, context)?;
        assert_eq!(
            result
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_ok(),
            applicable
        );
        let table = result
            .context()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert_eq!(
            test_helpers::column(result.context(), "a").is_not_null(),
            Some(false)
        );
        assert!(table.alter_statements().is_empty());
        Ok(())
    }
}

impl AlterTable {
    pub(crate) fn analyzed_table_actions(
        table: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut statement = Self::new(table, commands, source);
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected |= target.is_none();
        statement
    }

    pub(crate) fn analyzed_drops(
        table: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut result = Self::new(table, commands, source);
        result.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        result
    }
    pub(crate) fn analyzed_column_types(
        table: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut result = Self::new(table, commands, source);
        result.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        result.analysis_rejected |= target.is_none();
        result
    }
    pub(crate) const fn constraint_rename(&self) -> Option<&AlterObjSubCommand> {
        if let [cmd @ AlterObjSubCommand::RenameConstraint(..)] = self.commands.as_slice() {
            Some(cmd)
        } else {
            None
        }
    }
    pub(crate) fn column_rename(
        table: &TableName,
        target: Option<&TableName>,
        rename: &ColumnRename,
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut statement = Self::new(
            table,
            &[AlterObjSubCommand::analyzed_column_rename(rename)],
            source,
        );
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected = target.is_none() || !rename.can_apply();
        statement
    }
    /// Completed standalone column rename, including rejected operations.
    pub fn column_rename_change(&self) -> Option<&ColumnRename> {
        let [command] = self.commands.as_slice() else {
            return None;
        };
        command.column_rename_change()
    }

    pub(crate) fn validate_storage_changes(
        &mut self,
        original: &impl ParseContext,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self.is_no_op() || self.analysis_rejected {
            return Ok(());
        }
        let mut tablespace = false;
        let mut persistence = false;
        let mut method_changed = false;
        for command in &self.commands {
            let message = match command {
                AlterObjSubCommand::SetAccessMethod(_) if method_changed => {
                    "cannot have multiple SET ACCESS METHOD subcommands"
                }
                AlterObjSubCommand::SetAccessMethod(Ok(Some(method))) => {
                    // Only two known methods establish a change without server defaults.
                    if let Some(name) = self.resolved_target(original)
                        && let Some(table) = original.get_table_impl(name.full_name())
                        && let Some(previous) = table.access_method()
                    {
                        method_changed = previous != method;
                    }
                    continue;
                }
                AlterObjSubCommand::SetTablespace(_) if tablespace => {
                    "cannot have multiple SET TABLESPACE subcommands"
                }
                AlterObjSubCommand::SetTablespace(_) => {
                    tablespace = true;
                    continue;
                }
                AlterObjSubCommand::SetUnlogged(_) if persistence => {
                    "cannot change persistence setting twice"
                }
                AlterObjSubCommand::SetUnlogged(value) => {
                    // PostgreSQL only schedules a rewrite for a real change.
                    if let Some(name) = self.resolved_target(original)
                        && let Some(table) = original.get_table_impl(name.full_name())
                    {
                        persistence = table.is_unlogged() != *value;
                    }
                    continue;
                }
                _ => continue,
            };
            self.analysis_rejected = true;
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                message,
            ))?;
        }
        Ok(())
    }

    pub(crate) fn scheduled(mut passes: Vec<Self>) -> Self {
        if passes.len() == 1 {
            return passes.pop().expect("one pass");
        }
        let first = &passes[0];
        let commands = passes
            .iter()
            .flat_map(|pass| pass.commands.iter().cloned())
            .collect::<Vec<_>>();
        let mut result = Self::new(&first.table, &commands, &first.source_span);
        result.resolved_target.clone_from(&first.resolved_target);
        result.analysis_rejected = passes.iter().any(|pass| pass.validate_analysis().is_err());
        result.skipped = passes.iter().all(Self::is_no_op);
        result.passes = passes;
        result
    }

    pub(crate) const fn set_local_not_null(&mut self) {
        self.local_not_null = true;
    }
    pub(crate) const fn local_not_null(&self) -> bool {
        self.local_not_null
    }

    pub(crate) fn descendants(&self) -> &[DescendantChange] {
        &self.descendants
    }
    pub(crate) fn set_descendants(&mut self, changes: Vec<DescendantChange>) {
        self.descendants = changes.into();
    }

    pub(crate) fn passes(&self) -> &[Self] {
        if self.passes.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.passes
        }
    }

    pub(crate) const fn reject_application(&mut self) {
        self.analysis_rejected = true;
    }

    pub(crate) fn validate_analysis(&self) -> Result<(), AlterTableApplicationError> {
        if self.analysis_rejected && !self.is_no_op() {
            return Err(AlterTableApplicationError::Rejected);
        }
        Ok(())
    }

    pub(crate) const fn with_missing_target_skip(mut self, skipped: bool) -> Self {
        self.skipped = skipped;
        self
    }

    pub(crate) fn is_no_op(&self) -> bool {
        self.skipped
            || (!self.commands.is_empty()
                && self.commands.iter().all(AlterObjSubCommand::is_skipped))
    }

    pub(crate) fn adds_primary_key(&self) -> bool {
        self.commands.iter().any(|command| {
            command
                .added_constraint()
                .is_some_and(Constraint::is_primary_key_constraint)
        })
    }

    pub(crate) fn has_constraint_changes(&self) -> bool {
        self.commands
            .iter()
            .any(|command| matches!(command, AlterObjSubCommand::ChangeConstraint(_)))
    }

    /// Bound table identity retained by semantic analysis.
    pub const fn table_id(&self) -> Option<TableId> {
        if let Some(AlterTableTarget::Bound(id)) = self.resolved_target {
            Some(id)
        } else {
            None
        }
    }

    /// Current name of the ALTER TABLE target.
    pub fn resolved_target(&self, context: &impl ParseContext) -> Option<TableName> {
        match &self.resolved_target {
            Some(AlterTableTarget::Bound(id)) => {
                Some(TableName::from(context.get_table_by_id(*id)?.0.clone()))
            }
            Some(AlterTableTarget::Pending(name)) => Some(name.clone()),
            None => None,
        }
    }

    pub(crate) fn bind_target(&mut self, context: &impl ParseContext) {
        if let Some(AlterTableTarget::Pending(name)) = &self.resolved_target {
            self.resolved_target = context
                .get_table_impl(name.full_name())
                .map(|table| AlterTableTarget::Bound(table.id()));
        }
    }

    pub(crate) fn schema_move(&self) -> Option<&TableSchemaMove> {
        self.schema_move.as_deref()
    }

    pub(super) fn plan_schema_move(
        &mut self,
        context: &mut impl ParseContext,
        original: &TableName,
        destination: &TableName,
    ) -> Result<(), AnalysisError> {
        self.bind_target(context);
        if original == destination {
            self.skipped = true;
            return Ok(());
        }
        let Some(id) = self.table_id() else {
            return AnalysisError::raise_unexpected_none("schema move table");
        };
        let plan =
            TableSchemaMove::resolve(context, id, original.full_name(), destination.full_name())?;
        self.analysis_rejected = plan.is_none();
        self.schema_move = plan.map(Box::new);
        Ok(())
    }

    pub(crate) fn table_rename(
        table: &TableName,
        target: Option<&TableName>,
        destination: &TableName,
        permitted: bool,
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut statement = Self::new(table, &[AlterObjSubCommand::rename_to(destination)], source);
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected = target.is_none() || !permitted;
        statement
    }

    /// Destination identity retained for a standalone table rename.
    pub const fn rename_destination(&self) -> Option<&TableName> {
        let [command] = self.commands.as_slice() else {
            return None;
        };
        command.rename_destination()
    }

    pub(crate) fn column_attributes(
        table: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut statement = Self::new(table, commands, source);
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected |= target.is_none();
        statement
    }
    pub(crate) fn validate_check_names(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let mut names = ConstraintNames::default();
        let mut reported = ConstraintNames::default();
        for command in &self.commands {
            if let Some(constraint) = command.added_constraint() {
                let name = constraint.name();
                names.reserve(name);
            }
        }
        for command in &mut self.commands {
            if let AlterObjSubCommand::AddConstraint(Constraint::Check(check)) = command
                && names.is_duplicate(check.name())
                && reported.reserve(check.name())
            {
                check.reject_duplicate_name(context)?;
                self.analysis_rejected = true;
            }
        }
        Ok(())
    }

    pub(crate) fn reuses_added_column_not_null(&self, constraint: &Constraint) -> bool {
        let Constraint::NotNull(value, true) = constraint else {
            return false;
        };
        self.commands
            .iter()
            .filter_map(AlterObjSubCommand::column_addition)
            .filter_map(ColumnAddition::definition)
            .any(|column| {
                column.name().as_ref() == Some(value.column_name())
                    && column
                        .named_not_null()
                        .is_some_and(|existing| existing.accepts_redeclaration(value))
            })
    }

    pub(crate) fn conflicting_constraint(&self, table: &Table) -> Option<String> {
        let mut names = ConstraintNames::default();
        for command in &self.commands {
            if let Some(constraint) = command.added_constraint()
                && !table.reuses_not_null(constraint)
            {
                let name = constraint.name();
                if !name.is_empty()
                    && (table.has_stored_constraint_name(name) || !names.reserve(name))
                {
                    return Some(name.to_owned());
                }
            }
        }
        None
    }

    pub(crate) fn applied_owner(&self) -> Option<&OwnerSpecification> {
        self.commands
            .iter()
            .rev()
            .find_map(AlterObjSubCommand::applied_owner)
    }

    pub(crate) fn resolved_commands(
        requested: &TableName,
        target: Option<&TableName>,
        commands: &[AlterObjSubCommand],
        source: &SourcePathWithSpan,
    ) -> Self {
        let mut statement = Self::new(requested, commands, source);
        statement.resolved_target = target.cloned().map(AlterTableTarget::Pending);
        statement.analysis_rejected |= target.is_none();
        statement
    }

    pub(crate) fn new(
        table: &TableName,
        commands: &[AlterObjSubCommand],
        source_span: &SourcePathWithSpan,
    ) -> Self {
        Self {
            table: table.clone(),
            commands: commands.to_vec(),
            source_span: source_span.clone(),
            analysis_rejected: commands
                .iter()
                .any(|command| !command.declaration_can_apply()),
            skipped: false,
            resolved_target: None,
            addition_indexes: None,
            addition_sequences: Vec::new(),
            adopted_indexes: IndexAdoptions::default(),
            passes: Vec::new(),
            implicit_indexes: Vec::new(),
            schema_move: None,
            descendants: Arc::default(),
            local_not_null: false,
        }
    }
}

/// Completed analysis outcomes that prevent catalog publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewAlterRejection {
    /// The requested relation was absent.
    Missing(FullName),
    /// IF EXISTS skipped an absent relation.
    Skipped(FullName),
    /// The resolved relation cannot be altered using this spelling.
    WrongKind(FullName),
    /// The requested output column was absent.
    MissingColumn(ColumnName),
    /// An output column already uses the requested name.
    DuplicateColumn(ColumnName),
    /// The destination schema was absent.
    MissingSchema(FullName),
    /// A view, row type, index or owned sequence would collide.
    Occupied(FullName),
    /// The owner filter did not resolve.
    InvalidOwner(OwnerSpecification),
    /// A requested tablespace was absent.
    MissingTablespace(String),
    /// The owner of a possible match is unknown.
    Indeterminate(FullName),
    /// The command at this zero-based position failed validation.
    InvalidAction(usize),
}

/// Analyzed ALTER VIEW statement.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct AlterView {
    #[getter(skip)]
    rejected: Option<Box<(ViewAlterRejection, Statement)>>,
    #[getter(skip)]
    bulk_targets: Option<Vec<ViewId>>,
    bulk_source: Option<TablespaceReference>,
    bulk_owners: Vec<OwnerSpecification>,
    view: Option<ViewId>,
    #[getter(skip)]
    ineligible_relation: Option<FullName>,
    commands: Vec<AlterObjSubCommand>,
    #[getter(skip)]
    source_location: Option<SourcePathWithSpan>,
}

impl AlterView {
    /// Whether this statement can update the catalog, independent of diagnostics.
    pub fn can_apply(&self) -> bool {
        self.rejected.is_none()
            && self.replica_identity_applicability() != Some(false)
            && self
                .commands
                .iter()
                .all(AlterObjSubCommand::declaration_can_apply)
    }

    /// Recorded failure or IF EXISTS skip for view-specific operations.
    pub fn rejection(&self) -> Option<&ViewAlterRejection> {
        self.rejected.as_deref().map(|(reason, _)| reason)
    }

    /// Original syntax for a rejected or skipped view-specific operation.
    pub fn rejected_statement(&self) -> Option<&Statement> {
        self.rejected.as_deref().map(|(_, request)| request)
    }

    pub(crate) fn rejected(mut self, ast: &AstAlterRelation, reason: ViewAlterRejection) -> Self {
        let span = self
            .source_location()
            .map_or(StringSpan::default(), |source| *source.span());
        let request = Statement::from_node(
            StatementNode::AlterRelation(ast.clone()),
            Dialect::postgres(),
            span,
        );
        self.rejected = Some(Box::new((reason, request)));
        self
    }

    /// Source location of this ALTER statement, when available.
    pub const fn source_location(&self) -> Option<&SourcePathWithSpan> {
        self.source_location.as_ref()
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        let mut binding = None;
        if let Some(targets) = &self.bulk_targets {
            for id in targets {
                visitor.schema_view(*id)?;
            }
        }
        if let Some(id) = self.view {
            visitor.schema_view(id)?;
        } else if let Some(name) = &self.ineligible_relation {
            if self
                .replica_identity_change()
                .is_some_and(|change| change.resolved_relation_kind() == Some(Kind::Table))
            {
                visitor.schema_relation(name, false)?;
                binding = Some((name, false));
            } else {
                visitor.schema_relation_identity(name)?;
            }
        }
        for command in &self.commands {
            if let Some(id) = self.view {
                match command {
                    AlterObjSubCommand::SetColumnDefault(column, _)
                    | AlterObjSubCommand::DropColumnDefault(column) => {
                        visitor.schema_view_column(id, column)?;
                    }
                    _ => (),
                }
            }
            command.visit_references(visitor, binding, None)?;
        }
        Ok(())
    }

    fn replica_identity_change(&self) -> Option<&ReplicaIdentityChange> {
        self.commands
            .iter()
            .find_map(AlterObjSubCommand::replica_identity_change)
    }

    pub(crate) fn replica_identity_applicability(&self) -> Option<bool> {
        self.replica_identity_change().map(|_| {
            self.commands
                .iter()
                .all(|command| !command.is_skipped() && command.declaration_can_apply())
        })
    }

    pub(crate) fn new(
        view: Option<ViewId>,
        ineligible_relation: Option<&FullName>,
        commands: &[AlterObjSubCommand],
        source: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self {
            view,
            rejected: None,
            bulk_targets: None,
            bulk_source: None,
            bulk_owners: Vec::new(),
            ineligible_relation: ineligible_relation.cloned(),
            commands: commands.to_vec(),
            source_location: source.cloned(),
        }
    }

    pub(crate) fn move_all(
        targets: Vec<ViewId>,
        from: TablespaceReference,
        destination: TablespaceReference,
        owners: Vec<OwnerSpecification>,
        source: Option<&SourcePathWithSpan>,
    ) -> Self {
        let mut change = Self::new(
            None,
            None,
            &[AlterObjSubCommand::SetTablespace(destination)],
            source,
        );
        change.bulk_targets = Some(targets);
        change.bulk_source = Some(from);
        change.bulk_owners = owners;
        change
    }

    pub(crate) fn apply<C: ParseContext>(&self, mut context: C) -> Result<C, AnalysisError> {
        if !self.can_apply() {
            return Ok(context);
        }
        let Some(targets) = &self.bulk_targets else {
            return context.apply_alter_view(self);
        };
        for id in targets {
            let change = Self::new(Some(*id), None, &self.commands, self.source_location());
            context = context.apply_alter_view(&change)?;
        }
        Ok(context)
    }
}

#[derive(Debug, Clone)]
pub enum AlterObjSubCommand {
    /// A command whose target validation rejected the operation.
    Rejected(Box<Self>),
    /// The target rejected a default change before expression analysis.
    RejectedDefaultTarget(ColumnName),
    /// Completed trigger or rule activation.
    Activation(ActivationChange),
    /// Completed row-security action and target outcome.
    RowSecurity(RowSecurityChange),
    /// Change the relation replica identity.
    ReplicaIdentity(ReplicaIdentityChange),
    /// An analyzed PostgreSQL column-attribute operation.
    ColumnAttributes(Box<AlterColumnAttributes>),
    /// Analyzed column type conversion, without catalog application.
    ColumnType(Box<AlterColumnType>),
    /// Parser-retained SQLite column definition replacement and its engine rejection.
    ColumnDefinition(Box<AlterColumnDefinition>),
    ChangeOwner(OwnerSpecification),
    SetColumnDefault(ColumnName, Box<SemScalarExpr>),
    /// A table column default with its bound expression references.
    SetTableColumnDefault(Box<DefaultColumnConstraint>),
    /// Remove a column default.
    DropColumnDefault(ColumnName),
    AddConstraint(Constraint),
    /// Analyzed constraint change with catalog application deferred to #1146.
    ChangeConstraint(Box<AlterConstraint>),
    ClusterOn(String),
    DropCluster,
    SetUnlogged(bool),
    DropOids,
    SetTablespace(TablespaceReference),
    /// INHERIT or NO INHERIT.
    Inheritance(Box<InheritanceChange>),
    /// Attach, detach or finalize a partition.
    Partition(Box<PartitionChange>),
    /// OF or NOT OF.
    TypedTable(Box<TypedTableChange>),
    SetAccessMethod(Result<Option<String>, String>),
    Storage(IndexStorageChange),
    /// Materialized view column storage strategy.
    ColumnStorage(ColumnName, String),
    /// Register an automatic extension dependency.
    DependsOnExtension(String),
    /// Remove an automatic extension dependency.
    NoDependsOnExtension(String),
    /// Materialized view column compression method.
    ColumnCompression(ColumnName, String),

    RenameTo(TableName),
    AddColumn(Box<ColumnAddition>),
    AlterColumn(ColumnName, ColumnDefinition),
    RenameColumn(Box<ColumnRename>),
    /// Constraint rename with the resolved affected tables and optional backing index.
    RenameConstraint(
        ConstraintName,
        ConstraintName,
        Vec<DependencyIdentity>,
        Option<Box<IndexRename>>,
    ),
    /// Analyzed removal, without schema-catalog application.
    DropColumn(Box<ColumnDrop>),
}

/// A resolved backing-index rename accompanying a constraint rename.
#[derive(Debug, Clone)]
pub struct IndexRename {
    id: IndexId,
    destination: FullName,
}

impl IndexRename {
    pub(crate) fn new(id: IndexId, destination: &FullName) -> Self {
        Self {
            id,
            destination: destination.clone(),
        }
    }

    pub(crate) const fn id(&self) -> IndexId {
        self.id
    }

    pub(crate) const fn destination(&self) -> &FullName {
        &self.destination
    }
}

impl AlterObjSubCommand {
    pub(crate) const fn resolved_tablespace(&self) -> Option<TablespaceId> {
        if let Self::SetTablespace(reference) = self {
            reference.id()
        } else {
            None
        }
    }

    pub(crate) const fn activation(change: ActivationChange) -> Self {
        Self::Activation(change)
    }

    pub(crate) fn row_security(change: &RowSecurityChange) -> Self {
        Self::RowSecurity(change.clone())
    }

    /// Analyzed row-security operation, including skipped and rejected targets.
    pub const fn row_security_change(&self) -> Option<&RowSecurityChange> {
        if let Self::RowSecurity(change) = self {
            Some(change)
        } else {
            None
        }
    }

    pub(crate) fn replica_identity(change: &ReplicaIdentityChange) -> Self {
        Self::ReplicaIdentity(change.clone())
    }

    /// Replica identity change retained by this action.
    pub const fn replica_identity_change(&self) -> Option<&ReplicaIdentityChange> {
        if let Self::ReplicaIdentity(change) = self {
            Some(change)
        } else {
            None
        }
    }

    fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        relation: Option<(&FullName, bool)>,
        table: Option<TableId>,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Rejected(command) => command.visit_references(visitor, relation, table),
            Self::ColumnAttributes(change) => {
                if let Some(definition) = change.binding().definition()
                    && let Some(column) = definition.name()
                {
                    Self::visit_column(visitor, relation, table, column)?;
                }
                Ok(())
            }
            Self::SetColumnDefault(column, expression) => {
                Self::visit_column(visitor, relation, table, column)?;
                expression.visit(visitor)
            }
            Self::SetTableColumnDefault(default) => {
                Self::visit_column(visitor, relation, table, default.column_name())?;
                default.expr().visit(visitor)
            }
            Self::DropColumnDefault(column) | Self::RejectedDefaultTarget(column) => {
                Self::visit_column(visitor, relation, table, column)?;
                Ok(())
            }
            Self::AddConstraint(constraint) => constraint.visit_references(visitor),
            Self::ChangeConstraint(change) => change.visit_references(visitor),
            Self::AddColumn(addition) => {
                if let Some(definition) = addition.definition() {
                    definition.visit_references(visitor)?;
                }
                for constraint in addition.constraints() {
                    constraint.visit_references(visitor)?;
                }
                Ok(())
            }
            Self::AlterColumn(_, definition) => definition.visit_references(visitor),
            Self::ColumnType(change) => {
                if change.original().is_some() {
                    Self::visit_column(visitor, relation, table, change.column())?;
                }
                if let Some(target) = change.value().target() {
                    visitor.schema_type(target)?;
                }
                if let Some(expression) = change.value().expression() {
                    expression.visit(visitor)?;
                }
                Ok(())
            }
            Self::ColumnDefinition(change) => change.requested().visit_references(visitor),
            Self::ReplicaIdentity(change) => {
                if let Some(index) = change.resolved_index() {
                    visitor.schema_relation_identity(index)?;
                }
                Ok(())
            }
            Self::RenameColumn(change) => {
                if let Some(source) = change.source()
                    && let Some(column) = source.name()
                {
                    Self::visit_column(visitor, relation, table, column)?;
                }
                Ok(())
            }
            Self::DropColumn(change) => {
                if change.original().is_some() {
                    Self::visit_column(visitor, relation, table, change.requested())?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn visit_column(
        visitor: &mut impl SemanticVisitor,
        relation: Option<(&FullName, bool)>,
        table: Option<TableId>,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = table {
            visitor.schema_table_column(id, column)
        } else if let Some((name, view)) = relation {
            visitor.schema_column(name, view, column)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod test_alter_column_reference_traversal {
    use crate::test_helpers;

    #[rstest::rstest]
    #[case::not_null(
        "ALTER TABLE items ALTER COLUMN legacy SET NOT NULL",
        "table",
        "items",
        true
    )]
    #[case::drop_not_null(
        "ALTER TABLE items ALTER COLUMN legacy DROP NOT NULL",
        "table",
        "items",
        true
    )]
    #[case::set_default(
        "ALTER TABLE items ALTER COLUMN legacy SET DEFAULT 'x'",
        "table",
        "items",
        true
    )]
    #[case::view_set_default(
        "ALTER VIEW old_view ALTER COLUMN legacy SET DEFAULT 'x'",
        "view",
        "old_view",
        true
    )]
    #[case::view_drop_default(
        "ALTER VIEW old_view ALTER COLUMN legacy DROP DEFAULT",
        "view",
        "old_view",
        true
    )]
    #[case::missing_column(
        "ALTER TABLE items ALTER COLUMN absent SET NOT NULL",
        "table",
        "items",
        false
    )]
    fn observes_destination_column(
        #[case] sql: &str,
        #[case] kind: &str,
        #[case] name: &str,
        #[case] occurred: bool,
    ) -> testresult::TestResult {
        let config = test_helpers::target(kind, name, Some("legacy"));
        let mut pair = test_helpers::deprecated_lint_analyze(sql, &config)?;
        let observations = pair.lint_deprecated()?;
        assert_eq!(
            observations.entries()[0].occurred(),
            occurred,
            "{:?}",
            pair.context().problems()
        );
        Ok(())
    }
}

impl AlterObjSubCommand {
    fn is_skipped(&self) -> bool {
        match self {
            Self::Activation(change) => {
                matches!(change.outcome(), ActivationOutcome::Skipped)
            }
            Self::ReplicaIdentity(change) => change.outcome() == ReplicaIdentityOutcome::Skipped,
            Self::RowSecurity(change) => change.outcome() == RowSecurityOutcome::Skipped,
            Self::ChangeConstraint(change) => change.outcome() == ConstraintChangeOutcome::NoOp,
            Self::DropColumn(change) => change.outcome() == ColumnDropOutcome::Skipped,
            Self::AddColumn(addition) => addition.is_skipped(),
            Self::ColumnAttributes(change) => change.skips_missing_expression(),
            _ => false,
        }
    }

    pub(super) fn declaration_can_apply(&self) -> bool {
        match self {
            Self::Rejected(_) | Self::RejectedDefaultTarget(_) => false,
            Self::SetTablespace(reference) => reference.id().is_some(),
            Self::Partition(change) => change.applicable(),
            Self::Inheritance(change) => *change.applicable(),
            Self::TypedTable(change) => *change.applicable(),
            Self::SetAccessMethod(method) => method.is_ok(),
            Self::ChangeOwner(owner) => owner.can_apply(),
            Self::RowSecurity(change) => change.can_apply() || self.is_skipped(),
            Self::ReplicaIdentity(change) => change.can_apply() || self.is_skipped(),
            Self::Activation(change) => change.can_apply() || self.is_skipped(),
            Self::ChangeConstraint(change) => change.outcome() != ConstraintChangeOutcome::Rejected,
            Self::ColumnAttributes(change) => change.can_apply(),
            Self::ColumnType(change) => change.is_valid(),
            Self::DropColumn(change) => change.is_locally_applicable(),
            Self::ColumnDefinition(change) => change.is_valid(),
            Self::AddConstraint(constraint)
                if matches!(
                    constraint,
                    Constraint::NotNull(..) | Constraint::Exclusion(_)
                ) || constraint.period_column().is_some()
                    || constraint
                        .as_foreign_key()
                        .is_some_and(|key| key.temporal_key().is_some()) =>
            {
                constraint.declaration_validation_passed()
            }
            Self::AddConstraint(constraint) => {
                constraint.as_check().is_none_or(|check| check.can_apply())
            }
            Self::RenameColumn(rename) => rename.can_apply(),
            Self::AddColumn(addition) => addition.can_apply(),
            Self::AlterColumn(_, column) => column.declaration_can_apply(),
            _ => true,
        }
    }

    const fn rename_destination(&self) -> Option<&TableName> {
        if let Self::RenameTo(name) = self {
            Some(name)
        } else {
            None
        }
    }

    pub(crate) fn column_definition(value: &AlterColumnDefinition) -> Self {
        Self::ColumnDefinition(Box::new(value.clone()))
    }
    /// Completed parser-retained SQLite replacement analysis, including rejection.
    pub fn column_definition_change(&self) -> Option<&AlterColumnDefinition> {
        if let Self::ColumnDefinition(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn column_type(value: &AlterColumnType) -> Self {
        Self::ColumnType(Box::new(value.clone()))
    }
    /// Completed column type analysis, including invalid operations.
    pub fn column_type_change(&self) -> Option<&AlterColumnType> {
        if let Self::ColumnType(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn column_attributes(value: &AlterColumnAttributes) -> Self {
        Self::ColumnAttributes(Box::new(value.clone()))
    }
    /// Retained column binding, requested action, and validation outcomes.
    pub fn column_attribute_change(&self) -> Option<&AlterColumnAttributes> {
        if let Self::ColumnAttributes(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn apply_column_attributes(&self, table: &mut Table) {
        if let Self::ColumnAttributes(value) = self {
            value.apply(table);
        }
    }
    pub(crate) fn addition_indexes(
        &self,
        table: &TableName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        if let Some(constraint) = self.added_constraint() {
            constraint.addition_indexes(table)
        } else {
            Ok(Vec::new())
        }
    }
    pub(crate) const fn added_constraint(&self) -> Option<&Constraint> {
        if let Self::AddConstraint(constraint) = self {
            Some(constraint)
        } else {
            None
        }
    }

    const fn applied_owner(&self) -> Option<&OwnerSpecification> {
        if let Self::ChangeOwner(owner) = self
            && owner.can_apply()
        {
            Some(owner)
        } else {
            None
        }
    }

    pub(crate) fn resolved_owner(owner: &OwnerSpecification) -> Self {
        Self::ChangeOwner(owner.clone())
    }
    pub(crate) fn rejected_default_target(column: &ColumnName) -> Self {
        Self::RejectedDefaultTarget(column.clone())
    }

    pub(crate) fn drop_column_default(column: &ColumnName) -> Self {
        Self::DropColumnDefault(column.clone())
    }
    pub(crate) fn column_default(column: &ColumnName, expression: &SemScalarExpr) -> Self {
        Self::SetColumnDefault(column.clone(), Box::new(expression.clone()))
    }
    pub(crate) fn add_constraint(constraint: &Constraint) -> Self {
        Self::AddConstraint(constraint.clone())
    }
    pub(crate) fn cluster_on(index: &str) -> Self {
        Self::ClusterOn(index.to_owned())
    }
    pub(crate) fn rename_to(table: &TableName) -> Self {
        Self::RenameTo(table.clone())
    }
    pub(crate) fn add_column(addition: &ColumnAddition) -> Self {
        Self::AddColumn(Box::new(addition.clone()))
    }
    /// Completed ADD COLUMN declaration, including skipped and rejected requests.
    pub fn column_addition(&self) -> Option<&ColumnAddition> {
        if let Self::AddColumn(addition) = self {
            Some(addition)
        } else {
            None
        }
    }
    pub(crate) fn analyzed_column_rename(rename: &ColumnRename) -> Self {
        Self::RenameColumn(Box::new(rename.clone()))
    }
    /// Completed column-rename semantics.
    pub fn column_rename_change(&self) -> Option<&ColumnRename> {
        if let Self::RenameColumn(rename) = self {
            Some(rename)
        } else {
            None
        }
    }
    pub(crate) fn drop_column(change: &ColumnDrop) -> Self {
        Self::DropColumn(Box::new(change.clone()))
    }
    /// Completed DROP COLUMN analysis, including skipped and rejected requests.
    pub fn column_drop(&self) -> Option<&ColumnDrop> {
        if let Self::DropColumn(change) = self {
            Some(change)
        } else {
            None
        }
    }
}

impl AlterObjSubCommand {
    pub(crate) fn validate_for_view(
        &self,
        context: &mut impl ParseContext,
        view: &View,
        view_name: &FullName,
    ) -> Result<bool, AnalysisError> {
        let name = match self {
            Self::SetColumnDefault(name, _) | Self::DropColumnDefault(name) => name,
            Self::ChangeOwner(owner) => return Ok(owner.can_apply()),
            Self::Storage(change) => return view.validate_options(context, change),
            _ => return Ok(true),
        };
        if view.has_column(name) {
            return Ok(true);
        }
        context.report_analysis_problem(AnalysisProblem::view(
            &ViewProblem::unknown_default_column(view_name, name.as_str()),
        ))?;
        Ok(false)
    }
}
