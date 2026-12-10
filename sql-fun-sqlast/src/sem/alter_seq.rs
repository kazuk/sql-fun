use crate::sem::TableId;
use crate::{
    ast::{AlterSequence as AstAlterSequence, Name as AstName},
    names::{CatalogName, ColumnName, FullName, LocalName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, CreateSequence, Kind,
        OwnerSpecification, ParseContext, SemAst, SourcePathWithSpan, ViewId,
        alter_table::AlterObjSubCommand,
        create_seq::SequenceOwnership,
        search_path::{expand_relation_search_path, postgres_database},
    },
};
use ::sql_fun_core::analysis_problem::SequenceProblem;

/// Analyzed ALTER SEQUENCE statement.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct AlterSequence {
    seq_name: FullName,
    #[getter(skip)]
    source_location: Option<SourcePathWithSpan>,
    #[getter(skip)]
    rejected: bool,
    commands: Vec<AlterObjSubCommand>,
    /// Explicit dependency change; absent means preserve the current dependency.
    owned_by: Option<SequenceDependency>,
    rename: Option<SequenceRename>,
}

impl AlterSequence {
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
        name: &FullName,
        owner: &OwnerSpecification,
        location: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self::new(name, &[AlterObjSubCommand::ChangeOwner(owner.clone())])
            .with_source_location(location)
    }

    pub(crate) fn can_apply(&self) -> bool {
        !self.rejected && self.rename.as_ref().is_none_or(|rename| rename.applicable)
    }

    pub(crate) fn validate_role_owner(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if !self.can_apply() {
            return Ok(());
        }
        if let Some(sequence) = context.get_sequence(&self.seq_name).cloned() {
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

    /// create `alter sequence` statement
    #[must_use]
    pub fn new(seq_name: &FullName, commands: &[AlterObjSubCommand]) -> Self {
        Self {
            seq_name: seq_name.clone(),
            commands: commands.to_vec(),
            source_location: None,
            rejected: commands
                .iter()
                .any(|command| !command.declaration_can_apply()),
            owned_by: None,
            rename: None,
        }
    }
}

/// The result of looking up a PostgreSQL sequence target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SequenceLookup {
    /// The exact catalog identity of the sequence.
    Resolved(FullName),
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
            Some((name, Kind::Sequence)) => Self::Resolved(name),
            Some((name, kind)) => Self::WrongKind(name, kind),
            None => Self::Missing,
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

    pub(crate) fn catalog_keys(&self) -> Option<(&FullName, &FullName)> {
        let source = self.resolved_source()?;
        self.destination
            .as_ref()
            .filter(|_| self.applicable)
            .map(|destination| (source, destination))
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
        let mut statement = Self::new(rename.resolved_source().unwrap_or(requested), &[])
            .with_source_location(source);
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
            SequenceLookup::Resolved(source) => {
                Some(Self::destination_in_source_schema(source, destination_name))
            }
            _ => None,
        };
        if let Some(problem) = Self::lookup_problem(requested, &lookup, if_exists) {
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

    fn lookup_problem(
        requested: &FullName,
        lookup: &SequenceLookup,
        if_exists: bool,
    ) -> Option<AnalysisProblem> {
        match lookup {
            SequenceLookup::Resolved(_) => None,
            SequenceLookup::Missing if if_exists => None,
            SequenceLookup::Missing => Some(AnalysisProblem::sequence_not_found(requested)),
            SequenceLookup::WrongKind(name, _) => Some(AnalysisProblem::Sequence(
                SequenceProblem::AlterWrongKind(name.into()),
            )),
            SequenceLookup::CrossDatabase => Some(AnalysisProblem::Sequence(
                SequenceProblem::CrossDatabaseAlter(requested.into()),
            )),
        }
    }

    const fn resolved_source(&self) -> Option<&FullName> {
        match &self.lookup {
            SequenceLookup::Resolved(source) => Some(source),
            _ => None,
        }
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
        context::{ParseContext, SequenceInfoRead, SequenceInfoWrite},
        names::FullName,
        sem::{RelationAlteration, SemAst, SequenceLookup},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_statement},
            schema_layer, serial, source_span,
        },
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
        let mut context = serial::context();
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
            RelationAlteration::from_ast_inner(&syntax, &mut context, Some(&source_span()))?;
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
            assert_eq!(rename.lookup(), &SequenceLookup::Resolved(original.clone()));
            assert_eq!(rename.destination().as_ref(), Some(&canonical_destination));
        } else {
            assert_eq!(rename.lookup(), &SequenceLookup::Missing);
            assert!(rename.destination().is_none());
        }

        let context = context.apply_alter_sequence(&alter)?;
        assert!(context.problems().is_empty());
        assert_eq!(
            context.get_sequence_impl(&original).is_none(),
            rename.applicable()
        );
        assert_eq!(
            context.get_sequence_impl(&canonical_destination).is_some(),
            rename.applicable() || destination == "occupied"
        );
        Ok(())
    }
}

#[cfg(test)]
mod rename_tests {
    use std::path::Path;

    use crate::{
        context::{
            BaseParseContext, MutSourcePathWithSpan, ObjectInfoRead, ParseContext,
            SequenceInfoRead, TableInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName, TableName},
        sem::{Kind, SemAst, SequenceLookup},
        test_helpers::{
            ownership::apply_ownership_sql, schema_layer, serial, source_span,
            unqualified_tables::set_search_path,
        },
    };

    #[test]
    fn rename_rekeys_bound_defaults_and_preserves_layer_history() -> testresult::TestResult {
        let mut parent = serial::context();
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
        let destination = DependencyIdentity::Sequence(new.clone());
        let original = DependencyIdentity::Sequence(old.clone());
        let rename = statement.rename().as_ref().unwrap();
        assert_eq!(rename.lookup(), &SequenceLookup::Resolved(old.clone()));
        assert_eq!(rename.destination().as_ref(), Some(&new));
        assert!(rename.applicable());
        assert!(child.problems().is_empty());
        assert_eq!(child.object_kind(&old), None);
        assert_eq!(child.object_kind(&new), Some(Kind::sequence()));
        assert_eq!(child.sequence_names(), vec![new.clone()]);
        let before = parent.get_sequence_impl(&old).unwrap();
        let after = child.get_sequence_impl(&new).unwrap();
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
            TableInfoRead::get_table_impl(&child, &table).unwrap().id(),
            column.clone(),
        );
        assert_eq!(
            child.dependency_targets(&destination),
            std::slice::from_ref(&owner)
        );
        assert_eq!(
            child.registered_dependents(&owner)[0].dependent(),
            &destination
        );
        assert_eq!(
            child.sequences_owned_by(&TableName::from(table.clone()))[0].name(),
            &new
        );
        assert!(child.dependency_targets(&original).is_empty());
        assert!(child.registered_dependents(&original).is_empty());
        assert_eq!(child.registered_dependents(&destination).len(), 2);
        for table in [table, FullName::with_schema("public", "consumer")] {
            let default = DependencyIdentity::ColumnDefault(
                TableInfoRead::get_table_impl(&child, &table).unwrap().id(),
                column.clone(),
            );
            assert_eq!(
                child.dependency_targets(&default),
                std::slice::from_ref(&destination)
            );
            assert_eq!(
                parent.dependency_targets(&default),
                std::slice::from_ref(&original)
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
        assert!(next.get_sequence_impl(&new).is_none());
        assert_eq!(
            next.get_sequence_impl(&final_name)
                .unwrap()
                .alter_statements()
                .len(),
            2
        );
        assert!(
            next.get_sequence_impl(&final_name)
                .unwrap()
                .same_catalog_identity(before)
        );
        assert!(
            !next
                .get_sequence_impl(&old)
                .unwrap()
                .same_catalog_identity(before)
        );
        assert!(next.dependency_targets(&original).is_empty());
        assert_eq!(
            next.registered_dependents(&DependencyIdentity::Sequence(final_name))
                .len(),
            2
        );
        let sibling = schema_layer(Path::new("sibling.sql"), &parent);
        assert_eq!(sibling.sequence_names(), vec![old]);
        assert_eq!(renamed.sequence_names(), vec![new]);
        Ok(())
    }

    #[test]
    fn detached_serial_reference_follows_original_across_rename_and_name_reuse()
    -> testresult::TestResult {
        let mut parent = serial::context();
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
        let old_key = DependencyIdentity::Sequence(old_name.clone());
        let new_key = DependencyIdentity::Sequence(new_name.clone());
        let original = parent.get_sequence_impl(&old_name).unwrap();
        assert!(parent.dependency_targets(&old_key).is_empty());
        assert!(parent.registered_dependents(&old_key).is_empty());

        let mut child = schema_layer(Path::new("detach-rename.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        for sql in [
            "ALTER SEQUENCE items_id_seq RENAME TO detached_seq",
            "CREATE SEQUENCE items_id_seq",
        ] {
            child = apply_ownership_sql(child, sql)?.into_context();
        }
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let renamed = child.get_sequence_impl(&new_name).unwrap();
        let replacement = child.get_sequence_impl(&old_name).unwrap();
        assert!(renamed.same_catalog_identity(original));
        assert!(!replacement.same_catalog_identity(original));
        assert!(child.dependency_targets(&new_key).is_empty());
        assert!(child.registered_dependents(&new_key).is_empty());
        let child_serial = child.serial_sequences_for_table(child.get_table_impl(&table).unwrap());
        assert_eq!(child_serial.len(), 1);
        assert!(std::ptr::eq(child_serial[0], renamed));

        let parent_serial =
            parent.serial_sequences_for_table(parent.get_table_impl(&table).unwrap());
        assert_eq!(parent_serial.len(), 1);
        assert!(std::ptr::eq(parent_serial[0], original));
        assert!(parent.get_sequence_impl(&new_name).is_none());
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
        let mut context = serial::context();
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
        assert_eq!(
            context.sequence_names(),
            vec![FullName::with_schema("public", "s")]
        );
        assert_eq!(
            context.object_kind(&FullName::with_schema("earlier", "s")),
            Some(Kind::table())
        );
        assert_eq!(
            context.object_kind(&FullName::with_schema("public", "occupied")),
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
        let mut alter_sequence =
            Self::new(&requested, &[]).with_source_location(context.get_source_path_with_span());
        let sequence = context.get_sequence(&requested).cloned();
        if let Some(sequence) = &sequence {
            alter_sequence.seq_name.clone_from(sequence.name());
        } else {
            context.report_analysis_problem(AnalysisProblem::sequence_not_found(&requested))?;
            alter_sequence.rejected = true;
        }
        for option in ast.options() {
            if option.name() != "owned_by" {
                continue;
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
}

#[cfg(test)]
mod owning_column_tests {
    use crate::context::TableInfoRead;
    use crate::{
        context::{BaseParseContext, SequenceInfoRead, dependency::DependencyIdentity},
        names::{ColumnName, FullName},
        sem::SemAst,
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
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
        let identity = DependencyIdentity::Sequence(name.clone());
        let previous = DependencyIdentity::TableColumn(
            TableInfoRead::get_table_impl(&context, &FullName::with_schema("public", "items"))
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
        assert_eq!(context.dependency_targets(&identity), &[previous]);
        let sequence = context.get_sequence_impl(&name).unwrap();
        assert_eq!(sequence.alter_statements().len(), 2);
        assert_eq!(
            sequence.owned_by(&context).unwrap(),
            &FullName::with_schema("public", "items")
        );
        Ok(())
    }
}
