//! PostgreSQL tablespace DDL and its catalog effects.
use ::sql_fun_core::analysis_problem::{InvalidTablespaceOptionValue, TablespaceProblem};

use crate::{
    ast::{
        CreateTablespace, Expr, SyntaxOption, SyntaxValue, TablespaceAction, TablespaceOptions,
        TablespaceStatement, VariableSet, VariableSetKind,
    },
    catalog_objects::{Tablespace, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, OwnerSpecification, ScalarConstExpr,
        SemAst, SemScalarExpr, storage_setting::StorageSetting,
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
        let update = Self::resolve(ast, context)?;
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
    ) -> Result<Option<TablespaceUpdate>, AnalysisError> {
        let name = ast.name();
        match ast.action() {
            TablespaceAction::Create(create) => Self::create(name, create, context),
            TablespaceAction::Rename(rename) => Self::rename(name, rename.destination(), context),
            TablespaceAction::Options(options) => Self::alter_options(name, options, context),
            TablespaceAction::Drop(drop) => Self::drop(name, drop.if_exists(), context),
        }
    }

    fn create(
        name: &str,
        create: &CreateTablespace,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, AnalysisError> {
        if let Err(problem) = Self::validate_new_name(name, context.tablespace(name).is_some()) {
            context.report_analysis_problem(AnalysisProblem::Tablespace(problem))?;
            return Ok(None);
        }
        let owner = match create.owner() {
            Some(owner) => OwnerSpecification::from_ast(owner, context)?,
            None => OwnerSpecification::current_user(),
        };
        if !owner.can_apply() {
            return Ok(None);
        }
        let mut space = Tablespace::new(name, owner, create.location());
        if let Err(problem) = Self::set_options(&mut space, create.options()) {
            context.report_analysis_problem(AnalysisProblem::Tablespace(problem))?;
            return Ok(None);
        }
        Ok(Some(TablespaceUpdate::Store(space)))
    }

    fn alter_options(
        name: &str,
        options: &TablespaceOptions,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, AnalysisError> {
        let Some(mut space) = Self::existing(name, context)? else {
            return Ok(None);
        };
        let result = if options.reset() {
            Self::reset_options(&mut space, options.options())
        } else {
            Self::set_options(&mut space, options.options())
        };
        if let Err(problem) = result {
            context.report_analysis_problem(AnalysisProblem::Tablespace(problem))?;
            return Ok(None);
        }
        Ok(Some(TablespaceUpdate::Store(space)))
    }

    fn existing(
        name: &str,
        context: &mut impl ParseContext,
    ) -> Result<Option<Tablespace>, AnalysisError> {
        let space = context.tablespace(name).cloned();
        if space.is_none() {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::Missing(name.to_owned()),
            ))?;
        }
        Ok(space)
    }

    fn rename(
        name: &str,
        destination: &str,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, AnalysisError> {
        let Some(mut space) = Self::existing(name, context)? else {
            return Ok(None);
        };
        if let Err(problem) =
            Self::validate_new_name(destination, context.tablespace(destination).is_some())
        {
            context.report_analysis_problem(AnalysisProblem::Tablespace(problem))?;
            return Ok(None);
        }
        space.rename(destination);
        Ok(Some(TablespaceUpdate::Rename(space)))
    }

    fn reset_options(
        space: &mut Tablespace,
        options: &[SyntaxOption],
    ) -> Result<(), TablespaceProblem> {
        for option in options {
            if option.value().is_some() {
                return Err(TablespaceProblem::ResetWithValue(option.name().to_owned()));
            }
            if option.namespace().is_none() {
                space.reset_option(option.name());
            }
        }
        Ok(())
    }

    fn drop(
        name: &str,
        if_exists: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, AnalysisError> {
        let Some(space) = context.tablespace(name) else {
            if !if_exists {
                context.report_analysis_problem(AnalysisProblem::Tablespace(
                    TablespaceProblem::Missing(name.to_owned()),
                ))?;
            }
            return Ok(None);
        };
        if space.is_builtin() {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::BuiltinDrop(name.to_owned()),
            ))?;
            return Ok(None);
        }
        if !context
            .registered_dependents(&DependencyIdentity::Tablespace(space.id()))
            .is_empty()
        {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::NotEmpty(name.to_owned()),
            ))?;
            return Ok(None);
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

    pub(crate) fn setting_override(ast: &VariableSet) -> Option<SemScalarExpr> {
        let resets_tablespace = matches!(
            ast.name().as_str(),
            "default_tablespace" | "temp_tablespaces"
        ) && matches!(
            ast.kind(),
            VariableSetKind::Default | VariableSetKind::Reset
        );
        let multiple_temporary_tablespaces = ast.name() == "temp_tablespaces"
            && matches!(ast.kind(), VariableSetKind::Value)
            && ast.arguments().len() > 1;
        if resets_tablespace || multiple_temporary_tablespaces {
            Some(SemScalarExpr::Const(ScalarConstExpr::string("")))
        } else {
            None
        }
    }

    fn configured(temporary: bool, context: &impl ParseContext) -> Option<TablespaceId> {
        let setting = if temporary {
            "temp_tablespaces"
        } else {
            "default_tablespace"
        };
        let Some(SemScalarExpr::Const(value)) = context.replayed_setting(setting) else {
            return None;
        };
        context.tablespace(value.as_string()?).map(Tablespace::id)
    }

    fn creation_default(
        configured: Option<TablespaceId>,
        inherited: Option<TablespaceId>,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceId>, AnalysisError> {
        let id = inherited
            .filter(|id| *id != TablespaceId::PG_DEFAULT)
            .or(configured)
            .unwrap_or(TablespaceId::PG_DEFAULT);
        if id == TablespaceId::GLOBAL {
            context.report_analysis_problem(AnalysisProblem::Tablespace(
                TablespaceProblem::SharedOnly,
            ))?;
            return Ok(None);
        }
        Ok(Some(id))
    }

    pub(crate) fn for_creation(
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<TablespaceId>,
        partitioned: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let configured = Self::configured(temporary, context);
        let mut id = if let Some(name) = declared {
            Self::destination(name, context)?.id()
        } else {
            Self::creation_default(configured, inherited, context)?
        };
        if partitioned
            && id == Some(TablespaceId::PG_DEFAULT)
            && (declared.is_some() || configured.is_some())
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
