use crate::{
    ast::AlterSequence as AstAlterSequence,
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, CreateSequence, OwnerSpecification,
        ParseContext, SemAst, SourcePathWithSpan, alter_table::AlterObjSubCommand,
        create_seq::SequenceOwnership,
    },
};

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

    pub(crate) const fn can_apply(&self) -> bool {
        !self.rejected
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
        }
    }
}

/// An explicit sequence dependency, distinguishing OWNED BY NONE from an omitted edit.
#[derive(Clone, Debug)]
pub struct SequenceDependency(Option<SequenceOwnership>);

impl From<Option<&TableName>> for SequenceDependency {
    fn from(relation: Option<&TableName>) -> Self {
        Self(relation.cloned().map(SequenceOwnership::Relation))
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

    /// Bound owning relation. NONE clears the association.
    pub const fn relation(&self) -> Option<&TableName> {
        if let Some(owning) = &self.0 {
            Some(owning.table())
        } else {
            None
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
                Some(SequenceOwnership::Column(owning))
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
        let previous = DependencyIdentity::Column(
            FullName::with_schema("public", "items"),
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
            sequence.owned_by().unwrap().full_name(),
            &FullName::with_schema("public", "items")
        );
        Ok(())
    }
}
