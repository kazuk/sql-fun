//! Resolve PostgreSQL user mappings before applying catalog changes.
use crate::{
    AstAndContextPair,
    ast::{FdwOption, UserMapping, UserMappingOperation},
    context::ParseContext,
    sem::{AnalysisError, PrivilegeRole, SemAst},
};
use ::sql_fun_core::analysis_problem::{AnalysisProblem, UserMappingProblem};

/// Catalog key for a local principal on one foreign server.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct UserMappingIdentity {
    server: String,
    principal: PrivilegeRole,
}
impl UserMappingIdentity {
    /// Logical foreign server identifier.
    pub fn server(&self) -> &str {
        &self.server
    }
    /// Local role binding or PUBLIC.
    pub const fn principal(&self) -> &PrivilegeRole {
        &self.principal
    }
    pub(crate) fn display_name(&self) -> String {
        format!(
            "user mapping for {} on server {:?}",
            self.principal().display_name(),
            self.server
        )
    }
}

/// Catalog effect determined during analysis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MappingEffect {
    /// Install a new mapping.
    Create,
    /// Delete the existing mapping.
    Drop,
    /// A conditional operation made no change.
    Skip,
    /// The statement failed semantic validation.
    Reject(UserMappingProblem),
}

impl MappingEffect {
    fn validate_options(options: &[FdwOption]) -> Self {
        match FdwOption::duplicate_names(options).next() {
            Some(name) => Self::Reject(UserMappingProblem::duplicate_option(name)),
            None => Self::Create,
        }
    }

    fn resolve(
        syntax: &UserMapping,
        key: &UserMappingIdentity,
        server_resolved: bool,
        context: &impl ParseContext,
    ) -> Self {
        use MappingEffect::{Drop, Reject, Skip};
        use UserMappingOperation as Operation;
        let missing = |problem| {
            if matches!(syntax.operation(), Operation::Drop) && syntax.conditional() {
                Skip
            } else {
                Reject(problem)
            }
        };
        if let Some(name) = key.principal().missing_name() {
            return missing(UserMappingProblem::missing_role(name));
        }
        if !server_resolved {
            return missing(UserMappingProblem::missing_server(key.server()));
        }
        match (syntax.operation(), context.has_user_mapping(key)) {
            (Operation::Create(options), false) => Self::validate_options(options),
            (Operation::Drop, true) => Drop,
            (Operation::Create(_), true) if syntax.conditional() => Skip,
            (Operation::Create(_), true) => Reject(UserMappingProblem::duplicate(
                &key.principal().display_name(),
                key.server(),
            )),
            (Operation::Drop, false) => missing(UserMappingProblem::missing(
                &key.principal().display_name(),
                key.server(),
            )),
        }
    }
}

/// Completed role and server lookups and their catalog effect.
#[derive(Clone, Debug)]
pub struct UserMappingChange {
    identity: UserMappingIdentity,
    server_resolved: bool,
    effect: MappingEffect,
}
impl UserMappingChange {
    /// The referenced pair, including the role lookup outcome.
    pub const fn identity(&self) -> &UserMappingIdentity {
        &self.identity
    }
    /// Whether the server name resolved.
    pub const fn server_resolved(&self) -> bool {
        self.server_resolved
    }
    /// Recorded applicability, independent of diagnostic policy.
    pub const fn effect(&self) -> &MappingEffect {
        &self.effect
    }

    pub(super) fn analyze(
        syntax: &UserMapping,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let principal = PrivilegeRole::lookup(syntax.principal(), context);
        let server = context.foreign_server(syntax.server());
        let identity = UserMappingIdentity {
            server: server
                .map_or(syntax.server(), |definition| definition.name())
                .to_owned(),
            principal,
        };
        let server_resolved = server.is_some();
        let effect = MappingEffect::resolve(syntax, &identity, server_resolved, context);
        if let MappingEffect::Reject(problem) = &effect {
            context.report_analysis_problem(AnalysisProblem::invalid_user_mapping(problem))?;
        }
        Ok(Self {
            identity,
            server_resolved,
            effect,
        })
    }

    pub(super) fn analyze_and_apply<C: ParseContext>(
        syntax: &UserMapping,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let change = Self::analyze(syntax, &mut context)?;
        match change.effect() {
            MappingEffect::Create => context.register_user_mapping(change.identity()),
            MappingEffect::Drop => context.remove_user_mapping(change.identity()),
            MappingEffect::Skip | MappingEffect::Reject(_) => {}
        }
        Ok(AstAndContextPair::new(
            SemAst::user_mapping(change),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            BaseParseContext, ExtensionInfoRead, ForeignServerInfoRead, ParseContext,
            dependency::DependencyIdentity,
        },
        sem::{MappingEffect, PrivilegeRole, SemAst},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_creation::child,
            statements::schema_postgres,
        },
    };
    use ::sql_fun_core::analysis_problem::{AnalysisProblem, UserMappingProblem};

    #[test]
    fn duplicate_options_leave_no_user_mapping_or_server_dependency() -> testresult::TestResult {
        let context = schema_postgres(
            "
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER w;
            CREATE SERVER s FOREIGN DATA WRAPPER w;
            ALTER EXTENSION servers ADD SERVER s;
            ",
            ownership_context(),
        )?;
        let server = DependencyIdentity::foreign_server("s");
        let before = context.direct_dependents(&server);
        let (ast, context) = apply_ownership_sql(
            context,
            "CREATE USER MAPPING FOR PUBLIC SERVER s OPTIONS (user 'a', user 'b')",
        )?
        .into_parts();
        let SemAst::UserMapping(change) = ast else {
            panic!("expected mapping")
        };
        let problem = UserMappingProblem::duplicate_option("user");
        assert_eq!(change.effect(), &MappingEffect::Reject(problem.clone()));
        assert!(matches!(
            context.problems(),
            [AnalysisProblem::InvalidUserMapping(actual)] if actual == &problem
        ));
        assert!(!context.has_user_mapping(change.identity()));
        assert_eq!(context.direct_dependents(&server), before);
        let context =
            apply_ownership_sql(context, "DROP EXTENSION servers RESTRICT")?.into_context();
        assert!(!context.extension_exists("servers"));
        Ok(())
    }

    #[test]
    fn inherited_user_mapping_restrict_and_cascade() -> testresult::TestResult {
        let context = schema_postgres(
            "
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER w;
            CREATE SERVER s FOREIGN DATA WRAPPER w;
            CREATE SERVER other FOREIGN DATA WRAPPER w;
            ALTER EXTENSION servers ADD SERVER s;
            CREATE USER MAPPING FOR PUBLIC SERVER other;
            ",
            ownership_context(),
        )?;
        let (ast, context) =
            apply_ownership_sql(context, "CREATE USER MAPPING FOR alice SERVER s")?.into_parts();
        let SemAst::UserMapping(change) = ast else {
            panic!("expected mapping")
        };
        assert_eq!(change.effect(), &MappingEffect::Create);
        assert!(change.server_resolved());
        let key = change.identity();
        let PrivilegeRole::Role(role) = key.principal() else {
            panic!("expected named role")
        };
        assert_eq!(role.resolved_role().unwrap().name(), "alice");
        let parent = context.freeze();
        let server = DependencyIdentity::foreign_server("s");
        let mapping = DependencyIdentity::user_mapping(key);
        let restricted =
            apply_ownership_sql(child(parent.clone()), "DROP EXTENSION servers RESTRICT")?
                .into_context();
        assert_eq!(restricted.problems().len(), 1);
        assert!(restricted.extension_exists("servers"));
        assert!(restricted.has_user_mapping(key));
        assert_eq!(
            restricted.dependency_targets(&mapping),
            std::slice::from_ref(&server)
        );
        let removed = schema_postgres(
            "DROP EXTENSION servers CASCADE; CREATE SERVER s FOREIGN DATA WRAPPER w;",
            child(parent.clone()),
        )?;
        assert!(!removed.has_user_mapping(key));
        assert!(removed.direct_dependents(&server).is_empty());
        assert!(removed.dependency_targets(&mapping).is_empty());
        assert_eq!(
            removed
                .direct_dependents(&DependencyIdentity::foreign_server("other"))
                .len(),
            1
        );
        assert!(parent.has_user_mapping(key));
        assert!(
            parent
                .direct_dependents(&server)
                .iter()
                .any(|edge| edge.dependent() == &mapping)
        );
        let explicit = schema_postgres(
            "DROP USER MAPPING FOR alice SERVER s; DROP EXTENSION servers RESTRICT;",
            child(parent.clone()),
        )?;
        assert!(!explicit.extension_exists("servers"));
        assert!(!explicit.has_user_mapping(key));
        assert!(parent.has_user_mapping(key));
        Ok(())
    }

    #[test]
    fn user_mapping_rejection_and_symbolic_identity() -> testresult::TestResult {
        let context = schema_postgres(
            "
            CREATE EXTENSION wrappers;
            CREATE FOREIGN DATA WRAPPER w;
            ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER w;
            CREATE SERVER s FOREIGN DATA WRAPPER w;
            CREATE USER MAPPING FOR USER SERVER s;
            CREATE USER MAPPING IF NOT EXISTS FOR CURRENT_USER SERVER s;
            CREATE USER MAPPING FOR SESSION_USER SERVER s;
            CREATE USER MAPPING FOR PUBLIC SERVER s;
            ",
            ownership_context(),
        )?;
        let server = DependencyIdentity::foreign_server("s");
        assert_eq!(context.direct_dependents(&server).len(), 3);
        let (ast, context) =
            apply_ownership_sql(context, "CREATE USER MAPPING FOR missing_role SERVER s")?
                .into_parts();
        let SemAst::UserMapping(change) = ast else {
            panic!("expected mapping")
        };
        assert!(change.server_resolved());
        let problem = UserMappingProblem::missing_role("missing_role");
        assert_eq!(change.effect(), &MappingEffect::Reject(problem.clone()));
        assert!(
            matches!(context.problems().last(), Some(AnalysisProblem::InvalidUserMapping(actual)) if actual == &problem)
        );
        assert!(!context.has_user_mapping(change.identity()));
        assert_eq!(context.direct_dependents(&server).len(), 3);
        let (ast, context) =
            apply_ownership_sql(context, "DROP USER MAPPING FOR CURRENT_USER SERVER s")?
                .into_parts();
        let SemAst::UserMapping(drop) = ast else {
            panic!("expected mapping")
        };
        assert_eq!(drop.effect(), &MappingEffect::Drop);
        assert_eq!(context.direct_dependents(&server).len(), 2);
        let context =
            apply_ownership_sql(context, "DROP EXTENSION wrappers CASCADE")?.into_context();
        assert!(context.foreign_server("s").is_none());
        assert!(context.direct_dependents(&server).is_empty());
        Ok(())
    }
}
