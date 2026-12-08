use crate::{
    ast::AlterSequence as AstAlterSequence,
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AstAndContextPair, CreateSequence, OwnerSpecification, ParseContext, SemAst,
        SourcePathWithSpan, alter_table::AlterObjSubCommand,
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

    pub(crate) fn with_owned_by(mut self, column: Option<(TableName, ColumnName)>) -> Self {
        self.owned_by = Some(SequenceDependency {
            relation: column.as_ref().map(|(table, _)| table.clone()),
            column: column.map(|(_, column)| column),
        });
        self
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
pub struct SequenceDependency {
    relation: Option<TableName>,
    column: Option<ColumnName>,
}
impl From<Option<&TableName>> for SequenceDependency {
    fn from(relation: Option<&TableName>) -> Self {
        Self {
            relation: relation.cloned(),
            column: None,
        }
    }
}
impl SequenceDependency {
    /// Bound owning column for an explicit OWNED BY target.
    pub const fn column(&self) -> Option<&ColumnName> {
        self.column.as_ref()
    }

    /// Bound owning relation; None is the explicit OWNED BY NONE choice.
    pub const fn relation(&self) -> Option<&TableName> {
        self.relation.as_ref()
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
        let mut alter_sequence = Self::new(&FullName::from_ast_name(ast.name())?, &[])
            .with_source_location(context.get_source_path_with_span());
        for option in ast.options() {
            if option.name() == "owned_by" {
                let binding = if let Some((requested, column)) =
                    CreateSequence::owned_column_from_ast_option(option)?
                {
                    let Some(table) =
                        CreateSequence::resolve_owning_column(&mut context, &requested, &column)?
                    else {
                        alter_sequence.rejected = true;
                        continue;
                    };
                    Some((table, column))
                } else {
                    None
                };
                alter_sequence = alter_sequence.with_owned_by(binding);
            }
        }
        let context = context.apply_alter_sequence(&alter_sequence)?;
        Ok(AstAndContextPair::new(
            SemAst::alter_sequence(&alter_sequence),
            context,
        ))
    }
}
