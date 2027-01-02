//! Analysis owned by the semantic definitions in this module.

mod inheritance;
pub(crate) use self::inheritance::DescendantChange;

use crate::{
    AstAndContextPair,
    ast::{
        AlterCommand as AstAlterCommand, AlterOperation, AlterRelation as AstAlterRelation,
        AlterRelationKind as AstAlterRelationKind, ColumnConstraint as AstColumnConstraint,
        Dialect as AstDialect, Name, Role as AstRole,
    },
    catalog_objects::{TablespaceMember, View},
    context::{
        AlterTableApplicationError, ParseContext, SchemaFileContext, TypeId,
        dependency::DependencyIdentity,
    },
    names::{FullName, LocalName, SchemaName, TableName},
    sem::{
        ActivationChange, AlterColumnDefinition, AlterColumnType, AlterConstraint,
        AlterForeignTable, AlterIndex, AlterObjSubCommand, AlterSequence, AlterTable, AlterView,
        AnalysisError, AnalysisProblem, ColumnAddition, ColumnAttributeAction, ColumnDrop,
        ColumnRename, Constraint, EngineFeatureValidation, IndexAlteration, Kind, OwnerMatch,
        OwnerSpecification, ReplicaIdentityChange, ResolutionFailure, RowSecurityChange, SemAst,
        SourcePathWithSpan, TablespaceReference, ViewAlterRejection,
        alter_index::IndexTarget,
        alter_table::IndexAdoptions,
        expand_type_search_path,
        problem::{IndexProblem, ViewProblem},
        search_path::{expand_relation_search_path, postgres_creation_schema},
    },
};

/// PostgreSQL execution order for the supported table operations.
/// Declaration handlers complete key and expression work against the prospective row.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum AlterPass {
    Drop,
    Type,
    Declare,
    Attributes,
    Constraints,
    Miscellaneous,
}

impl AlterPass {
    pub(crate) fn postgres(command: &AstAlterCommand) -> Self {
        match command {
            AstAlterCommand::DropColumn(_) => Self::Drop,
            AstAlterCommand::AddColumn(_) | AstAlterCommand::Constraint(_) => Self::Declare,
            AstAlterCommand::Postgres(command) => match command.operation() {
                AlterOperation::DropColumn
                | AlterOperation::DropConstraint
                | AlterOperation::DropNotNull
                | AlterOperation::DropExpression => Self::Drop,
                AlterOperation::AlterColumnType => Self::Type,
                AlterOperation::AddColumn | AlterOperation::AddConstraint => Self::Declare,
                AlterOperation::SetNotNull => Self::Attributes,
                AlterOperation::AlterConstraint | AlterOperation::ColumnDefault => {
                    Self::Constraints
                }
                _ => Self::Miscellaneous,
            },
            _ => Self::Miscellaneous,
        }
    }
}

/// A table statement and its source association for context-owned execution.
pub struct TableAlterRequest<'a> {
    ast: &'a AstAlterRelation,
    source: Option<&'a SourcePathWithSpan>,
    publish: bool,
    foreign: Option<AlterForeignTable>,
}

impl<'a> TableAlterRequest<'a> {
    pub(crate) const fn new(
        ast: &'a AstAlterRelation,
        source: Option<&'a SourcePathWithSpan>,
        publish: bool,
    ) -> Self {
        Self {
            ast,
            source,
            publish,
            foreign: None,
        }
    }

    pub(crate) fn with_foreign(mut self, change: AlterForeignTable) -> Self {
        self.foreign = Some(change);
        self
    }
    pub(crate) const fn publishes(&self) -> bool {
        self.publish
    }

    // Keep coordinated declarations together so checks can bind forward references.
    fn schedule(&self, dialect: AstDialect) -> Vec<AstAlterRelation> {
        if dialect != AstDialect::postgres() {
            return vec![self.ast.clone()];
        }
        let mut ordered = self.ast.commands().clone();
        ordered.sort_by_key(AlterPass::postgres);
        if AlterColumnType::is_ast_relation(self.ast)
            && !AlterColumnType::supports_commands(&ordered)
        {
            todo!("unsupported ALTER COLUMN TYPE combination (#1057, #1077)");
        }
        // Keep one dependency inventory for successive removals of the same kind.
        // Replica identity can resolve to a view, which owns its complete action list.
        ordered
            .chunk_by(|left, right| match (left, right) {
                (AstAlterCommand::Postgres(a), AstAlterCommand::Postgres(b)) => {
                    matches!(
                        (a.operation(), b.operation()),
                        (
                            AlterOperation::AlterColumnType,
                            AlterOperation::AlterColumnType
                        ) | (AlterOperation::DropColumn, AlterOperation::DropColumn)
                            | (
                                AlterOperation::DropConstraint,
                                AlterOperation::DropConstraint
                            )
                            | (
                                AlterOperation::ReplicaIdentity,
                                AlterOperation::ReplicaIdentity
                            )
                    ) || (AlterPass::postgres(left) == AlterPass::Declare
                        && AlterPass::postgres(right) == AlterPass::Declare)
                }
                _ => false,
            })
            .map(|commands| self.ast.with_commands(commands.to_vec()))
            .collect()
    }

    pub(crate) fn analyze(
        &self,
        context: &mut SchemaFileContext,
        original: &SchemaFileContext,
    ) -> Result<SemAst, AnalysisError> {
        if let Some(change) = self.foreign.clone() {
            return self.analyze_foreign(change, context);
        }
        let schedule = self.schedule(context.dialect());
        let mut completed = Vec::new();
        for ast in &schedule {
            // Type application is still unsupported (#1057). Analyze the whole
            // type pass together for duplicate detection and original-row USING.
            let types = AlterColumnType::is_ast_relation(ast);
            let result = if types {
                AlterColumnType::analyze_relation(ast, context, self.source, original)?
            } else {
                RelationAlteration::analyze_pass(ast, context, self.source)?
            };
            let SemAst::AlterTable(mut table) = result else {
                return Ok(result);
            };
            if let Some(id) = table.table_id()
                && RelationAlteration::local_not_null(ast, context, &DependencyIdentity::table(id))
            {
                table.set_local_not_null();
            }
            self.stage_pass(ast, context, &mut table, types, schedule.len())?;
            completed.push(table);
        }
        let mut statement = AlterTable::scheduled(completed);
        statement.validate_storage_changes(original, context)?;
        if self.publish
            && !statement.is_no_op()
            && statement.validate_analysis().is_ok()
            && AlterColumnType::is_ast_relation(self.ast)
        {
            todo!("ALTER COLUMN TYPE catalog application (#1057)");
        }
        Ok(SemAst::AlterTable(statement))
    }

    fn stage_pass(
        &self,
        ast: &AstAlterRelation,
        context: &mut SchemaFileContext,
        table: &mut AlterTable,
        types: bool,
        schedule_len: usize,
    ) -> Result<(), AnalysisError> {
        let plan = if !types
            && !table.is_no_op()
            && context.dialect() == AstDialect::postgres()
            && let Some(id) = table.table_id()
        {
            inheritance::Propagation::new(ast, DependencyIdentity::table(id), context)
        } else {
            None
        };
        if !types && (self.publish || schedule_len > 1 || plan.is_some()) {
            let validation = context.validate_alter_pass(table).and_then(|()| {
                if let Some(plan) = plan {
                    let mut changes = Vec::new();
                    plan.stage(self, context, &mut changes)?;
                    table.set_descendants(changes);
                }
                Ok(())
            });
            match validation {
                Ok(()) => {}
                // A rejection rules out publication, but later commands
                // still need bindings and independent semantic outcomes.
                Err(AlterTableApplicationError::Rejected) => table.reject_application(),
                Err(AlterTableApplicationError::Fatal(error)) => return Err(error),
            }
        }
        Ok(())
    }

    fn analyze_foreign(
        &self,
        mut change: AlterForeignTable,
        context: &mut SchemaFileContext,
    ) -> Result<SemAst, AnalysisError> {
        if let AlterForeignTable::Apply(table, actions) = &mut change {
            let id = DependencyIdentity::foreign_table(table.id());
            if let Some(plan) = inheritance::Propagation::new(self.ast, id, context) {
                context.publish_foreign_table(table.id(), actions)?;
                match plan.stage(self, context, actions.descendants_mut()) {
                    Ok(()) => {}
                    Err(AlterTableApplicationError::Rejected) => {
                        change = AlterForeignTable::Reject(table.name().clone(), Some(table.id()))
                    }
                    Err(AlterTableApplicationError::Fatal(error)) => return Err(error),
                }
            }
        }
        Ok(SemAst::alter_foreign_table(change))
    }
}

#[cfg(test)]
mod scheduled_table_tests {
    use crate::{
        ast::Dialect,
        names::ColumnName,
        sem::{AlterTable, PgBuiltInType},
        test_helpers,
    };

    #[rstest::rstest]
    #[case::old_default("16", "SET ACCESS METHOD DEFAULT")]
    #[case::persistence("17", "SET UNLOGGED, SET LOGGED")]
    #[case::tablespace("17", "SET TABLESPACE one, SET TABLESPACE two")]
    fn rejected_physical_settings(
        #[case] version: &str,
        #[case] change: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", version)?;
        let context = test_helpers::apply(
            context,
            "CREATE TABLESPACE one LOCATION '/catalog-fixture';
             CREATE TABLESPACE two LOCATION '/catalog-fixture';",
        )?;
        let result = test_helpers::checks_apply(
            context,
            &format!("ALTER TABLE t SET (custom=2), {change}"),
        )?;
        assert!(
            result
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        assert_eq!(result.context().problems()[0].code(), "query_analysis");
        let table = result
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert!(table.storage_parameters().is_empty());
        assert!(table.alter_statements().is_empty());
        Ok(())
    }

    #[test]
    fn repeated_table_method_changes_are_atomic() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE ACCESS METHOD am1 TYPE TABLE HANDLER handler1;
             CREATE ACCESS METHOD am2 TYPE TABLE HANDLER handler2;
             CREATE TABLE t(a int4) USING am1",
        )?;
        let rejected = test_helpers::checks_apply(
            context,
            "ALTER TABLE t ADD COLUMN b int4, SET ACCESS METHOD am2, SET ACCESS METHOD am1",
        )?;
        assert!(
            rejected
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        assert_eq!(rejected.context().problems()[0].code(), "query_analysis");
        let table = rejected
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert!(!table.has_column(&ColumnName::from("b")));
        assert_eq!(table.access_method(), Some("am1"));
        let accepted = test_helpers::checks_apply(
            rejected.into_context(),
            "ALTER TABLE t SET ACCESS METHOD am1, SET ACCESS METHOD am2",
        )?;
        let table = accepted
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert_eq!(table.access_method(), Some("am2"));
        Ok(())
    }

    #[test]
    fn physical_settings_clear_method_and_cluster() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE ACCESS METHOD app_method TYPE TABLE HANDLER app_handler;
             CREATE TABLE t(a integer);
             CREATE INDEX idx ON t(a)",
        )?;
        let result = test_helpers::checks_apply(
            context,
            "ALTER TABLE t CLUSTER ON idx, SET ACCESS METHOD app_method",
        )?;
        let table = result
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert_eq!(table.access_method(), Some("app_method"));
        assert_eq!(table.clustered_on(), Some("idx"));
        let result = test_helpers::checks_apply(
            result.into_context(),
            "ALTER TABLE t SET WITHOUT CLUSTER, SET ACCESS METHOD DEFAULT",
        )?;
        let table = result
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert_eq!(table.access_method(), None);
        assert_eq!(table.clustered_on(), None);
        Ok(())
    }

    #[test]
    fn physical_settings() -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
        let context = test_helpers::apply(
            context,
            "CREATE TABLESPACE data LOCATION '/catalog-fixture'",
        )?;
        let result = test_helpers::checks_apply(
            context,
            "ALTER TABLE t SET UNLOGGED, SET TABLESPACE data, SET WITHOUT CLUSTER, SET WITHOUT OIDS, SET (custom=1, toast.custom=2), SET (custom=3), RESET (toast.custom)",
        )?;
        let table = result
            .context()
            .as_catalog()
            .get_table(&test_helpers::table_name())
            .unwrap();
        assert!(table.is_unlogged());
        assert_eq!(table.tablespace(), Some("data"));
        let [entry] = table.storage_parameters() else {
            panic!("expected one option")
        };
        assert_eq!(entry.name(), "custom");
        assert_eq!(entry.value(), Some("3"));
        assert_eq!(entry.namespace(), None);
        let result = test_helpers::checks_apply(
            result.into_context(),
            "ALTER TABLE t SET LOGGED, SET ACCESS METHOD absent",
        )?;
        assert!(
            result
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        assert!(
            result
                .context()
                .as_catalog()
                .get_table(&test_helpers::table_name())
                .unwrap()
                .is_unlogged()
        );
        let result = test_helpers::checks_apply(
            result.into_context(),
            "ALTER TABLE t SET LOGGED, SET ACCESS METHOD DEFAULT",
        )?;
        assert!(
            !result
                .context()
                .as_catalog()
                .get_table(&test_helpers::table_name())
                .unwrap()
                .is_unlogged()
        );
        test_helpers::assert_select_nullability(result.into_context(), "a", Some(false))?;
        Ok(())
    }

    #[test]
    fn rejected_pass_retains_later_bindings_without_publication() -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
        let result = test_helpers::checks_apply(
            context,
            "ALTER TABLE t ALTER COLUMN absent SET NOT NULL, ALTER COLUMN a SET NOT NULL",
        )?;
        let alter = result.ast().alter_table_statement().unwrap();
        assert!(alter.validate_analysis().is_err());
        let [missing, resolved] = alter.commands().as_slice() else {
            panic!("expected both ALTER commands");
        };
        let missing = missing.column_attribute_change().unwrap();
        assert!(!missing.can_apply());
        assert!(missing.binding().definition().is_none());
        assert_eq!(result.context().problems().len(), 1);
        assert_eq!(
            result.context().problems()[0].code(),
            "alter_column_missing_column"
        );
        let resolved = resolved.column_attribute_change().unwrap();
        assert!(resolved.can_apply());
        assert_eq!(
            resolved.binding().definition().unwrap().is_not_null(),
            Some(false)
        );
        assert!(
            result
                .context()
                .as_catalog()
                .get_table(&test_helpers::table_name())
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        test_helpers::assert_select_nullability(result.into_context(), "a", Some(false))?;
        Ok(())
    }

    #[test]
    fn type_pass_keeps_original_row_between_attribute_changes() -> testresult::TestResult {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE t(a integer NOT NULL, b integer)",
        )?
        .into_context();
        let sql = test_helpers::public_analysis_statement(
            "ALTER TABLE t ALTER a SET NOT NULL, ALTER a TYPE boolean USING true, ALTER b TYPE integer USING a, ALTER a DROP NOT NULL",
            Dialect::postgres(),
        );
        let result = AlterTable::analyze(&sql, context)?;
        let alter = result.ast().alter_table_statement().unwrap();
        assert!(
            alter.validate_analysis().is_ok(),
            "{:?}",
            result.context().problems()
        );
        let [drop, first, second, set] = alter.commands().as_slice() else {
            panic!("expected attribute removal, both type changes and attribute addition");
        };
        assert_eq!(
            drop.column_attribute_change()
                .unwrap()
                .action()
                .not_null_value(),
            Some(false)
        );
        assert_eq!(
            first
                .column_type_change()
                .unwrap()
                .original()
                .unwrap()
                .is_not_null(),
            Some(true)
        );
        assert_eq!(
            second.column_type_change().unwrap().value().source(),
            Some(&PgBuiltInType::int4())
        );
        assert_eq!(
            set.column_attribute_change()
                .unwrap()
                .binding()
                .definition()
                .unwrap()
                .is_not_null(),
            Some(false)
        );
        assert_eq!(
            test_helpers::column(result.context(), "a").is_not_null(),
            Some(true)
        );
        Ok(())
    }
}

/// The target and applicability of a PostgreSQL type rename or schema move.
#[derive(Debug, Clone)]
pub struct TypeRename {
    requested_source: FullName,
    requested_destination: FullName,
    outcome: TypeNameChange,
}

#[derive(Debug, Clone)]
enum TypeNameChange {
    Rename(ResolvedTypeRename),
    SameSchema(FullName),
    Move(TypeSchemaMove),
    Rejected(RejectedTypeNameChange),
}

#[derive(Debug, Clone)]
struct ResolvedTypeRename {
    source: FullName,
    destination: FullName,
}

impl ResolvedTypeRename {
    fn apply(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        context.rename_type(&self.source, &self.destination)
    }
}

#[derive(Debug, Clone)]
struct TypeSchemaMove {
    source: FullName,
    destination: FullName,
    id: TypeId,
    array_destination: Option<FullName>,
}

impl TypeSchemaMove {
    fn apply(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        context.move_type_to_schema(self.id, &self.destination, self.array_destination.as_ref())
    }
}

#[derive(Debug, Clone)]
struct RejectedTypeNameChange {
    source: Option<FullName>,
    reason: &'static str,
}

impl TypeNameChange {
    fn resolve(
        source: Option<FullName>,
        resolve: impl FnOnce(&FullName) -> Result<Self, &'static str>,
    ) -> Self {
        match source.as_ref().map_or(Err("type does not exist"), resolve) {
            Ok(change) => change,
            Err(reason) => Self::Rejected(RejectedTypeNameChange { source, reason }),
        }
    }

    fn report_rejection(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        if let Self::Rejected(change) = self {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                ::sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                change.reason,
            ))?;
        }
        Ok(())
    }

    fn apply(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        match self {
            Self::Rename(change) => change.apply(context),
            Self::Move(change) => change.apply(context),
            Self::SameSchema(_) | Self::Rejected(_) => Ok(()),
        }
    }
}

impl TypeRename {
    /// The source name supplied in the statement.
    pub const fn requested_source(&self) -> &FullName {
        &self.requested_source
    }

    /// The source catalog name selected by lookup, if any.
    pub const fn resolved_source(&self) -> Option<&FullName> {
        match &self.outcome {
            TypeNameChange::Rename(change) => Some(&change.source),
            TypeNameChange::SameSchema(name) => Some(name),
            TypeNameChange::Move(change) => Some(&change.source),
            TypeNameChange::Rejected(change) => change.source.as_ref(),
        }
    }

    /// The catalog destination when the change can be applied.
    pub const fn destination(&self) -> Option<&FullName> {
        match &self.outcome {
            TypeNameChange::Rename(change) => Some(&change.destination),
            TypeNameChange::SameSchema(name) => Some(name),
            TypeNameChange::Move(change) => Some(&change.destination),
            TypeNameChange::Rejected(_) => None,
        }
    }

    /// The destination as written in the statement.
    pub const fn requested_destination(&self) -> &FullName {
        &self.requested_destination
    }

    /// The reason this change cannot be applied.
    pub const fn rejection(&self) -> Option<&str> {
        if let TypeNameChange::Rejected(change) = &self.outcome {
            Some(change.reason)
        } else {
            None
        }
    }

    pub(super) fn apply(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        self.outcome.apply(context)
    }
}

/// Coordinates ALTER semantics and catalog application across relation kinds.
pub(crate) struct RelationAlteration;

impl RelationAlteration {
    pub(crate) fn from_ast_and_apply<TContext: ParseContext>(
        ast: &AstAlterRelation,
        context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let source = context.get_source_path_with_span().cloned();
        Self::from_ast_and_apply_with_source(ast, context, source.as_ref())
    }

    fn move_materialized_views(
        context: &mut impl ParseContext,
        ast: &AstAlterRelation,
        roles: &[AstRole],
        destination: &str,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let requested = FullName::from_ast_name(ast.name())?;
        let from = TablespaceReference::resolve(requested.name().as_str(), context)?;
        let destination = TablespaceReference::destination(destination, context)?;
        let mut owners = Vec::new();
        for role in roles {
            owners.push(OwnerSpecification::from_ast(role, context)?);
        }
        let mut rejection = Self::bulk_tablespace_rejection(&from, &destination, &owners);
        let mut targets = Vec::new();
        if rejection.is_none()
            && from.id() != destination.id()
            && let Some(source_id) = from.id()
            && let Some(tablespace) = context.tablespace_by_id(source_id)
        {
            let mut indeterminate = None;
            tablespace.visit_members(context, &mut |member| {
                let TablespaceMember::MaterializedView(name, view) = member else {
                    return;
                };
                match view.matches_owners(&owners) {
                    OwnerMatch::Matches => targets.push(view.id()),
                    OwnerMatch::DoesNotMatch => {}
                    OwnerMatch::Indeterminate => indeterminate = Some(name.clone()),
                }
            });
            if let Some(name) = indeterminate {
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                    &format!("cannot determine owner for materialized view {name}"),
                ))?;
                rejection = Some(ViewAlterRejection::Indeterminate(name));
            }
        }
        let mut change = AlterView::move_all(targets, from, destination, owners, source);
        if let Some(reason) = rejection {
            change = change.rejected(ast, reason);
        }
        Ok(SemAst::alter_view(&change))
    }

    fn bulk_tablespace_rejection(
        from: &TablespaceReference,
        destination: &TablespaceReference,
        owners: &[OwnerSpecification],
    ) -> Option<ViewAlterRejection> {
        for reference in [from, destination] {
            if reference.id().is_none() {
                return Some(ViewAlterRejection::MissingTablespace(
                    reference.name().to_owned(),
                ));
            }
        }
        owners
            .iter()
            .find(|owner| !owner.can_apply())
            .cloned()
            .map(ViewAlterRejection::InvalidOwner)
    }

    fn view_statement(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Option<SemAst>, AnalysisError> {
        if context.dialect() != AstDialect::postgres()
            || !matches!(
                ast.kind(),
                AstAlterRelationKind::View
                    | AstAlterRelationKind::MaterializedView
                    | AstAlterRelationKind::Table
            )
            || ReplicaIdentityChange::is_ast_relation(ast)
            || RowSecurityChange::is_ast_relation(ast)
            || ActivationChange::is_ast_relation(ast)
        {
            return Ok(None);
        }
        let requested = FullName::from_ast_name(ast.name())?;
        if let [AstAlterCommand::MoveAllTablespace(roles, destination, _)] =
            ast.commands().as_slice()
        {
            return Self::move_materialized_views(context, ast, roles, destination, source)
                .map(Some);
        }
        let target = context.resolve_relation_name(&requested);
        let column_rename = matches!(
            ast.commands().as_slice(),
            [AstAlterCommand::RenameColumn(..)]
        );
        let binding = match &target {
            Some(name) => context.get_view_impl(name).map(|view| (name, view)),
            None => None,
        };
        let Some((name, view)) = binding else {
            if matches!(ast.kind(), AstAlterRelationKind::Table) {
                return Ok(None);
            }
            if column_rename
                && target
                    .as_ref()
                    .is_some_and(|name| context.get_table_impl(name).is_some())
            {
                return Self::from_ast_column_rename(ast, context, source).map(Some);
            }
            if target.is_some() || !ast.if_exists() {
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::invalid_target(&requested),
                ))?;
            }
            let reason = match &target {
                Some(name) => ViewAlterRejection::WrongKind(name.clone()),
                None if ast.if_exists() => ViewAlterRejection::Skipped(requested),
                None => ViewAlterRejection::Missing(requested),
            };
            let change = AlterView::new(None, target.as_ref(), &[], source).rejected(ast, reason);
            return Ok(Some(SemAst::alter_view(&change)));
        };
        // PostgreSQL checks the actual relation for RENAME COLUMN across all three spellings.
        if !column_rename
            && !matches!(ast.kind(), AstAlterRelationKind::Table)
            && view.is_materialized()
                != matches!(ast.kind(), AstAlterRelationKind::MaterializedView)
        {
            let change = AlterView::new(Some(view.id()), None, &[], source)
                .rejected(ast, ViewAlterRejection::WrongKind(name.clone()));
            context.report_analysis_problem(AnalysisProblem::view(
                &ViewProblem::invalid_target(name),
            ))?;
            return Ok(Some(SemAst::alter_view(&change)));
        }
        if !view.is_materialized()
            && !matches!(
                ast.commands().as_slice(),
                [AstAlterCommand::RenameColumn(..)
                    | AstAlterCommand::Rename(_)
                    | AstAlterCommand::SetSchema(_)]
            )
        {
            return Ok(None);
        }
        Self::bound_view_statement(ast, name, &view.clone(), context, source)
    }

    fn bound_view_statement(
        ast: &AstAlterRelation,
        name: &FullName,
        view: &View,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Option<SemAst>, AnalysisError> {
        let id = view.id();
        let change = match ast.commands().as_slice() {
            [command @ AstAlterCommand::RenameColumn(..)] => {
                let (from, to) = ColumnRename::names_from_ast(command)?;
                let table = TableName::from(name.clone());
                let column = view.get_column_def(&from);
                let duplicate = view.has_column(&to);
                let rename =
                    ColumnRename::new(&table, &from, column.as_ref(), &to, !duplicate, false)
                        .for_view(id);
                let action = AlterObjSubCommand::analyzed_column_rename(&rename);
                let mut change = AlterView::new(Some(id), None, &[action], source);
                if column.is_none() {
                    context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                        &table, &from,
                    ))?;
                    change = change.rejected(ast, ViewAlterRejection::MissingColumn(from));
                } else if duplicate {
                    context.report_analysis_problem(AnalysisProblem::column_already_exists(
                        &table, &to,
                    ))?;
                    change = change.rejected(ast, ViewAlterRejection::DuplicateColumn(to));
                }
                change
            }
            [command @ (AstAlterCommand::Rename(target) | AstAlterCommand::SetSchema(target))] => {
                let target = FullName::from_ast_name(target)?;
                let schema_move = matches!(command, AstAlterCommand::SetSchema(_));
                let destination = if schema_move {
                    name.replace_schema(&SchemaName::from(target.name().as_str()))
                } else {
                    FullName::new(&None, &name.schema().cloned(), target.name())
                };
                let action = AlterObjSubCommand::rename_to(&TableName::from(destination.clone()));
                let mut change = AlterView::new(Some(id), None, &[action], source);
                if let Some(reason) =
                    Self::view_destination(context, name, &destination, view, schema_move)
                {
                    let conflict = match &reason {
                        ViewAlterRejection::Occupied(conflict) => conflict,
                        _ => &target,
                    };
                    context.report_analysis_problem(AnalysisProblem::view(
                        &ViewProblem::invalid_target(conflict),
                    ))?;
                    change = change.rejected(ast, reason);
                }
                change
            }
            commands if view.is_materialized() => {
                let mut actions = Vec::new();
                for command in commands {
                    let Some(action) =
                        AlterObjSubCommand::materialized_action(command, context, name, view)?
                    else {
                        context.report_analysis_problem(AnalysisProblem::view(
                            &ViewProblem::invalid_alter(),
                        ))?;
                        let change = AlterView::new(Some(id), None, &actions, source)
                            .rejected(ast, ViewAlterRejection::InvalidAction(actions.len()));
                        return Ok(Some(SemAst::alter_view(&change)));
                    };
                    actions.push(action);
                }
                AlterView::new(Some(id), None, &actions, source)
            }
            _ => return Ok(None),
        };
        Ok(Some(SemAst::alter_view(&change)))
    }

    fn view_destination(
        context: &impl ParseContext,
        name: &FullName,
        destination: &FullName,
        view: &View,
        schema_move: bool,
    ) -> Option<ViewAlterRejection> {
        if schema_move && name == destination {
            return None;
        }
        if schema_move && postgres_creation_schema(context, destination.schema()).is_none() {
            return Some(ViewAlterRejection::MissingSchema(destination.clone()));
        }
        if context.object_kind(destination).is_some()
            || context.get_type_impl(destination).is_some()
        {
            return Some(ViewAlterRejection::Occupied(destination.clone()));
        }
        if schema_move && let Some(schema) = destination.schema() {
            let indexes = context.indexes_for_view(view.id());
            let sequences = context.sequences_owned_by(&TableName::from(name.clone()));
            let associated = indexes
                .iter()
                .map(|index| index.name())
                .chain(sequences.iter().map(|sequence| sequence.name()));
            for object in associated {
                let target = object.replace_schema(schema);
                if context.object_kind(&target).is_some() {
                    return Some(ViewAlterRejection::Occupied(target));
                }
            }
        }
        None
    }

    fn from_ast_and_apply_with_source<TContext: ParseContext>(
        ast: &AstAlterRelation,
        mut context: TContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        if !EngineFeatureValidation::alter_relation(ast, &mut context)? {
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        }
        if let Some(change) = AlterForeignTable::analyze(ast, &mut context)? {
            if let AlterForeignTable::Apply(table, actions) = &change
                && actions.has_inheritance(table, &context)?
            {
                let statement = context.execute_table_alter(
                    TableAlterRequest::new(ast, source, true).with_foreign(change),
                )?;
                return Ok(AstAndContextPair::new(statement, context));
            }
            let statement = SemAst::alter_foreign_table(change);
            let context = statement.apply_relation_alter(context)?;
            return Ok(AstAndContextPair::new(statement, context));
        }
        if let Some(statement) = Self::view_statement(ast, &mut context, source)? {
            let context = statement.apply_relation_alter(context)?;
            return Ok(AstAndContextPair::new(statement, context));
        }
        let changes = if ActivationChange::is_ast_relation(ast)
            || RowSecurityChange::is_ast_relation(ast)
            || ReplicaIdentityChange::is_ast_relation(ast)
        {
            Ok(None)
        } else {
            AlterView::from_ordinary_actions(ast, &mut context, source)
        };
        let Some(changes) = ResolutionFailure::finish(changes, &mut context)? else {
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        };
        if let Some(change) = changes {
            let context = context.apply_alter_view(&change)?;
            return Ok(AstAndContextPair::new(SemAst::alter_view(&change), context));
        }
        if ast.kind().supports_table_column_attributes() {
            let statement =
                context.execute_table_alter(TableAlterRequest::new(ast, source, true))?;
            // PostgreSQL also accepts ALTER TABLE syntax for certain view actions.
            if !matches!(statement, SemAst::AlterTable(_)) {
                context = statement.apply_relation_alter(context)?;
            }
            return Ok(AstAndContextPair::new(statement, context));
        }
        context.begin_parameter_type_analysis();
        let result = Self::analyze_non_table(ast, &mut context, source);
        let statement = context.finish_analysis(result)?;
        let context = statement.apply_relation_alter(context)?;
        Ok(AstAndContextPair::new(statement, context))
    }
}

#[cfg(test)]
mod test_analyze_alter_table_statement {
    use crate::{
        sem::{RelationAlteration, SemAst},
        test_helpers,
    };

    use ::testresult::TestResult;

    #[test]
    fn missing_default_target_is_analyzed_without_application() -> TestResult {
        let context = test_helpers::seed("CREATE TABLE table1(a integer)", "17")?;
        let syntax = test_helpers::default_statement()?;
        let (res, ctx) = RelationAlteration::from_ast_and_apply(&syntax, context)?.into_parts();
        let SemAst::AlterTable(at) = res else {
            panic!("unexpected type {res:?}")
        };
        assert_eq!(at.commands().len(), 1);
        assert!(at.validate_analysis().is_err());
        use crate::names::FullName;
        assert!(
            ctx.as_catalog()
                .get_table_impl(&FullName::with_schema("public", "table1"))
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        assert_eq!(ctx.problems().len(), 1);
        Ok(())
    }
}

impl RelationAlteration {
    pub(crate) fn analyze_non_table(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        if ast.kind().supports_table_column_attributes() {
            return AnalysisError::raise_unexpected_input("expected a non-table alteration");
        }
        Self::analyze_commands(ast, context, source)
    }

    fn analyze_pass(
        ast: &AstAlterRelation,
        context: &mut SchemaFileContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let mut statement = Self::analyze_commands(ast, context, source)?;
        if let SemAst::AlterTable(table) = &mut statement {
            table.bind_target(context);
            table.resolve_indexes(context)?;
        }
        Ok(statement)
    }

    fn analyze_commands(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        if ast.kind().supports_table_column_attributes() && IndexAdoptions::is_ast_relation(ast) {
            return ColumnAddition::analyze_relation(ast, context, source);
        }
        if ReplicaIdentityChange::is_ast_relation(ast) {
            return ReplicaIdentityChange::analyze_relation(ast, context, source);
        }
        if let Some(statement) = ActivationChange::analyze(ast, context, source)? {
            return Ok(statement);
        }
        if let Some(change) = Self::from_ast_type_introducing_name_change(ast, context, source)? {
            return Ok(change);
        }
        if ast.kind().supports_table_column_attributes() && AlterConstraint::is_ast_relation(ast) {
            return AlterConstraint::analyze_relation(ast, context, source);
        }
        if RowSecurityChange::is_ast_relation(ast) {
            return RowSecurityChange::analyze_relation(ast, context, source);
        }
        if ast.kind().supports_table_column_attributes() {
            return Self::analyze_table_commands(ast, context, source);
        }
        Self::analyze_relation_kind(ast, context, source)
    }

    fn needs_column_addition(ast: &AstAlterRelation, dialect: AstDialect) -> bool {
        ColumnAddition::is_ast_relation(ast)
            || (dialect == AstDialect::postgres()
                && ast
                    .commands()
                    .iter()
                    .filter_map(Constraint::added_ast_constraint)
                    .any(|constraint| {
                        matches!(constraint.constraint(), AstColumnConstraint::ForeignKey(_))
                    }))
    }

    fn analyze_table_commands(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        if ColumnDrop::is_ast_relation(ast) {
            return ColumnDrop::analyze_relation(ast, context, source);
        }
        if Self::needs_column_addition(ast, context.dialect()) {
            return ColumnAddition::analyze_relation(ast, context, source);
        }
        if AlterColumnDefinition::is_ast_relation(ast) {
            return AlterColumnDefinition::analyze_relation(ast, context, source);
        }
        if let [AstAlterCommand::RenameConstraint(old, new)] = ast.commands().as_slice() {
            return AlterConstraint::analyze_rename(ast, old, new, context, source);
        }
        if Self::has_ast_column_rename(ast) {
            return Self::from_ast_column_rename(ast, context, source);
        }
        if Self::has_ast_table_rename(ast) {
            return Self::from_ast_table_rename(ast, context, source);
        }
        if Self::has_ast_column_attributes(ast) {
            return Self::from_ast_column_attributes(ast, context, source);
        }
        Self::analyze_relation_kind(ast, context, source)
    }
}

impl RelationAlteration {
    fn from_ast_type_introducing_name_change(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Option<SemAst>, AnalysisError> {
        if let [AstAlterCommand::SetSchema(schema)] = ast.commands().as_slice()
            && matches!(ast.kind(), AstAlterRelationKind::CompositeType)
        {
            return Self::analyze_type_schema_move(ast, schema, context).map(Some);
        }
        let [AstAlterCommand::Rename(destination)] = ast.commands().as_slice() else {
            return Ok(None);
        };
        if !matches!(
            ast.kind(),
            AstAlterRelationKind::Table
                | AstAlterRelationKind::View
                | AstAlterRelationKind::CompositeType
                | AstAlterRelationKind::Domain
        ) {
            return Ok(None);
        }
        if matches!(
            ast.kind(),
            AstAlterRelationKind::CompositeType | AstAlterRelationKind::Domain
        ) {
            let requested = FullName::from_ast_name(ast.name())?;
            let target = FullName::from_ast_name(destination)?;
            let source = context.resolve_declared_type_name(&requested, true);
            let outcome = TypeNameChange::resolve(source, |name| {
                let destination = Self::resolve_type_rename(name, &target, &ast.kind(), context)?;
                Ok(TypeNameChange::Rename(ResolvedTypeRename {
                    source: name.clone(),
                    destination,
                }))
            });
            outcome.report_rejection(context)?;
            return Ok(Some(SemAst::RenameType(TypeRename {
                requested_source: requested,
                requested_destination: target,
                outcome,
            })));
        }
        if matches!(ast.kind(), AstAlterRelationKind::Table) {
            Self::from_ast_table_rename(ast, context, source).map(Some)
        } else {
            Err(AnalysisError::unexpected_input_error(
                "unsupported PostgreSQL object rename",
            ))
        }
    }
    fn analyze_type_schema_move(
        ast: &AstAlterRelation,
        schema: &Name,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let requested_source = FullName::from_ast_name(ast.name())?;
        let requested_destination = FullName::from_ast_name(schema)?;
        let resolved_source = expand_type_search_path(context, &requested_source, |name| {
            if context.get_type_impl(name).is_some()
                || context.array_type_by_catalog_name(name).is_some()
            {
                Some(name.clone())
            } else {
                None
            }
        });
        let outcome = TypeNameChange::resolve(resolved_source, |old| {
            Self::resolve_type_schema_move(old, &requested_destination, context)
        });
        outcome.report_rejection(context)?;
        Ok(SemAst::RenameType(TypeRename {
            requested_source,
            requested_destination,
            outcome,
        }))
    }

    fn resolve_type_schema_move(
        old: &FullName,
        target: &FullName,
        context: &impl ParseContext,
    ) -> Result<TypeNameChange, &'static str> {
        let definition = context
            .get_type_impl(old)
            .ok_or("cannot move a generated array type directly")?;
        if definition.is_shell() {
            return Err("target type is only a shell");
        }
        if definition.is_relation_type() || context.get_view_impl(old).is_some() {
            return Err("use ALTER TABLE or ALTER VIEW to move a relation row type");
        }
        let schema = SchemaName::from(target.name().as_str());
        let new = old.replace_schema(&schema);
        if &new == old {
            return Ok(TypeNameChange::SameSchema(new));
        }
        if schema.is_pg_temp_or_toast() || old.schema().is_some_and(SchemaName::is_pg_temp_or_toast)
        {
            return Err("cannot move types into or out of temporary or TOAST schemas");
        }
        if postgres_creation_schema(context, Some(&schema)).is_none() {
            return Err("type move destination schema does not exist");
        }
        let occupied = |name| {
            context.get_type_impl(name).is_some()
                || context.array_type_by_catalog_name(name).is_some()
        };
        if occupied(&new) || (definition.is_composite_type() && context.object_kind(&new).is_some())
        {
            return Err("type move destination already exists");
        }
        let array = context
            .generated_array_name_impl(definition.id())
            .map(|name| name.replace_schema(&schema));
        if array.as_ref().is_some_and(occupied) {
            return Err("type move generated array destination already exists");
        }
        Ok(TypeNameChange::Move(TypeSchemaMove {
            source: old.clone(),
            destination: new,
            id: definition.id(),
            array_destination: array,
        }))
    }

    fn resolve_type_rename(
        old: &FullName,
        target: &FullName,
        kind: &AstAlterRelationKind,
        context: &impl ParseContext,
    ) -> Result<FullName, &'static str> {
        let definition = context.get_type_impl(old).expect("resolved type");
        if matches!(kind, AstAlterRelationKind::Domain) && !definition.is_domain() {
            return Err("target is not a domain");
        }
        if definition.is_shell() {
            return Err("target type is only a shell");
        }
        if definition.is_relation_type() || context.get_view_impl(old).is_some() {
            return Err("use ALTER TABLE or ALTER VIEW to rename a relation row type");
        }
        let new = old.schema().map_or_else(
            || target.clone(),
            |schema| FullName::with_schema(schema.as_str(), target.name().as_str()),
        );
        if context.get_type_impl(&new).is_some()
            || (definition.is_composite_type() && context.object_kind(&new).is_some())
        {
            return Err("type rename destination already exists");
        }
        Ok(new)
    }
}

#[cfg(test)]
mod test_analyze_type_introducing_rename {
    use crate::{
        ast::StatementNode,
        context::ParseContext,
        names::FullName,
        sem::{RelationAlteration, SemAst},
        test_helpers,
        test_helpers::ownership_statement,
    };

    #[test]
    fn rejected_type_rename_retains_written_and_resolved_names() -> testresult::TestResult {
        let mut context = test_helpers::postgres(
            "CREATE TYPE public.mood AS ENUM ('ready'); CREATE TYPE public.taken AS ENUM ('other');",
        )?;
        let StatementNode::AlterRelation(statement) =
            ownership_statement("ALTER TYPE mood RENAME TO taken")?
        else {
            panic!("expected a type rename");
        };
        context.begin_parameter_type_analysis();
        let analyzed = RelationAlteration::analyze_non_table(&statement, &mut context, None)?;
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        let SemAst::RenameType(rename) = analyzed else {
            panic!("expected a type rename");
        };
        assert_eq!(
            rename.requested_source(),
            &FullName::from_local_name("mood")
        );
        assert_eq!(
            rename.resolved_source(),
            Some(&FullName::with_schema("public", "mood"))
        );
        assert_eq!(
            rename.requested_destination(),
            &FullName::from_local_name("taken")
        );
        assert_eq!(
            rename.rejection(),
            Some("type rename destination already exists")
        );
        assert!(rename.destination().is_none());
        assert!(context.problems().is_empty());
        Ok(())
    }

    #[rstest::rstest]
    #[case::table(
        "CREATE TABLE public.demo (id integer)",
        "ALTER TABLE public.demo RENAME TO _demo"
    )]
    #[case::named_type(
        "CREATE TYPE public.demo AS ENUM ('ok')",
        "ALTER TYPE public.demo RENAME TO _demo"
    )]
    #[case::domain(
        "CREATE DOMAIN public.demo AS integer",
        "ALTER DOMAIN public.demo RENAME TO _demo"
    )]
    fn accepts_underscore_prefixed_rename_destination(
        #[case] create: &str,
        #[case] alter: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::postgres(create)?;
        let context = test_helpers::apply(context, alter)?;
        assert!(context.problems().is_empty());
        assert!(
            context
                .as_catalog()
                .catalog_type_id(&FullName::with_schema("public", "_demo"))
                .is_some()
        );
        Ok(())
    }
}

impl RelationAlteration {
    fn analyze_relation_kind(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let name = &FullName::from_ast_name(ast.name())?;
        let syntax_commands = ast.commands();
        let if_exists = ast.if_exists();
        match ast.kind() {
            AstAlterRelationKind::Table => {
                Self::table_from_ast_commands(context, name, syntax_commands, source, if_exists)
            }
            AstAlterRelationKind::View => {
                Self::view_from_ast_commands(context, name, syntax_commands, false, source)
            }
            AstAlterRelationKind::MaterializedView => {
                Self::view_from_ast_commands(context, name, syntax_commands, true, source)
            }
            AstAlterRelationKind::Sequence => {
                Self::sequence_from_ast_commands(context, name, syntax_commands, source, if_exists)
            }
            AstAlterRelationKind::Index => {
                Self::index_from_ast_commands(context, name, ast, source)
            }
            AstAlterRelationKind::ForeignTable => AnalysisError::raise_unexpected_input(
                "foreign table actions require whole-statement resolution",
            ),
            AstAlterRelationKind::CompositeType => todo!(),
            AstAlterRelationKind::Domain => Err(AnalysisError::unexpected_input_error(
                "unsupported PostgreSQL ALTER DOMAIN",
            )),
        }
    }

    fn index_from_ast_commands(
        context: &mut impl ParseContext,
        name: &FullName,
        ast: &AstAlterRelation,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let syntax_commands = ast.commands().as_slice();
        if let [AstAlterCommand::MoveAllTablespace(roles, destination, nowait)] = syntax_commands {
            let statement = AlterIndex::move_all_from_ast(
                context,
                name.name().as_str(),
                destination,
                roles,
                *nowait,
            )?;
            return Ok(SemAst::alter_index(&statement));
        }
        let target = IndexTarget::resolve(context, name);
        if let ([command @ AstAlterCommand::Rename(_)], Some(actual), Some(original)) =
            (syntax_commands, target.kind(), target.relation_name())
        {
            // Stage first. Foreign table validation rejects changes with pending problems.
            let statement =
                match actual {
                    Kind::ForeignTable => SemAst::alter_foreign_table(
                        AlterForeignTable::stage_bound(ast, context, original.clone())?,
                    ),
                    Kind::View | Kind::MaterializedView => {
                        Self::index_rename_view(ast, original, context, source)?
                    }
                    Kind::Sequence => Self::sequence_from_ast_commands(
                        context,
                        original,
                        syntax_commands,
                        source,
                        ast.if_exists(),
                    )?,
                    Kind::Table => Self::table_rename(
                        context,
                        &TableName::from(name.clone()),
                        Some(TableName::from(original.clone())),
                        false,
                        command,
                        source,
                    )?,
                    Kind::Index | Kind::CompositeType => {
                        return Self::index_operations(context, target, ast);
                    }
                };
            let mismatch = IndexProblem::rename_kind_mismatch(original, &actual.to_string());
            context.report_analysis_problem(AnalysisProblem::index(&mismatch))?;
            return Ok(statement);
        }
        Self::index_operations(context, target, ast)
    }

    fn index_rename_view(
        ast: &AstAlterRelation,
        original: &FullName,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(view) = context.get_view_impl(original).cloned() else {
            return AnalysisError::raise_unexpected_none("resolved view");
        };
        let Some(statement) = Self::bound_view_statement(ast, original, &view, context, source)?
        else {
            return AnalysisError::raise_unexpected_none("view rename");
        };
        Ok(statement)
    }

    fn index_operations(
        context: &mut impl ParseContext,
        target: IndexTarget,
        ast: &AstAlterRelation,
    ) -> Result<SemAst, AnalysisError> {
        let mut operations = Vec::new();
        for command in ast.commands() {
            operations.push(IndexAlteration::from_ast_command(
                command,
                context,
                target.index_name().is_some(),
            )?);
        }
        let statement = AlterIndex::resolve(context, target, ast.if_exists(), &operations)?;
        Ok(SemAst::alter_index(&statement))
    }
}

#[cfg(test)]
mod test_index_rename {
    use crate::{
        names::FullName,
        sem::{Kind, ParseContext as _, problem::IndexProblemKind},
        test_helpers,
        test_helpers::{ownership_context, schema_postgres},
    };

    #[test]
    fn suppressed_diagnostics_preserve_bindings_and_reject_collisions() -> testresult::TestResult {
        let mut context = schema_postgres(
            "CREATE VIEW v AS SELECT 1 AS id;
             CREATE MATERIALIZED VIEW m AS SELECT id FROM v;
             CREATE INDEX attached ON m(id);
             CREATE FOREIGN DATA WRAPPER w;
             CREATE SERVER srv FOREIGN DATA WRAPPER w;
             CREATE FOREIGN TABLE f(id integer) SERVER srv;
             CREATE VIEW dependent AS SELECT m.id FROM m, f;
             CREATE TABLE occupied(id integer);",
            ownership_context(),
        )?;
        let occupied = FullName::with_schema("public", "occupied");
        let destination_id = context.as_catalog().catalog_type_id(&occupied).unwrap();
        for name in ["v", "m", "f"] {
            let original = FullName::with_schema("public", name);
            let row = context.as_catalog().catalog_type_id(&original).unwrap();
            let kind = context.as_catalog().object_kind(&original).unwrap();
            let moved = format!("{name}_moved");
            context = test_helpers::rename_without_delivery(context, name, "occupied", 2)?;
            assert_eq!(
                context.as_catalog().catalog_type_id(&occupied),
                Some(destination_id)
            );
            assert_eq!(context.as_catalog().object_kind(&original), Some(kind));
            assert_eq!(context.as_catalog().catalog_type_id(&original), Some(row));

            context = test_helpers::rename_without_delivery(context, name, &moved, 1)?;
            let current = FullName::with_schema("public", &moved);
            assert_eq!(context.as_catalog().object_kind(&current), Some(kind));
            assert_eq!(context.as_catalog().catalog_type_id(&current), Some(row));
            context = schema_postgres(
                &format!("CREATE TABLE {name}(replacement integer)"),
                context,
            )?;
            assert_ne!(context.as_catalog().catalog_type_id(&original), Some(row));
        }
        let index = context
            .as_catalog()
            .get_index_impl(&FullName::with_schema("public", "attached"))
            .unwrap();
        assert_eq!(
            index.target().current_name(&context),
            Some(&FullName::with_schema("public", "m_moved"))
        );
        let context = schema_postgres(
            "SELECT id FROM dependent;
             SELECT id FROM m_moved;
             SELECT id FROM f_moved;
             DROP MATERIALIZED VIEW m_moved CASCADE;",
            context,
        )?;
        assert!(
            context
                .as_catalog()
                .get_view_impl(&FullName::with_schema("public", "dependent"))
                .is_none()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::available("other", None)]
    #[case::conflict("occupied", Some(Kind::Table))]
    fn discarded_diagnostics_preserve_rename_decision(
        #[case] destination: &str,
        #[case] original_kind: Option<Kind>,
    ) -> testresult::TestResult {
        let context = test_helpers::alter_index_seed(
            "CREATE TABLE items(id integer); CREATE TABLE occupied(id integer)",
        )?;
        let context = test_helpers::rename_without_delivery(context, "items", destination, 1)?;
        // Creation conflicts are delivered directly, independently of the queued mismatch.
        assert_eq!(
            context.problems().len(),
            usize::from(original_kind.is_some())
        );
        assert_eq!(
            context
                .as_catalog()
                .object_kind(&FullName::with_schema("public", "items")),
            original_kind
        );
        assert_eq!(
            context
                .as_catalog()
                .object_kind(&FullName::with_schema("public", destination)),
            Some(Kind::Table)
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::table("CREATE TABLE items (id integer)", Kind::Table)]
    #[case::sequence("CREATE SEQUENCE items", Kind::Sequence)]
    #[case::view("CREATE VIEW items AS SELECT 1 AS id", Kind::View)]
    #[case::materialized(
        "CREATE MATERIALIZED VIEW items AS SELECT 1 AS id",
        Kind::MaterializedView
    )]
    #[case::foreign(
        "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER srv FOREIGN DATA WRAPPER w; CREATE FOREIGN TABLE items(id integer) SERVER srv",
        Kind::ForeignTable
    )]
    fn applies_native_rename(
        #[case] declaration: &str,
        #[case] kind: Kind,
    ) -> testresult::TestResult {
        let parent = schema_postgres(declaration, ownership_context())?.freeze();
        let context = test_helpers::alter_index_child(&parent);
        let context = test_helpers::alter_index_statement(
            context,
            "ALTER INDEX IF EXISTS items RENAME TO other",
        )?
        .into_context();
        let [problem] = context.problems() else {
            panic!("expected mismatch warning")
        };
        assert_eq!(
            problem.index_problem().unwrap().kind(),
            IndexProblemKind::RenameKindMismatch
        );
        let old = FullName::with_schema("public", "items");
        let new = FullName::with_schema("public", "other");
        assert_eq!(context.as_catalog().object_kind(&old), None);
        assert_eq!(context.as_catalog().object_kind(&new), Some(kind));
        assert_eq!(parent.catalog().object_kind(&old), Some(kind));
        assert_eq!(parent.catalog().object_kind(&new), None);
        if matches!(kind, Kind::View | Kind::MaterializedView) {
            assert_eq!(
                parent.catalog().get_view_impl(&old).unwrap().id(),
                context.as_catalog().get_view_impl(&new).unwrap().id()
            );
        }
        if kind == Kind::ForeignTable {
            assert_eq!(
                parent.catalog().foreign_table(&old).unwrap().id(),
                context.as_catalog().foreign_table(&new).unwrap().id()
            );
        }
        Ok(())
    }
}

impl RelationAlteration {
    fn table_from_ast_commands(
        context: &mut impl ParseContext,
        name: &FullName,
        syntax_commands: &[AstAlterCommand],
        source: Option<&SourcePathWithSpan>,
        if_exists: bool,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("source span");
        };
        let table = TableName::from(name.clone());
        let target = context.resolve_table_name(&table);
        if if_exists && target.is_none() && context.resolve_relation_name(name).is_none() {
            return Ok(SemAst::alter_table(
                &AlterTable::resolved_commands(&table, None, &[], source)
                    .with_missing_target_skip(true),
            ));
        }
        if target.is_none() {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(&table))?;
        }
        let mut commands = Vec::new();
        for command in syntax_commands {
            commands.push(AlterObjSubCommand::from_ast(command, context, &table)?);
        }
        let mut statement =
            AlterTable::resolved_commands(&table, target.as_ref(), &commands, source);
        statement.validate_check_names(context)?;
        Ok(SemAst::alter_table(&statement))
    }

    pub(crate) fn view_from_ast_commands(
        context: &mut impl ParseContext,
        name: &FullName,
        syntax_commands: &[AstAlterCommand],
        materialized: bool,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let view = expand_relation_search_path(context, name, |key| context.get_view_impl(key))
            .filter(|definition| definition.is_materialized() == materialized);
        let Some(view) = view.map(View::id) else {
            context.report_analysis_problem(AnalysisProblem::view(
                &ViewProblem::invalid_target(name),
            ))?;
            return Ok(SemAst::unresolved_statement());
        };
        let commands = syntax_commands
            .iter()
            .map(|command| AlterObjSubCommand::from_ast_owner(command, context))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SemAst::alter_view(&AlterView::new(
            Some(view),
            None,
            &commands,
            source,
        )))
    }

    pub(crate) fn sequence_from_ast_commands(
        context: &mut impl ParseContext,
        name: &FullName,
        syntax_commands: &[AstAlterCommand],
        source: Option<&SourcePathWithSpan>,
        if_exists: bool,
    ) -> Result<SemAst, AnalysisError> {
        if let [AstAlterCommand::Rename(destination)] = syntax_commands {
            let statement =
                AlterSequence::resolve_rename(context, name, destination, if_exists, source)?;
            return Ok(SemAst::alter_sequence(&statement));
        }
        let sequence = context.get_sequence(name).cloned();
        if sequence.is_none() {
            context.report_analysis_problem(AnalysisProblem::sequence_not_found(name))?;
        }
        let commands = syntax_commands
            .iter()
            .map(|command| AlterObjSubCommand::from_ast_owner(command, context))
            .collect::<Result<Vec<_>, _>>()?;
        let mut statement = AlterSequence::new(
            name,
            sequence.as_ref().map(|definition| definition.id()),
            &commands,
        )
        .with_source_location(source);
        statement.validate_role_owner(context, sequence.as_ref())?;
        Ok(SemAst::alter_sequence(&statement))
    }
}

#[cfg(test)]
mod sequence_owner_applicability {
    use crate::{
        ast::StatementNode,
        context::{ParseContext, SequenceInfoWrite},
        names::FullName,
        sem::{RelationAlteration, SemAst},
        test_helpers::{apply_ownership_sql, ownership_context, ownership_statement},
    };

    #[test]
    fn discarded_diagnostics_preserve_rejected_owner_change() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE VIEW v AS SELECT 1 AS id",
            "ALTER VIEW v OWNER TO bob",
            "CREATE SEQUENCE counter OWNED BY v.id",
            "ALTER VIEW v OWNER TO alice",
            "ALTER VIEW v OWNER TO bob",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        let name = FullName::with_schema("public", "counter");
        let previous = context.as_catalog().get_sequence_impl(&name).unwrap();
        let history = previous.alter_statements().len();
        assert_eq!(previous.owner().unwrap().name(), Some("bob"));
        let StatementNode::AlterRelation(syntax) =
            ownership_statement("ALTER SEQUENCE counter OWNER TO alice")?
        else {
            panic!("ALTER SEQUENCE syntax");
        };
        context.begin_parameter_type_analysis();
        let SemAst::AlterSequence(statement) = RelationAlteration::sequence_from_ast_commands(
            &mut context,
            &name,
            syntax.commands(),
            None,
            false,
        )?
        else {
            panic!("ALTER SEQUENCE statement");
        };
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems[0].code(), "sequence_ownership_mismatch");
        assert!(context.problems().is_empty());
        assert!(!statement.can_apply());

        let context = context.apply_alter_sequence(&statement)?;
        let retained = context.as_catalog().get_sequence_impl(&name).unwrap();
        assert_eq!(retained.owner().unwrap().name(), Some("bob"));
        assert_eq!(retained.alter_statements().len(), history);
        let id = retained.owning_view_id().expect("owning view");
        let (owner, _) = context
            .as_catalog()
            .get_view_by_id(id)
            .expect("visible owning view");
        assert_eq!(owner, &FullName::with_schema("public", "v"));
        Ok(())
    }
}

impl RelationAlteration {
    fn has_ast_table_rename(ast: &AstAlterRelation) -> bool {
        ast.commands().iter().any(AlterTable::is_ast_table_rename)
    }

    fn from_ast_table_rename(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let [command] = ast.commands().as_slice() else {
            return AnalysisError::raise_unexpected_input("table rename must stand alone");
        };
        let requested = TableName::from(FullName::from_ast_name(ast.name())?);
        let target = context.resolve_table_name(&requested).map(|target| {
            if context.dialect() == AstDialect::sqlite() {
                TableName::from(target.full_name().sqlite_identity())
            } else {
                target
            }
        });
        let skipped = target.is_none()
            && ast.if_exists()
            && context
                .resolve_relation_name(requested.full_name())
                .is_none();
        if target.is_none() && !skipped {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(&requested))?;
        }
        Self::table_rename(context, &requested, target, skipped, command, source)
    }

    fn table_rename(
        context: &mut impl ParseContext,
        requested: &TableName,
        target: Option<TableName>,
        skipped: bool,
        command: &AstAlterCommand,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("table rename source");
        };
        let original = target.as_ref().unwrap_or(requested).full_name();
        let destination = AlterTable::rename_destination_from_ast(command, original)?;
        destination
            .full_name()
            .name()
            .lint_identifier_length(context)?;
        let destination = if context.dialect() == AstDialect::sqlite() {
            TableName::from(destination.full_name().sqlite_identity())
        } else {
            destination
        };
        if matches!(command, AstAlterCommand::SetSchema(_))
            && let Some(original) = &target
        {
            let mut statement =
                AlterTable::table_rename(requested, Some(original), &destination, true, source);
            statement.plan_schema_move(context, original, &destination)?;
            return Ok(SemAst::alter_table(&statement));
        }
        let permitted = if target.is_some() {
            context.permits_relation_creation(
                destination.full_name(),
                Kind::table(),
                false,
                false,
            )?
        } else {
            false
        };
        Ok(SemAst::alter_table(
            &AlterTable::table_rename(requested, target.as_ref(), &destination, permitted, source)
                .with_missing_target_skip(skipped),
        ))
    }
}

#[cfg(test)]
mod test_analyze_sqlite_alter_table_reports_missing_relation {
    #[cfg(feature = "sqlite")]
    use crate::{sem::SemAst, test_helpers};

    #[cfg(feature = "sqlite")]
    #[test]
    fn test_analyze_sqlite_alter_table_reports_missing_relation() {
        let context = test_helpers::sqlite_schema(&[]).unwrap();
        let (res, context) = test_helpers::sqlite(context, "alter table users rename to members")
            .expect("sqlite alter table should analyze")
            .into_parts();
        let SemAst::AlterTable(at) = res else {
            panic!("unexpected type {res:?}")
        };
        assert_eq!(at.commands().len(), 1);
        assert_eq!(context.problems().len(), 1);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn test_analyze_sqlite_alter_table_reports_existing_relation() {
        let context =
            test_helpers::sqlite_schema(&["CREATE TABLE users(name)", "CREATE TABLE members(id)"])
                .unwrap();
        let (_, context) = test_helpers::sqlite(context, "alter table users rename to members")
            .expect("sqlite alter table should analyze")
            .into_parts();
        assert_eq!(context.problems().len(), 1);
    }
}

#[cfg(test)]
mod test_table_rename_applicability {
    use crate::{
        ParseContext,
        ast::StatementNode,
        names::FullName,
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_context, ownership_statement, schema_layer},
    };

    #[test]
    fn suppressed_diagnostics_cannot_authorize_a_conflicting_rename() -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE before_name(id integer)")?
                .into_context();
        let mut context =
            apply_ownership_sql(context, "CREATE TABLE occupied(id integer)")?.into_context();
        let syntax = ownership_statement("ALTER TABLE before_name RENAME TO occupied")?;
        let StatementNode::AlterRelation(relation) = syntax else {
            panic!("ALTER TABLE syntax");
        };
        let ast = test_helpers::analyze_alter(&mut context, &relation)?;
        assert_eq!(context.problems().len(), 1);
        // Diagnostic delivery is independent of the retained applicability decision.
        let context = schema_layer(std::path::Path::new("rename.sql"), &context.freeze());
        assert!(context.problems().is_empty());
        assert!(
            ast.alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = ast.apply_relation_alter(context)?;
        assert!(
            context
                .as_catalog()
                .get_table_impl(&FullName::with_schema("public", "before_name"))
                .is_some()
        );
        assert!(
            context
                .as_catalog()
                .get_table_impl(&FullName::with_schema("public", "occupied"))
                .is_some()
        );
        Ok(())
    }
}

impl RelationAlteration {
    fn has_ast_column_rename(ast: &AstAlterRelation) -> bool {
        ast.commands().iter().any(ColumnRename::is_ast_command)
    }

    fn from_ast_column_rename(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("column rename source");
        };
        let [command] = ast.commands().as_slice() else {
            return AnalysisError::raise_unexpected_input("column rename must stand alone");
        };
        let (from, to) = ColumnRename::names_from_ast(command)?;
        LocalName::from(to.as_str()).lint_identifier_length(context)?;
        let requested = TableName::from(FullName::from_ast_name(ast.name())?);
        let (target, rename) =
            ColumnRename::resolve(context, &requested, &from, &to, ast.if_exists())?;
        let skipped = target.is_none()
            && ast.if_exists()
            && context
                .resolve_relation_name(requested.full_name())
                .is_none();
        Ok(SemAst::alter_table(
            &AlterTable::column_rename(&requested, target.as_ref(), &rename, source)
                .with_missing_target_skip(skipped),
        ))
    }
}

#[cfg(test)]
mod test_analyze_sqlite_alter_table_reports_missing_column {
    #[cfg(feature = "sqlite")]
    use crate::test_helpers;

    #[cfg(feature = "sqlite")]
    #[test]
    fn test_analyze_sqlite_alter_table_reports_missing_column() {
        let context = test_helpers::sqlite_schema(&["CREATE TABLE users(name)"]).unwrap();
        let (_, context) = test_helpers::sqlite(
            context,
            "alter table users rename column missing to renamed",
        )
        .expect("sqlite alter table should analyze")
        .into_parts();
        assert_eq!(context.problems().len(), 1);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn test_analyze_sqlite_alter_table_reports_rename_target_column_exists() {
        let context = test_helpers::sqlite_schema(&["CREATE TABLE users(name,email)"]).unwrap();
        let (_, context) =
            test_helpers::sqlite(context, "alter table users rename column name to email")
                .expect("sqlite alter table should analyze")
                .into_parts();
        assert_eq!(context.problems().len(), 1);
    }
}

#[cfg(test)]
mod test_column_rename_applicability {
    use crate::{
        ast::StatementNode,
        test_helpers,
        test_helpers::{name, ownership_statement, schema},
    };

    #[test]
    fn suppressed_problems_do_not_authorize_application() -> testresult::TestResult {
        let mut context = schema(&["CREATE TABLE t(a integer, b integer)"])?;
        let syntax = ownership_statement("ALTER TABLE t RENAME a TO b")?;
        let StatementNode::AlterRelation(relation) = syntax else {
            panic!("ALTER TABLE");
        };
        let statement = test_helpers::analyze_alter(&mut context, &relation)?;
        assert_eq!(context.discard_diagnostics().len(), 1);
        assert!(
            statement
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = statement.apply_relation_alter(context)?;
        assert_eq!(
            context
                .as_catalog()
                .get_table_impl(&name("t"))
                .unwrap()
                .alter_statements()
                .len(),
            0
        );
        Ok(())
    }
}

impl RelationAlteration {
    fn has_ast_column_attributes(ast: &AstAlterRelation) -> bool {
        ast.commands()
            .iter()
            .any(ColumnAttributeAction::is_ast_command)
    }

    fn from_ast_column_attributes(
        ast: &AstAlterRelation,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<SemAst, AnalysisError> {
        let Some(source) = source else {
            return AnalysisError::raise_unexpected_none("ALTER COLUMN source");
        };
        let requested = TableName::from(FullName::from_ast_name(ast.name())?);
        let target = context.resolve_table_name(&requested);
        let mut staged = if let Some(name) = &target {
            context.get_table_impl(name.full_name()).cloned()
        } else {
            None
        };
        let table = target.as_ref().unwrap_or(&requested);
        let existing_relation =
            expand_relation_search_path(context, requested.full_name(), |name| {
                context.object_kind(name)
            });
        if existing_relation == Some(Kind::materialized_view())
            || existing_relation == Some(Kind::index())
        {
            todo!("column attributes on materialized views and indexes");
        }
        let skip_missing = ast.if_exists() && existing_relation.is_none() && target.is_none();
        let mut commands = Vec::new();
        for command in ast.commands() {
            commands.push(AlterObjSubCommand::from_ast_column_attribute(
                command,
                context,
                table,
                &mut staged,
                skip_missing,
            )?);
        }
        Ok(SemAst::alter_table(
            &AlterTable::column_attributes(table, target.as_ref(), &commands, source)
                .with_missing_target_skip(skip_missing),
        ))
    }
}

#[cfg(test)]
mod test_applicability {
    use crate::{
        ast::StatementNode,
        names::{ColumnName, FullName, TableName},
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_context, ownership_statement},
    };

    #[test]
    fn discarded_diagnostics_cannot_make_rejected_ddl_applicable() -> testresult::TestResult {
        let context = ownership_context();
        let context = apply_ownership_sql(context, "CREATE TABLE t(a integer)")?.into_context();
        let syntax =
            ownership_statement("ALTER TABLE t ALTER a SET NOT NULL, ALTER a SET STATISTICS -2")?;
        let StatementNode::AlterRelation(relation) = syntax else {
            panic!("ALTER TABLE syntax");
        };
        let mut context = context;
        let statement = test_helpers::analyze_alter(&mut context, &relation)?;
        // Simulate a diagnostic policy that suppresses delivery after analysis.
        let problems = context.discard_diagnostics();
        assert_eq!(problems.len(), 1);
        let problem = problems[0]
            .alter_column_problem()
            .expect("structured diagnostic");
        assert_eq!(problem.column().as_str(), "a");
        assert_eq!(problem.table().as_str(), "public.t");
        assert!(problem.reason().is_error());
        assert!(context.problems().is_empty());
        assert!(
            statement
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = statement.apply_relation_alter(context)?;
        let table = context
            .as_catalog()
            .get_table(&TableName::from(FullName::with_schema("public", "t")))
            .unwrap();
        let column = table.get_column_def(&ColumnName::from("a")).unwrap();
        assert_eq!(column.is_not_null(), Some(false));
        assert_eq!(column.statistics_target(), None);
        let result = apply_ownership_sql(context, "SELECT a FROM t")?;
        assert!(result.ast().select_statement().is_some());
        Ok(())
    }
}
