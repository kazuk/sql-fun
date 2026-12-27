//! PostgreSQL tablespace DDL and its catalog effects.
use ::sql_fun_core::analysis_problem::{InvalidTablespaceOptionValue, TablespaceProblem};

use crate::{
    ast::{
        CreateTablespace, Expr, SyntaxOption, SyntaxValue, TablespaceAction, TablespaceOptions,
        TablespaceStatement,
    },
    catalog_objects::{Tablespace, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, OwnerSpecification, SemAst,
        storage_setting::StorageSetting,
    },
};

/// An analyzed tablespace statement and its validated catalog change.
#[derive(Clone, Debug)]
pub struct TablespaceChange {
    name: String,
    update: Option<TablespaceUpdate>,
}

#[derive(Clone, Debug)]
pub(crate) enum TablespaceUpdate {
    Store(Tablespace),
    Rename(Tablespace),
    Drop,
}

impl TablespaceChange {
    /// The requested canonical name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) const fn update(&self) -> Option<&TablespaceUpdate> {
        self.update.as_ref()
    }

    pub(crate) fn analyze(
        ast: &TablespaceStatement,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let update = match Self::resolve(ast, context)? {
            Ok(update) => update,
            Err(problem) => {
                context.report_analysis_problem(AnalysisProblem::Tablespace(problem))?;
                None
            }
        };
        Ok(Self {
            name: ast.name().to_owned(),
            update,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &TablespaceStatement,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let change = Self::analyze(ast, &mut context)?;
        let context = context.apply_tablespace(&change)?;
        Ok(AstAndContextPair::new(SemAst::tablespace(change), context))
    }

    fn resolve(
        ast: &TablespaceStatement,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, TablespaceProblem>, AnalysisError> {
        let name = ast.name();
        match ast.action() {
            TablespaceAction::Create(create) => Self::create(name, create, context),
            TablespaceAction::Rename(rename) => {
                Ok(Self::rename(name, rename.destination(), context))
            }
            TablespaceAction::Options(options) => Ok(Self::alter_options(name, options, context)),
            TablespaceAction::Drop(drop) => Ok(Self::drop(name, drop.if_exists(), context)),
        }
    }

    fn create(
        name: &str,
        create: &CreateTablespace,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, TablespaceProblem>, AnalysisError> {
        if let Err(problem) = Self::validate_new_name(name, context.tablespace(name).is_some()) {
            return Ok(Err(problem));
        }
        let owner = match create.owner() {
            Some(owner) => OwnerSpecification::from_ast(owner, context)?,
            None => OwnerSpecification::current_user(),
        };
        if !owner.can_apply() {
            return Ok(Ok(None));
        }
        let mut space = Tablespace::new(name, owner, create.location());
        Ok(Self::set_options(&mut space, create.options())
            .map(|()| Some(TablespaceUpdate::Store(space))))
    }

    fn alter_options(
        name: &str,
        options: &TablespaceOptions,
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, TablespaceProblem> {
        if options.reset() {
            Self::clear_options(name, options.options(), context)
        } else {
            Self::change_options(name, options.options(), context)
        }
    }

    fn change_options(
        name: &str,
        options: &[SyntaxOption],
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, TablespaceProblem> {
        let mut space = Self::existing(name, context)?;
        Self::set_options(&mut space, options)?;
        Ok(Some(TablespaceUpdate::Store(space)))
    }

    fn clear_options(
        name: &str,
        options: &[SyntaxOption],
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, TablespaceProblem> {
        let space = Self::existing(name, context)?;
        Self::reset_options(space, options).map(Some)
    }

    fn existing(name: &str, context: &impl ParseContext) -> Result<Tablespace, TablespaceProblem> {
        context
            .tablespace(name)
            .cloned()
            .ok_or_else(|| TablespaceProblem::Missing(name.to_owned()))
    }

    fn rename(
        name: &str,
        destination: &str,
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, TablespaceProblem> {
        let mut space = Self::existing(name, context)?;
        Self::validate_new_name(destination, context.tablespace(destination).is_some())?;
        space.rename(destination);
        Ok(Some(TablespaceUpdate::Rename(space)))
    }

    fn reset_options(
        mut space: Tablespace,
        options: &[SyntaxOption],
    ) -> Result<TablespaceUpdate, TablespaceProblem> {
        for option in options {
            if option.value().is_some() {
                return Err(TablespaceProblem::ResetWithValue(option.name().to_owned()));
            }
            if option.namespace().is_none() {
                space.reset_option(option.name());
            }
        }
        Ok(TablespaceUpdate::Store(space))
    }

    fn drop(
        name: &str,
        if_exists: bool,
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, TablespaceProblem> {
        let space = match Self::existing(name, context) {
            Ok(space) => space,
            Err(_) if if_exists => return Ok(None),
            Err(problem) => return Err(problem),
        };
        if space.is_builtin() {
            return Err(TablespaceProblem::BuiltinDrop(name.to_owned()));
        }
        if !context
            .registered_dependents(&DependencyIdentity::Tablespace(space.id()))
            .is_empty()
        {
            return Err(TablespaceProblem::NotEmpty(name.to_owned()));
        }
        Ok(Some(TablespaceUpdate::Drop))
    }

    fn validate_new_name(name: &str, occupied: bool) -> Result<(), TablespaceProblem> {
        if name.starts_with("pg_") {
            return Err(TablespaceProblem::ReservedName(name.to_owned()));
        }
        if occupied {
            return Err(TablespaceProblem::Duplicate(name.to_owned()));
        }
        Ok(())
    }

    fn option_value(option: &SyntaxOption) -> Result<String, TablespaceProblem> {
        let Some(SyntaxValue::Expression(Expr::Literal(value))) = option.value() else {
            return Err(TablespaceProblem::InvalidOption(option.name().to_owned()));
        };
        value
            .tablespace_option_text()
            .ok_or_else(|| TablespaceProblem::InvalidOption(option.name().to_owned()))
    }

    fn set_options(
        space: &mut Tablespace,
        options: &[SyntaxOption],
    ) -> Result<(), TablespaceProblem> {
        let mut seen = std::collections::HashSet::new();
        for option in options {
            let name = option.name();
            if option.namespace().is_some() {
                return Err(TablespaceProblem::UnknownOption(name.to_owned()));
            }
            if !seen.insert(name) {
                return Err(TablespaceProblem::DuplicateOption(name.to_owned()));
            }
            let value = Self::option_value(option)?;
            let valid = match name.as_str() {
                "seq_page_cost" | "random_page_cost" => StorageSetting::real(&value)
                    .is_some_and(|number| (0.0..=f64::MAX).contains(&number)),
                "effective_io_concurrency" | "maintenance_io_concurrency" => {
                    StorageSetting::integer(&value)
                        .is_some_and(|number| (0..=1000).contains(&number))
                }
                _ => return Err(TablespaceProblem::UnknownOption(name.to_owned())),
            };
            if !valid {
                return Err(TablespaceProblem::InvalidValue(
                    InvalidTablespaceOptionValue::new(name.to_owned(), value),
                ));
            }
            space.set_option(name, value);
        }
        Ok(())
    }
}

/// A tablespace name and the outcome of resolving it.
#[derive(Clone, Debug)]
pub struct TablespaceReference {
    name: String,
    id: Option<TablespaceId>,
}

impl TablespaceReference {
    /// Canonical name supplied by the statement.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Resolved catalog identity, absent after a reference error.
    pub const fn id(&self) -> Option<TablespaceId> {
        self.id
    }

    pub(crate) fn for_creation(
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<TablespaceId>,
        partitioned: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut id = context.resolve_tablespace(declared, temporary, inherited)?;
        if partitioned
            && id == Some(TablespaceId::PG_DEFAULT)
            && (declared.is_some() || context.configured_tablespace(temporary).is_some())
        {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::PartitionedDefault,
            ))?;
            id = None;
        }
        let name = if let Some(name) = declared {
            name.to_owned()
        } else if let Some(id) = id
            && let Some(space) = context.tablespace_by_id(id)
        {
            space.name().to_owned()
        } else {
            String::new()
        };
        Ok(Self { name, id })
    }

    pub(crate) fn resolve(
        name: &str,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let id = context.tablespace(name).map(Tablespace::id);
        if id.is_none() {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::Missing(name.to_owned()),
            ))?;
        }
        Ok(Self {
            name: name.to_owned(),
            id,
        })
    }

    pub(crate) fn destination(
        name: &str,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut reference = Self::resolve(name, context)?;
        if reference.id == Some(TablespaceId::GLOBAL) {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::SharedOnly,
            ))?;
            reference.id = None;
        }
        Ok(reference)
    }
}
