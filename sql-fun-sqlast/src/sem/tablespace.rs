//! PostgreSQL tablespace DDL and its catalog effects.

use crate::{
    ast::{
        CreateTablespace, Expr, Role, SyntaxOption, SyntaxValue, TablespaceAction,
        TablespaceStatement,
    },
    catalog_objects::{Tablespace, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    sem::{
        AnalysisError, AnalysisProblem, OwnerSpecification,
        create_index::{integer_setting, real_setting},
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

    fn resolve(
        ast: &TablespaceStatement,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, String>, AnalysisError> {
        let name = ast.name();
        match ast.action() {
            TablespaceAction::Create(create) => Self::create(name, create, context),
            TablespaceAction::Rename(destination) => Ok(Self::rename(name, destination, context)),
            TablespaceAction::Owner(owner) => Self::change_owner(name, owner, context),
            TablespaceAction::SetOptions(options) => {
                Ok(Self::change_options(name, options, context))
            }
            TablespaceAction::ResetOptions(options) => {
                Ok(Self::clear_options(name, options, context))
            }
            TablespaceAction::Drop(if_exists) => Ok(Self::drop(name, *if_exists, context)),
        }
    }

    fn create(
        name: &str,
        create: &CreateTablespace,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, String>, AnalysisError> {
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

    fn change_options(
        name: &str,
        options: &[SyntaxOption],
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, String> {
        let mut space = Self::existing(name, context)?;
        Self::set_options(&mut space, options)?;
        Ok(Some(TablespaceUpdate::Store(space)))
    }

    fn clear_options(
        name: &str,
        options: &[SyntaxOption],
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, String> {
        let space = Self::existing(name, context)?;
        Self::reset_options(space, options).map(Some)
    }

    fn existing(name: &str, context: &impl ParseContext) -> Result<Tablespace, String> {
        context
            .tablespace(name)
            .cloned()
            .ok_or_else(|| format!("tablespace {name:?} does not exist"))
    }

    fn change_owner(
        name: &str,
        owner: &Role,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, String>, AnalysisError> {
        let owner = OwnerSpecification::from_ast(owner, context)?;
        let mut space = match Self::existing(name, context) {
            Ok(space) => space,
            Err(problem) => return Ok(Err(problem)),
        };
        if !owner.can_apply() {
            return Ok(Ok(None));
        }
        space.set_owner(owner);
        Ok(Ok(Some(TablespaceUpdate::Store(space))))
    }

    fn rename(
        name: &str,
        destination: &str,
        context: &impl ParseContext,
    ) -> Result<Option<TablespaceUpdate>, String> {
        let mut space = Self::existing(name, context)?;
        Self::validate_new_name(destination, context.tablespace(destination).is_some())?;
        space.rename(destination);
        Ok(Some(TablespaceUpdate::Rename(space)))
    }

    fn reset_options(
        mut space: Tablespace,
        options: &[SyntaxOption],
    ) -> Result<TablespaceUpdate, String> {
        for option in options {
            if option.value().is_some() {
                return Err(format!(
                    "RESET requires a tablespace option name without a value: {:?}",
                    option.name()
                ));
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
    ) -> Result<Option<TablespaceUpdate>, String> {
        let space = match Self::existing(name, context) {
            Ok(space) => space,
            Err(_) if if_exists => return Ok(None),
            Err(problem) => return Err(problem),
        };
        if space.is_builtin() {
            return Err(format!("cannot drop builtin tablespace {name:?}"));
        }
        if !context
            .registered_dependents(&DependencyIdentity::Tablespace(space.id()))
            .is_empty()
        {
            return Err(format!("tablespace {name:?} is not empty"));
        }
        Ok(Some(TablespaceUpdate::Drop))
    }

    fn validate_new_name(name: &str, occupied: bool) -> Result<(), String> {
        if name.starts_with("pg_") {
            return Err(format!(
                "tablespace name {name:?} uses the reserved pg_ prefix"
            ));
        }
        if occupied {
            return Err(format!("tablespace {name:?} already exists"));
        }
        Ok(())
    }

    fn option_value(option: &SyntaxOption) -> Result<String, String> {
        let Some(SyntaxValue::Expression(Expr::Literal(value))) = option.value() else {
            return Err(format!(
                "invalid value for tablespace option {:?}",
                option.name()
            ));
        };
        value
            .tablespace_option_text()
            .ok_or_else(|| format!("invalid value for tablespace option {:?}", option.name()))
    }

    fn set_options(space: &mut Tablespace, options: &[SyntaxOption]) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for option in options {
            let name = option.name();
            if option.namespace().is_some() {
                return Err(format!("unrecognized tablespace option {name:?}"));
            }
            if !seen.insert(name) {
                return Err(format!("duplicate tablespace option {name:?}"));
            }
            let value = Self::option_value(option)?;
            let valid = match name.as_str() {
                "seq_page_cost" | "random_page_cost" => {
                    real_setting(&value).is_some_and(|number| (0.0..=f64::MAX).contains(&number))
                }
                "effective_io_concurrency" | "maintenance_io_concurrency" => {
                    integer_setting(&value).is_some_and(|number| (0..=1000).contains(&number))
                }
                _ => return Err(format!("unrecognized tablespace option {name:?}")),
            };
            if !valid {
                return Err(format!(
                    "invalid value {value:?} for tablespace option {name:?}"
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
        let id =
            context.resolve_creation_tablespace(declared, temporary, inherited, partitioned)?;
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
            context.report_analysis_problem(AnalysisProblem::Tablespace(format!(
                "tablespace {name:?} does not exist"
            )))?;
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
                "only shared relations can be placed in pg_global".to_owned(),
            ))?;
            reference.id = None;
        }
        Ok(reference)
    }
}
