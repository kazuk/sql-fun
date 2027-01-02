use crate::{
    ast::{AlterSequence as AstAlterSequence, Name as AstName},
    catalog_objects::Sequence,
    names::{CatalogName, ColumnName, FullName, LocalName, SchemaName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, CreateSequence, Kind,
        OwnerSpecification, ParseContext, SemAst, SemanticVisitor, SequenceId, SourcePathWithSpan,
        TableId, ViewId,
        alter_table::AlterObjSubCommand,
        create_seq::SequenceOwnership,
        search_path::{expand_relation_search_path, postgres_creation_schema, postgres_database},
    },
};
use ::sql_fun_core::analysis_problem::SequenceProblem;

/// Analyzed ALTER SEQUENCE statement.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct AlterSequence {
    /// Sequence name written in the statement.
    seq_name: FullName,
    #[getter(skip)]
    target: Option<SequenceId>,
    #[getter(skip)]
    source_location: Option<SourcePathWithSpan>,
    #[getter(skip)]
    rejected: bool,
    commands: Vec<AlterObjSubCommand>,
    /// Explicit dependency change; absent means preserve the current dependency.
    owned_by: Option<SequenceDependency>,
    rename: Option<SequenceRename>,
    schema_move: Option<SequenceSchemaMove>,
}

impl AlterSequence {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(dependency) = self.owned_by() {
            if let Some(id) = dependency.view_id() {
                visitor.schema_view(id)?;
            } else if let Some(id) = dependency.table_id() {
                visitor.schema_table(id)?;
            }
        }
        Ok(())
    }

    /// Source location of this ALTER SEQUENCE statement, when available.
    #[must_use]
    pub const fn source_location(&self) -> Option<&SourcePathWithSpan> {
        self.source_location.as_ref()
    }

    pub(crate) fn with_source_location(mut self, location: Option<&SourcePathWithSpan>) -> Self {
        self.source_location = location.cloned();
        self
    }

    pub(crate) fn change_owner(
        sequence: &Sequence,
        owner: &OwnerSpecification,
        location: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self::new(
            sequence.name(),
            Some(sequence.id()),
            &[AlterObjSubCommand::ChangeOwner(owner.clone())],
        )
        .with_source_location(location)
    }

    pub(crate) const fn target(&self) -> Option<SequenceId> {
        self.target
    }

    pub(crate) fn can_apply(&self) -> bool {
        if self.rejected {
            return false;
        }
        if let Some(schema_move) = &self.schema_move {
            return schema_move.applicable();
        }
        self.rename
            .as_ref()
            .map_or(self.target.is_some(), SequenceRename::applicable)
    }

    pub(super) fn validate_role_owner(
        &mut self,
        context: &mut impl ParseContext,
        sequence: Option<&Sequence>,
    ) -> Result<(), AnalysisError> {
        if self.can_apply()
            && let Some(sequence) = sequence
        {
            for command in &self.commands {
                if let AlterObjSubCommand::ChangeOwner(owner) = command
                    && !sequence.permits_role_owner_change(context, owner)?
                {
                    self.rejected = true;
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn new(
        seq_name: &FullName,
        target: Option<SequenceId>,
        commands: &[AlterObjSubCommand],
    ) -> Self {
        Self {
            seq_name: seq_name.clone(),
            target,
            commands: commands.to_vec(),
            source_location: None,
            rejected: commands
                .iter()
                .any(|command| !command.declaration_can_apply()),
            owned_by: None,
            rename: None,
            schema_move: None,
        }
    }
}

/// The result of looking up a PostgreSQL sequence target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SequenceLookup {
    /// The exact catalog identity of the sequence.
    Resolved(SequenceId),
    /// No visible relation has the requested name.
    Missing,
    /// The first visible relation has a different kind.
    WrongKind(FullName, Kind),
    /// The qualifier identifies another database.
    CrossDatabase,
}

impl SequenceLookup {
    pub(super) fn resolve(target: &FullName, context: &impl ParseContext) -> Self {
        if postgres_database(target.catalog().map(CatalogName::as_str), context).is_err() {
            return Self::CrossDatabase;
        }
        let name = FullName::new(&None, &target.schema().cloned(), target.name());
        let resolved = expand_relation_search_path(context, &name, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        });
        match resolved {
            Some((name, Kind::Sequence)) => context
                .get_sequence_impl(&name)
                .map_or(Self::Missing, |sequence| Self::Resolved(sequence.id())),
            Some((name, kind)) => Self::WrongKind(name, kind),
            None => Self::Missing,
        }
    }
}

impl SequenceLookup {
    fn alter_problem(&self, requested: &FullName, if_exists: bool) -> Option<AnalysisProblem> {
        match self {
            Self::Resolved(_) => None,
            Self::Missing if if_exists => None,
            Self::Missing => Some(AnalysisProblem::sequence_not_found(requested)),
            Self::WrongKind(name, _) => Some(AnalysisProblem::Sequence(
                SequenceProblem::AlterWrongKind(name.into()),
            )),
            Self::CrossDatabase => Some(AnalysisProblem::Sequence(
                SequenceProblem::CrossDatabaseAlter(requested.into()),
            )),
        }
    }
}

/// The analyzed PostgreSQL sequence rename.
#[derive(Clone, Debug, derive_getters::Getters)]
pub struct SequenceRename {
    /// Requested source identity.
    requested: FullName,
    /// Completed lookup of the source.
    lookup: SequenceLookup,
    /// Written destination identifier.
    destination_name: LocalName,
    /// Destination in the resolved source schema, including on collision.
    destination: Option<FullName>,
    /// Whether an absent source was explicitly allowed.
    if_exists: bool,
    #[getter(skip)]
    applicable: bool,
}

impl SequenceRename {
    /// Whether the rename can be applied.
    pub const fn applicable(&self) -> bool {
        self.applicable
    }

    /// Whether the command skipped an absent source.
    pub fn skipped(&self) -> bool {
        self.if_exists && self.lookup == SequenceLookup::Missing
    }

    pub(crate) fn catalog_keys(&self) -> Option<(SequenceId, &FullName)> {
        let SequenceLookup::Resolved(id) = self.lookup else {
            return None;
        };
        self.destination
            .as_ref()
            .filter(|_| self.applicable)
            .map(|destination| (id, destination))
    }
}

/// Analyzed PostgreSQL ALTER SEQUENCE SET SCHEMA request.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct SequenceSchemaMove {
    /// Lookup result for the source as written.
    lookup: SequenceLookup,
    /// Schema named by the statement.
    destination_schema: SchemaName,
    /// Qualified destination for a resolved source.
    destination: Option<FullName>,
    /// Whether an absent source was explicitly allowed.
    if_exists: bool,
    #[getter(skip)]
    outcome: SequenceSchemaMoveOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SequenceSchemaMoveOutcome {
    Move,
    SameSchema,
    Skipped,
    Rejected,
}

impl SequenceSchemaMove {
    /// Whether this request was accepted, including accepted no-ops.
    pub const fn applicable(&self) -> bool {
        !matches!(self.outcome, SequenceSchemaMoveOutcome::Rejected)
    }

    pub(crate) const fn catalog_keys(&self) -> Option<(SequenceId, &FullName)> {
        match (&self.lookup, &self.destination, self.outcome) {
            (SequenceLookup::Resolved(id), Some(destination), SequenceSchemaMoveOutcome::Move) => {
                Some((*id, destination))
            }
            _ => None,
        }
    }

    fn analyze(
        context: &mut impl ParseContext,
        requested: &FullName,
        destination_schema: SchemaName,
        if_exists: bool,
    ) -> Result<Self, AnalysisError> {
        let lookup = SequenceLookup::resolve(requested, context);
        if let Some(problem) = lookup.alter_problem(requested, if_exists) {
            context.report_analysis_problem(problem)?;
        }
        let (destination, outcome) = match lookup {
            SequenceLookup::Resolved(id) => {
                let (source, sequence) = context.get_sequence_by_id(id).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("resolved sequence has no definition")
                })?;
                let source = source.clone();
                let owned = sequence.owning_column().is_some();
                let destination = source.replace_schema(&destination_schema);
                let outcome =
                    Self::validate(context, &source, &destination, &destination_schema, owned)?;
                (Some(destination), outcome)
            }
            SequenceLookup::Missing if if_exists => (None, SequenceSchemaMoveOutcome::Skipped),
            _ => (None, SequenceSchemaMoveOutcome::Rejected),
        };
        Ok(Self {
            lookup,
            destination_schema,
            destination,
            if_exists,
            outcome,
        })
    }

    fn validate(
        context: &mut impl ParseContext,
        source: &FullName,
        destination: &FullName,
        schema: &SchemaName,
        owned: bool,
    ) -> Result<SequenceSchemaMoveOutcome, AnalysisError> {
        use self::SequenceSchemaMoveOutcome::{Move, Rejected, SameSchema};

        let problem = if owned {
            Some(SequenceProblem::MoveOwned(source.into()))
        } else if !schema.is_pg_temp_or_toast()
            && postgres_creation_schema(context, Some(schema)).is_none()
        {
            Some(SequenceProblem::MoveSchemaMissing(schema.as_str().into()))
        } else if schema.is_pg_temp_or_toast()
            || source.schema().is_some_and(SchemaName::is_pg_temp_or_toast)
        {
            Some(SequenceProblem::MoveRestrictedSchema(
                source.into(),
                destination.into(),
            ))
        } else {
            None
        };
        if let Some(problem) = problem {
            context.report_analysis_problem(AnalysisProblem::Sequence(problem))?;
            return Ok(Rejected);
        }
        if source == destination {
            return Ok(SameSchema);
        }
        if context.permits_relation_creation(destination, Kind::sequence(), false, false)? {
            Ok(Move)
        } else {
            Ok(Rejected)
        }
    }
}

impl AlterSequence {
    pub(super) fn resolve_rename(
        context: &mut impl ParseContext,
        requested: &FullName,
        destination: &AstName,
        if_exists: bool,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<Self, AnalysisError> {
        let destination = FullName::from_ast_name(destination)?;
        let rename = SequenceRename::analyze(context, requested, destination.name(), if_exists)?;
        let mut statement = Self::new(requested, None, &[]).with_source_location(source);
        statement.rename = Some(rename);
        Ok(statement)
    }
}

impl SequenceRename {
    fn analyze(
        context: &mut impl ParseContext,
        requested: &FullName,
        destination_name: &LocalName,
        if_exists: bool,
    ) -> Result<Self, AnalysisError> {
        destination_name.lint_identifier_length(context)?;
        let lookup = SequenceLookup::resolve(requested, context);
        let destination = match &lookup {
            SequenceLookup::Resolved(id) => context
                .get_sequence_by_id(*id)
                .map(|(source, _)| Self::destination_in_source_schema(source, destination_name)),
            _ => None,
        };
        if let Some(problem) = lookup.alter_problem(requested, if_exists) {
            context.report_analysis_problem(problem)?;
        }
        let applicable = Self::validate_destination(context, destination.as_ref())?;
        Ok(Self {
            requested: requested.clone(),
            lookup,
            destination_name: destination_name.clone(),
            destination,
            if_exists,
            applicable,
        })
    }

    fn destination_in_source_schema(source: &FullName, destination_name: &LocalName) -> FullName {
        FullName::new(
            &source.catalog().cloned(),
            &source.schema().cloned(),
            destination_name,
        )
    }

    fn validate_destination(
        context: &mut impl ParseContext,
        destination: Option<&FullName>,
    ) -> Result<bool, AnalysisError> {
        let Some(destination) = destination else {
            return Ok(false);
        };
        context.permits_relation_creation(destination, Kind::sequence(), false, false)
    }
}

#[cfg(test)]
mod rename_analysis_tests {
    use std::path::Path;

    use crate::{
        ast::StatementNode,
        context::{ParseContext, SequenceInfoWrite},
        names::FullName,
        sem::{RelationAlteration, SemAst, SequenceLookup},
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_statement, schema_layer, source_span},
    };

    #[rstest::rstest]
    #[case::accepted("s", "New.Sequence", false, Some(true), 0)]
    #[case::collision("s", "occupied", true, Some(false), 1)]
    #[case::missing("missing", "New.Sequence", false, None, 1)]
    #[case::skipped("missing", "New.Sequence", true, None, 0)]
    fn retains_outcome_when_diagnostics_are_discarded(
        #[case] source: &str,
        #[case] destination: &str,
        #[case] if_exists: bool,
        #[case] resolved_applicability: Option<bool>,
        #[case] diagnostic_count: usize,
    ) -> testresult::TestResult {
        let mut context = test_helpers::serial_context();
        for setup in ["CREATE SEQUENCE s", "CREATE SEQUENCE occupied"] {
            context = apply_ownership_sql(context, setup)?.into_context();
        }
        let modifier = if if_exists { "IF EXISTS " } else { "" };
        let sql = format!(r#"ALTER SEQUENCE {modifier}{source} RENAME TO "{destination}""#);
        let StatementNode::AlterRelation(syntax) = ownership_statement(&sql)? else {
            panic!("expected ALTER relation syntax");
        };
        context.begin_parameter_type_analysis();
        let statement =
            RelationAlteration::analyze_non_table(&syntax, &mut context, Some(&source_span()))?;
        let SemAst::AlterSequence(alter) = statement else {
            panic!("expected analyzed ALTER SEQUENCE");
        };
        let diagnostics = context.analysis_state_mut().take_problems();
        context.finish_analysis(Ok(()))?;
        assert_eq!(
            diagnostics.len() + context.problems().len(),
            diagnostic_count
        );
        // Namespace validation reports directly to the schema layer. Freezing
        // discards those findings while preserving the catalog used for analysis.
        let context = schema_layer(Path::new("rename-application.sql"), &context.freeze());

        let rename = alter.rename().as_ref().unwrap();
        let canonical_destination = FullName::with_schema("public", destination);
        assert_eq!(rename.requested(), &FullName::from_local_name(source));
        assert_eq!(rename.destination_name().as_str(), destination);
        assert_eq!(*rename.if_exists(), if_exists);
        assert_eq!(rename.applicable(), resolved_applicability == Some(true));
        assert_eq!(
            rename.skipped(),
            resolved_applicability.is_none() && if_exists
        );
        let original = FullName::with_schema("public", "s");
        if resolved_applicability.is_some() {
            assert_eq!(
                rename.lookup(),
                &SequenceLookup::Resolved(
                    context
                        .as_catalog()
                        .get_sequence_impl(&original)
                        .unwrap()
                        .id()
                )
            );
            assert_eq!(rename.destination().as_ref(), Some(&canonical_destination));
        } else {
            assert_eq!(rename.lookup(), &SequenceLookup::Missing);
            assert!(rename.destination().is_none());
        }

        let context = context.apply_alter_sequence(&alter)?;
        assert!(context.problems().is_empty());
        assert_eq!(
            context.as_catalog().get_sequence_impl(&original).is_none(),
            rename.applicable()
        );
        assert_eq!(
            context
                .as_catalog()
                .get_sequence_impl(&canonical_destination)
                .is_some(),
            rename.applicable() || destination == "occupied"
        );
        Ok(())
    }
}

#[cfg(test)]
mod rename_tests {
    use std::path::Path;

    use crate::{
        context::{MutSourcePathWithSpan, ParseContext, dependency::DependencyIdentity},
        names::{ColumnName, FullName, TableName},
        sem::{Kind, SemAst, SequenceLookup},
        test_helpers,
        test_helpers::{apply_ownership_sql, schema_layer, set_search_path, source_span},
    };

    #[test]
    fn rename_preserves_bound_defaults_and_layer_history() -> testresult::TestResult {
        let mut parent = test_helpers::serial_context();
        for sql in [
            "CREATE TABLE items (id serial)",
            "CREATE TABLE consumer (id bigint DEFAULT nextval('public.items_id_seq'::regclass))",
        ] {
            parent = apply_ownership_sql(parent, sql)?.into_context();
        }
        let parent = parent.freeze();
        let mut child = schema_layer(Path::new("rename.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        let (statement, child) = apply_ownership_sql(
            child,
            r#"ALTER SEQUENCE public.items_id_seq RENAME TO "New.Sequence""#,
        )?
        .into_parts();
        let SemAst::AlterSequence(statement) = statement else {
            panic!("expected ALTER SEQUENCE");
        };
        let old = FullName::with_schema("public", "items_id_seq");
        let new = FullName::with_schema("public", "New.Sequence");
        let id = parent.catalog().get_sequence_impl(&old).unwrap().id();
        let destination = DependencyIdentity::Sequence(id);
        let rename = statement.rename().as_ref().unwrap();
        assert_eq!(rename.lookup(), &SequenceLookup::Resolved(id));
        assert_eq!(rename.destination().as_ref(), Some(&new));
        assert!(rename.applicable());
        assert!(child.problems().is_empty());
        assert_eq!(child.as_catalog().object_kind(&old), None);
        assert_eq!(child.as_catalog().object_kind(&new), Some(Kind::sequence()));
        assert!(child.as_catalog().get_sequence_impl(&old).is_none());
        let before = parent.catalog().get_sequence_impl(&old).unwrap();
        let after = child.as_catalog().get_sequence_impl(&new).unwrap();
        let before_location = before.creation_location().unwrap();
        let after_location = after.creation_location().unwrap();
        assert_eq!(after_location.source_path(), before_location.source_path());
        assert_eq!(after_location.span(), before_location.span());
        assert_eq!(after.owner(), before.owner());
        assert!(after.same_catalog_identity(before));
        assert_eq!(after.alter_statements().len(), 1);
        let recorded = after.alter_statements()[0].source_location().unwrap();
        let expected = statement.source_location().unwrap();
        assert_eq!(recorded.source_path(), expected.source_path());
        assert_eq!(recorded.span(), expected.span());
        let table = FullName::with_schema("public", "items");
        let column = ColumnName::from("id");
        let owner = DependencyIdentity::TableColumn(
            child.as_catalog().get_table_impl(&table).unwrap().id(),
            column.clone(),
        );
        assert_eq!(
            child.as_catalog().dependency_targets(&destination),
            &[DependencyIdentity::Schema("public".into()), owner.clone()]
        );
        assert_eq!(
            child.as_catalog().registered_dependents(&owner)[0].dependent(),
            &destination
        );
        assert_eq!(
            child
                .as_catalog()
                .sequences_owned_by(&TableName::from(table.clone()))[0]
                .name(),
            &new
        );
        assert_eq!(
            child.as_catalog().registered_dependents(&destination).len(),
            2
        );
        for table in [table, FullName::with_schema("public", "consumer")] {
            let default = DependencyIdentity::ColumnDefault(
                child.as_catalog().get_table_impl(&table).unwrap().id(),
                column.clone(),
            );
            assert_eq!(
                test_helpers::sequence_targets(child.as_catalog().dependency_targets(&default)),
                std::slice::from_ref(&destination)
            );
            assert_eq!(
                test_helpers::sequence_targets(parent.catalog().dependency_targets(&default)),
                std::slice::from_ref(&destination)
            );
        }
        let (_, child) =
            apply_ownership_sql(child, r#"DROP SEQUENCE public."New.Sequence" RESTRICT"#)?
                .into_parts();
        assert_eq!(child.problems()[0].code(), "drop_sequence_dependency");

        let renamed = child.freeze();
        let mut next = schema_layer(Path::new("next.sql"), &renamed);
        next.set_source_path_with_span(&source_span());
        for sql in [
            r#"ALTER SEQUENCE public."New.Sequence" RENAME TO final_seq"#,
            "CREATE SEQUENCE public.items_id_seq",
        ] {
            next = apply_ownership_sql(next, sql)?.into_context();
        }
        let final_name = FullName::with_schema("public", "final_seq");
        assert!(next.problems().is_empty());
        assert!(next.as_catalog().get_sequence_impl(&new).is_none());
        assert_eq!(
            next.as_catalog()
                .get_sequence_impl(&final_name)
                .unwrap()
                .alter_statements()
                .len(),
            2
        );
        assert!(
            next.as_catalog()
                .get_sequence_impl(&final_name)
                .unwrap()
                .same_catalog_identity(before)
        );
        assert!(
            !next
                .as_catalog()
                .get_sequence_impl(&old)
                .unwrap()
                .same_catalog_identity(before)
        );
        let replacement = next.as_catalog().get_sequence_impl(&old).unwrap().id();
        assert_eq!(
            next.as_catalog()
                .dependency_targets(&DependencyIdentity::Sequence(replacement)),
            &[DependencyIdentity::Schema("public".into())]
        );
        assert_eq!(
            next.as_catalog().registered_dependents(&destination).len(),
            2
        );
        assert_eq!(
            next.as_catalog().get_sequence_by_id(id).unwrap().0,
            &final_name
        );
        assert_eq!(
            next.as_catalog().get_sequence_by_id(replacement).unwrap().0,
            &old
        );
        let sibling = schema_layer(Path::new("sibling.sql"), &parent);
        assert_eq!(sibling.as_catalog().get_sequence_by_id(id).unwrap().0, &old);
        assert_eq!(renamed.catalog().get_sequence_by_id(id).unwrap().0, &new);
        Ok(())
    }

    #[test]
    fn detached_serial_reference_follows_original_across_rename_and_name_reuse()
    -> testresult::TestResult {
        let mut parent = test_helpers::serial_context();
        for sql in [
            "CREATE TABLE items (id serial)",
            "ALTER SEQUENCE items_id_seq OWNED BY NONE",
            "ALTER TABLE items ALTER COLUMN id SET DEFAULT 42",
        ] {
            parent = apply_ownership_sql(parent, sql)?.into_context();
        }
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let table = FullName::with_schema("public", "items");
        let old_name = FullName::with_schema("public", "items_id_seq");
        let new_name = FullName::with_schema("public", "detached_seq");
        let original = parent.catalog().get_sequence_impl(&old_name).unwrap();
        let key = DependencyIdentity::Sequence(original.id());
        assert_eq!(
            parent.catalog().dependency_targets(&key),
            &[DependencyIdentity::Schema("public".into())]
        );
        assert!(parent.catalog().registered_dependents(&key).is_empty());

        let mut child = schema_layer(Path::new("detach-rename.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        for sql in [
            "ALTER SEQUENCE items_id_seq RENAME TO detached_seq",
            "CREATE SEQUENCE items_id_seq",
        ] {
            child = apply_ownership_sql(child, sql)?.into_context();
        }
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let renamed = child.as_catalog().get_sequence_impl(&new_name).unwrap();
        let replacement = child.as_catalog().get_sequence_impl(&old_name).unwrap();
        assert!(renamed.same_catalog_identity(original));
        assert!(!replacement.same_catalog_identity(original));
        assert_eq!(
            child.as_catalog().dependency_targets(&key),
            &[DependencyIdentity::Schema("public".into())]
        );
        assert!(child.as_catalog().registered_dependents(&key).is_empty());
        let child_serial = child
            .as_catalog()
            .serial_sequences_for_table(child.as_catalog().get_table_impl(&table).unwrap());
        assert_eq!(child_serial.len(), 1);
        assert!(std::ptr::eq(child_serial[0], renamed));

        let parent_serial = parent
            .catalog()
            .serial_sequences_for_table(parent.catalog().get_table_impl(&table).unwrap());
        assert_eq!(parent_serial.len(), 1);
        assert!(std::ptr::eq(parent_serial[0], original));
        assert!(parent.catalog().get_sequence_impl(&new_name).is_none());
        Ok(())
    }

    #[rstest::rstest]
    #[case::occupied(
        "ALTER SEQUENCE public.s RENAME TO occupied",
        Some("conflicting_creation")
    )]
    #[case::same_name("ALTER SEQUENCE public.s RENAME TO s", Some("conflicting_creation"))]
    #[case::missing("ALTER SEQUENCE missing RENAME TO dest", Some("sequence_not_found"))]
    #[case::skipped("ALTER SEQUENCE IF EXISTS missing RENAME TO dest", None)]
    #[case::shadowed(
        "ALTER SEQUENCE IF EXISTS s RENAME TO dest",
        Some("alter_sequence_wrong_kind")
    )]
    #[case::foreign_catalog(
        "ALTER SEQUENCE IF EXISTS other_catalog.public.s RENAME TO dest",
        Some("cross_database_alter_sequence")
    )]
    fn unapplied_rename_keeps_the_catalog(
        #[case] sql: &str,
        #[case] diagnostic: Option<&str>,
    ) -> testresult::TestResult {
        let mut context = test_helpers::serial_context();
        for setup in [
            "CREATE SCHEMA earlier",
            "CREATE SEQUENCE public.s",
            "CREATE TABLE public.occupied (id integer)",
            "CREATE TABLE earlier.s (id integer)",
        ] {
            context = apply_ownership_sql(context, setup)?.into_context();
        }
        set_search_path(&mut context, &["earlier", "public"]);
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let (statement, context) = apply_ownership_sql(context, sql)?.into_parts();
        let SemAst::AlterSequence(statement) = statement else {
            panic!("expected ALTER SEQUENCE");
        };
        let rename = statement.rename().as_ref().unwrap();
        assert!(!rename.applicable());
        assert_eq!(rename.skipped(), diagnostic.is_none());
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            diagnostic.into_iter().collect::<Vec<_>>()
        );
        assert!(
            context
                .as_catalog()
                .get_sequence_impl(&FullName::with_schema("public", "s"))
                .is_some()
        );
        assert_eq!(
            context
                .as_catalog()
                .object_kind(&FullName::with_schema("earlier", "s")),
            Some(Kind::table())
        );
        assert_eq!(
            context
                .as_catalog()
                .object_kind(&FullName::with_schema("public", "occupied")),
            Some(Kind::table())
        );
        Ok(())
    }
}

/// An explicit sequence dependency, distinguishing OWNED BY NONE from an omitted edit.
#[derive(Clone, Debug)]
pub struct SequenceDependency(Option<SequenceOwnership>);

impl From<Option<TableId>> for SequenceDependency {
    fn from(relation: Option<TableId>) -> Self {
        Self(relation.map(SequenceOwnership::Relation))
    }
}

impl SequenceDependency {
    pub(crate) const fn ownership(&self) -> Option<&SequenceOwnership> {
        self.0.as_ref()
    }

    /// Bound owning column for an explicit OWNED BY target.
    pub const fn column(&self) -> Option<&ColumnName> {
        if let Some(owning) = &self.0 {
            owning.column()
        } else {
            None
        }
    }

    /// Bound owning view, if the OWNED BY target is a view column.
    pub const fn view_id(&self) -> Option<ViewId> {
        match &self.0 {
            Some(owning) => owning.view_id(),
            None => None,
        }
    }

    /// Bound owning table, if the OWNED BY target is a table.
    pub const fn table_id(&self) -> Option<TableId> {
        match &self.0 {
            Some(owning) => owning.table_id(),
            None => None,
        }
    }
}

// Analysis owned by the semantic definitions in this module.

impl AlterSequence {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstAlterSequence,
        context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let mut context = context;
        let requested = FullName::from_ast_name(ast.name())?;
        if let Some(destination) = ast.destination_schema() {
            return Self::from_schema_move_and_apply(ast, &requested, destination, context);
        }
        let sequence = context.get_sequence(&requested).cloned();
        if sequence.is_none() {
            context.report_analysis_problem(AnalysisProblem::sequence_not_found(&requested))?;
        }
        let mut alter_sequence = Self::new(&requested, sequence.as_ref().map(Sequence::id), &[])
            .with_source_location(context.get_source_path_with_span());
        for option in ast.options() {
            if option.name() != "owned_by" {
                continue;
            }
            if let Some(sequence) = &sequence
                && sequence.is_identity_sequence()
            {
                context.report_analysis_problem(AnalysisProblem::Sequence(
                    SequenceProblem::AlterIdentityOwnership(sequence.name().into()),
                ))?;
                alter_sequence.rejected = true;
                break;
            }
            let binding = if let Some(column) =
                CreateSequence::owned_column_from_ast_option(option)?
            {
                let Some(owning) = column.resolve(&mut context)? else {
                    alter_sequence.rejected = true;
                    continue;
                };
                if let Some(sequence) = &sequence
                    && !owning.permits_sequence(&mut context, sequence.name(), sequence.owner())?
                {
                    alter_sequence.rejected = true;
                    continue;
                }
                Some(owning)
            } else {
                None
            };
            alter_sequence.owned_by = Some(SequenceDependency(binding));
        }
        let context = if alter_sequence.can_apply() {
            context.apply_alter_sequence(&alter_sequence)?
        } else {
            context
        };
        Ok(AstAndContextPair::new(
            SemAst::alter_sequence(&alter_sequence),
            context,
        ))
    }

    fn from_schema_move_and_apply<TContext: ParseContext>(
        ast: &AstAlterSequence,
        requested: &FullName,
        destination: &AstName,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let schema = FullName::from_ast_name(destination)?;
        let mut statement = Self::new(requested, None, &[])
            .with_source_location(context.get_source_path_with_span());
        statement.schema_move = Some(SequenceSchemaMove::analyze(
            &mut context,
            requested,
            SchemaName::from(schema.name().as_str()),
            ast.missing_ok(),
        )?);
        let context = if statement.can_apply() {
            context.apply_alter_sequence(&statement)?
        } else {
            context
        };
        Ok(AstAndContextPair::new(
            SemAst::alter_sequence(&statement),
            context,
        ))
    }
}

#[cfg(test)]
mod owning_column_tests {
    use crate::{
        context::dependency::DependencyIdentity,
        names::{ColumnName, FullName},
        sem::SemAst,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[rstest::rstest]
    #[case::schema("other.items")]
    #[case::known_role("public.other_items")]
    fn alter_rejects_incompatible_ownership_without_replacing_previous_binding(
        #[case] table: &str,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE SCHEMA other",
            "CREATE TABLE items (id integer)",
            "CREATE TABLE other.items (id integer)",
            "CREATE TABLE other_items (id integer)",
            "ALTER TABLE other_items OWNER TO bob",
            "CREATE SEQUENCE counter",
            "ALTER SEQUENCE counter OWNER TO alice",
            "ALTER SEQUENCE counter OWNED BY items.id",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let name = FullName::with_schema("public", "counter");
        let identity = DependencyIdentity::Sequence(
            context.as_catalog().get_sequence_impl(&name).unwrap().id(),
        );
        let previous = DependencyIdentity::TableColumn(
            context
                .as_catalog()
                .get_table_impl(&FullName::with_schema("public", "items"))
                .unwrap()
                .id(),
            ColumnName::from("id"),
        );
        let (statement, context) = apply_ownership_sql(
            context,
            &format!("ALTER SEQUENCE counter OWNED BY {table}.id"),
        )?
        .into_parts();
        let SemAst::AlterSequence(edit) = statement else {
            panic!("expected analyzed ALTER SEQUENCE");
        };
        assert!(!edit.can_apply());
        assert_eq!(context.problems()[0].code(), "sequence_ownership_mismatch");
        assert_eq!(
            context.as_catalog().dependency_targets(&identity),
            &[DependencyIdentity::Schema("public".into()), previous]
        );
        let sequence = context.as_catalog().get_sequence_impl(&name).unwrap();
        assert_eq!(sequence.alter_statements().len(), 2);
        assert_eq!(
            sequence.owned_by(&context).unwrap(),
            &FullName::with_schema("public", "items")
        );
        Ok(())
    }
}
