//! Analyze foreign server declarations and apply their completed outcomes.

use ::sql_fun_core::analysis_problem::{ForeignServerFailure, ForeignServerProblem};

use crate::{
    AstAndContextPair,
    ast::{FdwOption, ForeignServer},
    context::{ForeignDataWrapperId, ParseContext},
    sem::{AnalysisError, AnalysisProblem, SemAst},
};

/// The database-wide name and resolved wrapper binding of a foreign server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignServerDefinition {
    name: String,
    wrapper_id: ForeignDataWrapperId,
}

impl ForeignServerDefinition {
    /// Logical server identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) const fn wrapper_id(&self) -> ForeignDataWrapperId {
        self.wrapper_id
    }
}

/// The completed lookup for the written wrapper reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerWrapperResolution {
    /// The wrapper resolved to this database-wide identifier.
    Resolved(String),
    /// The named wrapper was absent.
    Missing,
    /// An existing server took precedence over the wrapper lookup.
    Skipped,
}

/// The catalog effect determined during analysis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForeignServerDeclaration {
    /// Register the completed definition.
    Register(ForeignServerDefinition),
    /// The declaration failed offline validation.
    Reject(ForeignServerFailure),
    /// An existing server was preserved by IF NOT EXISTS.
    Skip,
}

/// An analyzed PostgreSQL foreign server declaration.
#[derive(Clone, Debug)]
pub struct CreateForeignServer {
    name: String,
    wrapper_reference: String,
    resolution: ServerWrapperResolution,
    declaration: ForeignServerDeclaration,
}

impl CreateForeignServer {
    /// Logical server identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Wrapper identifier specified by the declaration.
    pub fn wrapper_reference(&self) -> &str {
        &self.wrapper_reference
    }

    /// Completed wrapper lookup result.
    pub const fn resolution(&self) -> &ServerWrapperResolution {
        &self.resolution
    }

    /// Determined catalog effect.
    pub const fn declaration(&self) -> &ForeignServerDeclaration {
        &self.declaration
    }

    pub(crate) fn analyze(
        syntax: &ForeignServer,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let (resolution, declaration) = Self::resolve(syntax, context);
        if let ForeignServerDeclaration::Reject(failure) = &declaration {
            let problem = ForeignServerProblem::new(syntax.name(), failure);
            context.report_analysis_problem(AnalysisProblem::invalid_foreign_server(&problem))?;
        }
        Ok(Self {
            name: syntax.name().to_owned(),
            wrapper_reference: syntax.wrapper().to_owned(),
            resolution,
            declaration,
        })
    }

    fn resolve(
        syntax: &ForeignServer,
        context: &impl ParseContext,
    ) -> (ServerWrapperResolution, ForeignServerDeclaration) {
        use self::{
            ForeignServerDeclaration::{Register, Reject, Skip},
            ForeignServerFailure::{DuplicateOption, DuplicateServer, MissingWrapper},
            ServerWrapperResolution::{Missing, Resolved, Skipped},
        };

        if context.foreign_server(syntax.name()).is_some() {
            if syntax.if_not_exists() {
                return (Skipped, Skip);
            }
            return (Skipped, Reject(DuplicateServer));
        }
        let Some(wrapper_id) = context.foreign_data_wrapper_id(syntax.wrapper()) else {
            return (Missing, Reject(MissingWrapper(syntax.wrapper().to_owned())));
        };
        let resolution = Resolved(syntax.wrapper().to_owned());
        if let Some(name) = FdwOption::duplicate_names(syntax.options()).next() {
            return (resolution, Reject(DuplicateOption(name.to_owned())));
        }
        (
            resolution,
            Register(ForeignServerDefinition {
                name: syntax.name().to_owned(),
                wrapper_id,
            }),
        )
    }

    fn apply(&self, context: &mut impl ParseContext) {
        if let ForeignServerDeclaration::Register(definition) = self.declaration() {
            context.register_foreign_server(definition);
        }
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &ForeignServer,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        statement.apply(&mut context);
        Ok(AstAndContextPair::new(
            SemAst::create_foreign_server(statement),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use ::sql_fun_core::analysis_problem::{AnalysisProblem, ForeignServerFailure};
    use std::path::Path;

    use crate::{
        ast::{Dialect, ObjectKind},
        context::{
            ExtensionInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead,
            OwnershipInfoRead, ParseContext,
        },
        names::FullName,
        parse_statements::parse_statements,
        sem::{ForeignServerDeclaration, OwnershipIdentity, SemAst, ServerWrapperResolution},
        test_helpers::{
            apply_ownership_sql, create_cache_context, ownership_context, schema_layer,
        },
    };

    #[test]
    fn applies_completed_binding_without_looking_up_wrapper_again() -> testresult::TestResult {
        let base = apply_ownership_sql(
            ownership_context(),
            r#"CREATE FOREIGN DATA WRAPPER "My Wrapper""#,
        )?
        .into_context()
        .freeze();
        let mut layer = schema_layer(Path::new("server.sql"), &base);
        let statement = parse_statements(
            r#"CREATE SERVER server_one FOREIGN DATA WRAPPER "My Wrapper""#,
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let ast = SemAst::from_ast_node(statement.node(), &mut layer, &mut create_cache_context())?;
        let SemAst::CreateForeignServer(server) = ast else {
            panic!("expected foreign server declaration");
        };
        let ForeignServerDeclaration::Register(definition) = server.declaration() else {
            panic!("expected registration");
        };
        assert_eq!(server.wrapper_reference(), "My Wrapper");
        assert_eq!(
            server.resolution(),
            &ServerWrapperResolution::Resolved("My Wrapper".to_owned())
        );

        assert_eq!(
            Some(definition.wrapper_id()),
            base.foreign_data_wrapper_id("My Wrapper")
        );
        let mut empty = ownership_context();
        assert!(empty.foreign_data_wrapper("My Wrapper").is_none());
        server.apply(&mut empty);
        let applied = empty.freeze();
        let child = schema_layer(Path::new("server-child.sql"), &applied);
        let inherited = child.foreign_server("server_one").unwrap();
        assert_eq!(inherited.definition().name(), definition.name());
        assert_eq!(inherited.definition().wrapper_id(), definition.wrapper_id());
        assert!(
            child
                .foreign_data_wrapper_by_id(inherited.definition().wrapper_id())
                .is_none()
        );
        assert_eq!(
            base.foreign_data_wrapper_by_id(definition.wrapper_id())
                .unwrap()
                .name(),
            "My Wrapper"
        );
        let mut independent = ownership_context();
        server.apply(&mut independent);
        let registered = independent.foreign_server("server_one").unwrap();
        assert_ne!(inherited.id(), registered.id());
        assert_eq!(registered.definition().name(), definition.name());
        assert_eq!(
            registered.definition().wrapper_id(),
            definition.wrapper_id()
        );
        Ok(())
    }

    #[test]
    fn registers_server_for_ownership_and_privilege_analysis() -> testresult::TestResult {
        let mut context =
            apply_ownership_sql(ownership_context(), "CREATE FOREIGN DATA WRAPPER wrapper")?
                .into_context();
        for sql in [
            "CREATE SERVER server_one FOREIGN DATA WRAPPER wrapper",
            "ALTER SERVER server_one OWNER TO alice",
            "GRANT USAGE ON FOREIGN SERVER server_one TO PUBLIC",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        let definitions = context.ownership_definitions(
            ObjectKind::FOREIGN_SERVER,
            &FullName::from_local_name("server_one"),
        );
        let definition = &definitions[0];
        assert_eq!(
            definition.owner().unwrap().resolved_role().unwrap().name(),
            "alice"
        );
        assert_eq!(
            definition.privilege_declarations()[0].privileges()[0].name(),
            "usage"
        );
        Ok(())
    }

    #[test]
    fn rejected_and_skipped_declarations_preserve_catalog_and_history() -> testresult::TestResult {
        let mut context = ownership_context();
        context.enter_extension_script("server_probe", Some("public"));
        context =
            apply_ownership_sql(context, "CREATE FOREIGN DATA WRAPPER wrapper")?.into_context();
        context = apply_ownership_sql(
            context,
            "CREATE SERVER existing FOREIGN DATA WRAPPER wrapper",
        )?
        .into_context();
        let member =
            OwnershipIdentity::foreign_server(context.foreign_server("existing").unwrap().id());
        let original = context.foreign_server("existing").unwrap().clone();
        assert_eq!(context.extension_membership_history(&member).len(), 1);

        for (sql, reference, resolution, declaration, diagnostics) in [
            (
                "CREATE SERVER existing FOREIGN DATA WRAPPER absent",
                "absent",
                ServerWrapperResolution::Skipped,
                ForeignServerDeclaration::Reject(ForeignServerFailure::DuplicateServer),
                1,
            ),
            (
                "CREATE SERVER IF NOT EXISTS existing FOREIGN DATA WRAPPER absent OPTIONS (a '1', a '2')",
                "absent",
                ServerWrapperResolution::Skipped,
                ForeignServerDeclaration::Skip,
                0,
            ),
            (
                "CREATE SERVER rejected FOREIGN DATA WRAPPER absent",
                "absent",
                ServerWrapperResolution::Missing,
                ForeignServerDeclaration::Reject(ForeignServerFailure::MissingWrapper(
                    "absent".to_owned(),
                )),
                1,
            ),
            (
                "CREATE SERVER rejected FOREIGN DATA WRAPPER wrapper OPTIONS (a '1', a '2')",
                "wrapper",
                ServerWrapperResolution::Resolved("wrapper".to_owned()),
                ForeignServerDeclaration::Reject(ForeignServerFailure::DuplicateOption(
                    "a".to_owned(),
                )),
                1,
            ),
        ] {
            let statement = parse_statements(sql, Dialect::postgres()).next().unwrap()?;
            context.begin_parameter_type_analysis();
            let ast =
                SemAst::from_ast_node(statement.node(), &mut context, &mut create_cache_context())?;
            let SemAst::CreateForeignServer(server) = ast else {
                panic!("expected foreign server declaration");
            };
            assert_eq!(server.wrapper_reference(), reference);
            assert_eq!(server.resolution(), &resolution);
            assert_eq!(server.declaration(), &declaration);
            let problems = context.analysis_state_mut().take_problems();
            assert_eq!(problems.len(), diagnostics);
            if let ForeignServerDeclaration::Reject(failure) = &declaration {
                let [AnalysisProblem::InvalidForeignServer(problem)] = problems.as_slice() else {
                    panic!("expected a structured foreign server problem");
                };
                assert_eq!(problem.server(), server.name());
                assert_eq!(problem.failure(), failure);
            }
            context.finish_analysis(Ok(()))?;
            assert!(context.problems().is_empty());

            server.apply(&mut context);
            assert_eq!(context.foreign_server("existing"), Some(&original));
            assert_eq!(context.extension_membership_history(&member).len(), 1);
            assert!(context.foreign_server("rejected").is_none());
            assert!(
                context
                    .ownership_definitions(
                        ObjectKind::FOREIGN_SERVER,
                        &FullName::from_local_name("rejected"),
                    )
                    .is_empty()
            );
        }

        let context = apply_ownership_sql(
            context,
            "CREATE SERVER rejected FOREIGN DATA WRAPPER wrapper",
        )?
        .into_context();
        let created = context.foreign_server("rejected").unwrap();
        assert_eq!(
            context
                .foreign_data_wrapper_by_id(created.definition().wrapper_id())
                .unwrap()
                .name(),
            "wrapper"
        );
        let member = OwnershipIdentity::foreign_server(created.id());
        assert_eq!(context.extension_membership_history(&member).len(), 1);
        assert!(context.problems().is_empty());
        Ok(())
    }
}
