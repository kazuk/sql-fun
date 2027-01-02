//! Resolve PostgreSQL user mappings before applying catalog changes.
use crate::{
    AstAndContextPair,
    ast::{FdwOption, UserMapping, UserMappingOperation},
    context::{ForeignServerId, ParseContext},
    sem::{AnalysisError, PrivilegeRole, SemAst},
};
use ::sql_fun_core::analysis_problem::{AnalysisProblem, UserMappingProblem};

/// Catalog key for a local principal on one foreign server.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct UserMappingIdentity {
    server: ForeignServerId,
    principal: PrivilegeRole,
}
impl UserMappingIdentity {
    /// Server creation to which this mapping belongs.
    pub const fn server(&self) -> ForeignServerId {
        self.server
    }
    /// Local role binding or PUBLIC.
    pub const fn principal(&self) -> &PrivilegeRole {
        &self.principal
    }
    pub(crate) fn display_name(&self, context: &impl ParseContext) -> Option<String> {
        Some(format!(
            "user mapping for {} on server {:?}",
            self.principal().display_name(),
            context.foreign_server_by_id(self.server())?.name()
        ))
    }
}

/// Lookup results when one or both mapping references failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedMapping<S> {
    principal: PrivilegeRole,
    server: S,
}

impl<S> UnresolvedMapping<S> {
    /// Role lookup outcome, including a missing role name.
    pub const fn principal(&self) -> &PrivilegeRole {
        &self.principal
    }
    /// Resolved creation ID or the missing server name, according to the target variant.
    pub const fn server(&self) -> &S {
        &self.server
    }
}

/// Resolution of the two references in a user mapping statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MappingTarget {
    /// Both references resolved.
    Resolved(UserMappingIdentity),
    /// The role was missing on a known server.
    MissingRole(UnresolvedMapping<ForeignServerId>),
    /// The server was missing. Keep the role lookup outcome as well.
    MissingServer(UnresolvedMapping<String>),
}

impl MappingTarget {
    fn lookup(syntax: &UserMapping, context: &impl ParseContext) -> Self {
        let principal = PrivilegeRole::lookup(syntax.principal(), context);
        let Some(server) = context.foreign_server(syntax.server()) else {
            return Self::MissingServer(UnresolvedMapping {
                principal,
                server: syntax.server().to_owned(),
            });
        };
        if principal.missing_name().is_some() {
            return Self::MissingRole(UnresolvedMapping {
                principal,
                server: server.id(),
            });
        }
        Self::Resolved(UserMappingIdentity {
            server: server.id(),
            principal,
        })
    }

    const fn principal(&self) -> &PrivilegeRole {
        match self {
            Self::Resolved(key) => key.principal(),
            Self::MissingRole(target) => target.principal(),
            Self::MissingServer(target) => target.principal(),
        }
    }

    const fn identity(&self) -> Option<&UserMappingIdentity> {
        match self {
            Self::Resolved(key) => Some(key),
            Self::MissingRole(..) | Self::MissingServer(..) => None,
        }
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

    fn resolve(syntax: &UserMapping, target: &MappingTarget, context: &impl ParseContext) -> Self {
        use self::{
            MappingEffect::{Drop, Reject, Skip},
            UserMappingOperation as Operation,
        };
        let missing = |problem| {
            if matches!(syntax.operation(), Operation::Drop) && syntax.conditional() {
                Skip
            } else {
                Reject(problem)
            }
        };
        if let Some(name) = target.principal().missing_name() {
            return missing(UserMappingProblem::missing_role(name));
        }
        let Some(key) = target.identity() else {
            return missing(UserMappingProblem::missing_server(syntax.server()));
        };
        match (syntax.operation(), context.has_user_mapping(key)) {
            (Operation::Create(options), false) => Self::validate_options(options),
            (Operation::Drop, true) => Drop,
            (Operation::Create(_), true) if syntax.conditional() => Skip,
            (Operation::Create(_), true) => Reject(UserMappingProblem::duplicate(
                &key.principal().display_name(),
                syntax.server(),
            )),
            (Operation::Drop, false) => missing(UserMappingProblem::missing(
                &key.principal().display_name(),
                syntax.server(),
            )),
        }
    }
}

/// Completed role and server lookups and their catalog effect.
#[derive(Clone, Debug)]
pub struct UserMappingChange {
    target: MappingTarget,
    effect: MappingEffect,
}
impl UserMappingChange {
    /// Completed reference lookups, including unresolved names.
    pub const fn target(&self) -> &MappingTarget {
        &self.target
    }
    /// A catalog key exists only when both references resolved.
    pub const fn identity(&self) -> Option<&UserMappingIdentity> {
        self.target.identity()
    }
    /// Whether the server name resolved.
    pub const fn server_resolved(&self) -> bool {
        !matches!(self.target, MappingTarget::MissingServer(..))
    }
    /// Recorded applicability, independent of diagnostic policy.
    pub const fn effect(&self) -> &MappingEffect {
        &self.effect
    }

    pub(super) fn analyze(
        syntax: &UserMapping,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let target = MappingTarget::lookup(syntax, context);
        let effect = MappingEffect::resolve(syntax, &target, context);
        if let MappingEffect::Reject(problem) = &effect {
            context.report_analysis_problem(AnalysisProblem::invalid_user_mapping(problem))?;
        }
        Ok(Self { target, effect })
    }

    pub(super) fn analyze_and_apply<C: ParseContext>(
        syntax: &UserMapping,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let change = Self::analyze(syntax, &mut context)?;
        if let Some(key) = change.identity() {
            match change.effect() {
                MappingEffect::Create => context.register_user_mapping(key),
                MappingEffect::Drop => context.remove_user_mapping(key),
                MappingEffect::Skip | MappingEffect::Reject(_) => {}
            }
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
        context::{ParseContext, dependency::DependencyIdentity},
        sem::{MappingEffect, MappingTarget, PrivilegeRole, SemAst},
        test_helpers::{
            apply_ownership_sql, ownership_context, schema_creation_child as child, schema_postgres,
        },
    };
    use ::sql_fun_core::analysis_problem::{AnalysisProblem, UserMappingProblem};

    #[test]
    fn missing_server_retains_the_reference_without_a_catalog_key() -> testresult::TestResult {
        let (ast, context) = apply_ownership_sql(
            ownership_context(),
            "DROP USER MAPPING IF EXISTS FOR PUBLIC SERVER absent",
        )?
        .into_parts();
        let SemAst::UserMapping(skipped) = ast else {
            panic!("expected mapping")
        };
        assert!(context.problems().is_empty());
        assert_eq!(skipped.effect(), &MappingEffect::Skip);
        let MappingTarget::MissingServer(target) = skipped.target() else {
            panic!("expected missing server")
        };
        assert_eq!(target.principal(), &PrivilegeRole::Public);
        assert_eq!(target.server(), "absent");
        assert!(skipped.identity().is_none());

        let (ast, context) =
            apply_ownership_sql(context, "CREATE USER MAPPING FOR PUBLIC SERVER absent")?
                .into_parts();
        let SemAst::UserMapping(rejected) = ast else {
            panic!("expected mapping")
        };
        let problem = UserMappingProblem::missing_server("absent");
        assert_eq!(rejected.target(), skipped.target());
        assert_eq!(rejected.effect(), &MappingEffect::Reject(problem.clone()));
        assert!(
            matches!(context.problems(), [AnalysisProblem::InvalidUserMapping(actual)] if actual == &problem)
        );
        Ok(())
    }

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
        let server = DependencyIdentity::foreign_server(
            context.as_catalog().foreign_server("s").unwrap().id(),
        );
        let before = context.as_catalog().direct_dependents(&server);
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
        assert!(
            !context
                .as_catalog()
                .has_user_mapping(change.identity().unwrap())
        );
        assert_eq!(context.as_catalog().direct_dependents(&server), before);
        let context =
            apply_ownership_sql(context, "DROP EXTENSION servers RESTRICT")?.into_context();
        assert!(!context.as_catalog().extension_exists("servers"));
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
        let key = change.identity().unwrap();
        let PrivilegeRole::Role(role) = key.principal() else {
            panic!("expected named role")
        };
        assert_eq!(role.resolved_role().unwrap().name(), "alice");
        let parent = context.freeze();
        let server =
            DependencyIdentity::foreign_server(parent.catalog().foreign_server("s").unwrap().id());
        let mapping = DependencyIdentity::user_mapping(key);
        let restricted =
            apply_ownership_sql(child(parent.clone()), "DROP EXTENSION servers RESTRICT")?
                .into_context();
        assert_eq!(restricted.problems().len(), 1);
        assert!(restricted.as_catalog().extension_exists("servers"));
        assert!(restricted.as_catalog().has_user_mapping(key));
        assert_eq!(
            restricted.as_catalog().dependency_targets(&mapping),
            std::slice::from_ref(&server)
        );
        let removed = schema_postgres(
            "DROP EXTENSION servers CASCADE; CREATE SERVER s FOREIGN DATA WRAPPER w;",
            child(parent.clone()),
        )?;
        assert!(!removed.as_catalog().has_user_mapping(key));
        assert!(removed.as_catalog().direct_dependents(&server).is_empty());
        assert!(removed.as_catalog().dependency_targets(&mapping).is_empty());
        assert_eq!(
            removed
                .as_catalog()
                .direct_dependents(&DependencyIdentity::foreign_server(
                    removed.as_catalog().foreign_server("other").unwrap().id()
                ))
                .len(),
            1
        );
        assert!(parent.catalog().has_user_mapping(key));
        assert!(
            parent
                .catalog()
                .direct_dependents(&server)
                .iter()
                .any(|edge| edge.dependent() == &mapping)
        );
        let (ast, recreated) =
            apply_ownership_sql(removed, "CREATE USER MAPPING FOR alice SERVER s")?.into_parts();
        let SemAst::UserMapping(replacement) = ast else {
            panic!("expected mapping")
        };
        assert_eq!(replacement.effect(), &MappingEffect::Create);
        assert_ne!(replacement.identity().unwrap(), key);
        assert!(!recreated.as_catalog().has_user_mapping(key));
        assert!(
            recreated
                .as_catalog()
                .has_user_mapping(replacement.identity().unwrap())
        );
        assert_eq!(
            replacement.identity().unwrap().server(),
            recreated.as_catalog().foreign_server("s").unwrap().id()
        );
        let explicit = schema_postgres(
            "DROP USER MAPPING FOR alice SERVER s; DROP EXTENSION servers RESTRICT;",
            child(parent.clone()),
        )?;
        assert!(!explicit.as_catalog().extension_exists("servers"));
        assert!(!explicit.as_catalog().has_user_mapping(key));
        assert!(parent.catalog().has_user_mapping(key));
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
        let server = DependencyIdentity::foreign_server(
            context.as_catalog().foreign_server("s").unwrap().id(),
        );
        assert_eq!(context.as_catalog().direct_dependents(&server).len(), 3);
        let (ast, context) =
            apply_ownership_sql(context, "CREATE USER MAPPING FOR missing_role SERVER s")?
                .into_parts();
        let SemAst::UserMapping(change) = ast else {
            panic!("expected mapping")
        };
        assert!(change.server_resolved());
        let MappingTarget::MissingRole(target) = change.target() else {
            panic!("expected missing role")
        };
        assert_eq!(
            *target.server(),
            context.as_catalog().foreign_server("s").unwrap().id()
        );
        assert_eq!(target.principal().missing_name(), Some("missing_role"));
        let problem = UserMappingProblem::missing_role("missing_role");
        assert_eq!(change.effect(), &MappingEffect::Reject(problem.clone()));
        assert!(
            matches!(context.problems().last(), Some(AnalysisProblem::InvalidUserMapping(actual)) if actual == &problem)
        );
        assert!(change.identity().is_none());
        assert_eq!(context.as_catalog().direct_dependents(&server).len(), 3);
        let (ast, context) =
            apply_ownership_sql(context, "DROP USER MAPPING FOR CURRENT_USER SERVER s")?
                .into_parts();
        let SemAst::UserMapping(drop) = ast else {
            panic!("expected mapping")
        };
        assert_eq!(drop.effect(), &MappingEffect::Drop);
        assert_eq!(context.as_catalog().direct_dependents(&server).len(), 2);
        let context =
            apply_ownership_sql(context, "DROP EXTENSION wrappers CASCADE")?.into_context();
        assert!(context.as_catalog().foreign_server("s").is_none());
        assert!(context.as_catalog().direct_dependents(&server).is_empty());
        Ok(())
    }
}
