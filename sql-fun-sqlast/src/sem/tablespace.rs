//! PostgreSQL tablespace DDL and its catalog effects.

use crate::{
    ast::{Expr, Literal, SyntaxOption, SyntaxValue, TablespaceAction, TablespaceStatement},
    catalog_objects::Tablespace,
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

    pub(crate) fn update(&self) -> Option<&TablespaceUpdate> {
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
            name: ast.name.clone(),
            update,
        })
    }

    fn resolve(
        ast: &TablespaceStatement,
        context: &mut impl ParseContext,
    ) -> Result<Result<Option<TablespaceUpdate>, String>, AnalysisError> {
        let name = &ast.name;
        let current = context.tablespace(name).cloned();
        if let TablespaceAction::Create {
            owner,
            location,
            options,
        } = &ast.action
        {
            if let Err(problem) = Self::validate_new_name(name, current.is_some()) {
                return Ok(Err(problem));
            }
            let owner = match owner {
                Some(owner) => OwnerSpecification::from_ast(owner, context)?,
                None => OwnerSpecification::current_user(),
            };
            if !owner.can_apply() {
                return Ok(Ok(None));
            }
            let mut space = Tablespace::new(name, owner, location);
            return Ok(Self::set_options(&mut space, options)
                .map(|()| Some(TablespaceUpdate::Store(space))));
        }
        let Some(mut space) = current else {
            if matches!(ast.action, TablespaceAction::Drop { if_exists: true }) {
                return Ok(Ok(None));
            }
            return Ok(Err(format!("tablespace {name:?} does not exist")));
        };
        let update = match &ast.action {
            TablespaceAction::Create { .. } => unreachable!("creation handled before lookup"),
            TablespaceAction::Rename(new_name) => {
                let occupied = context.tablespace(new_name).is_some();
                if let Err(problem) = Self::validate_new_name(new_name, occupied) {
                    return Ok(Err(problem));
                }
                space.rename(new_name);
                TablespaceUpdate::Rename(space)
            }
            TablespaceAction::Owner(owner) => {
                let owner = OwnerSpecification::from_ast(owner, context)?;
                if !owner.can_apply() {
                    return Ok(Ok(None));
                }
                space.set_owner(owner);
                TablespaceUpdate::Store(space)
            }
            TablespaceAction::SetOptions(options) => {
                if let Err(problem) = Self::set_options(&mut space, options) {
                    return Ok(Err(problem));
                }
                TablespaceUpdate::Store(space)
            }
            TablespaceAction::ResetOptions(options) => {
                for option in options {
                    if option.value().is_some() {
                        return Ok(Err(format!(
                            "RESET requires a tablespace option name without a value: {:?}",
                            option.name()
                        )));
                    }
                    if option.namespace().is_some() {
                        return Ok(Err(format!(
                            "unrecognized tablespace option {:?}",
                            option.name()
                        )));
                    }
                    space.reset_option(option.name());
                }
                TablespaceUpdate::Store(space)
            }
            TablespaceAction::Drop { .. } => {
                if space.is_builtin() {
                    return Ok(Err(format!("cannot drop builtin tablespace {name:?}")));
                }
                if !context
                    .registered_dependents(&DependencyIdentity::Tablespace(space.id()))
                    .is_empty()
                {
                    return Ok(Err(format!("tablespace {name:?} is not empty")));
                }
                TablespaceUpdate::Drop
            }
        };
        Ok(Ok(Some(update)))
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
            let value = match option.value() {
                Some(SyntaxValue::Expression(Expr::Literal(Literal::Integer(value)))) => {
                    value.to_string()
                }
                Some(SyntaxValue::Expression(Expr::Literal(
                    Literal::Numeric(value) | Literal::String(value),
                ))) => value.clone(),
                _ => return Err(format!("invalid value for tablespace option {name:?}")),
            };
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
