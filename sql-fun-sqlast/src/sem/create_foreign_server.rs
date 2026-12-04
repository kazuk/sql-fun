//! Analyze foreign server declarations and apply their completed outcomes.

use std::collections::HashSet;

use crate::{
    AstAndContextPair,
    ast::ForeignServer,
    context::ParseContext,
    sem::{AnalysisError, AnalysisProblem, SemAst},
};

/// The database-wide identity and wrapper binding of a foreign server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignServerDefinition {
    name: String,
    wrapper: String,
}

impl ForeignServerDefinition {
    /// Logical server identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Resolved database-wide wrapper identifier.
    pub fn wrapper(&self) -> &str {
        &self.wrapper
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
    Reject,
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
        let (resolution, declaration, problem) = Self::resolve(syntax, context);
        let statement = Self {
            name: syntax.name().to_owned(),
            wrapper_reference: syntax.wrapper().to_owned(),
            resolution,
            declaration,
        };
        if let Some(problem) = problem {
            context.report_analysis_problem(AnalysisProblem::InvalidForeignServer(problem))?;
        }
        Ok(statement)
    }

    fn resolve(
        syntax: &ForeignServer,
        context: &impl ParseContext,
    ) -> (
        ServerWrapperResolution,
        ForeignServerDeclaration,
        Option<String>,
    ) {
        use ForeignServerDeclaration::{Register, Reject, Skip};
        use ServerWrapperResolution::{Missing, Resolved, Skipped};

        if context.foreign_server(syntax.name()).is_some() {
            if syntax.if_not_exists() {
                return (Skipped, Skip, None);
            }
            return (
                Skipped,
                Reject,
                Some(format!(
                    "Foreign server \"{}\" already exists",
                    syntax.name()
                )),
            );
        }
        let Some(wrapper) = context.foreign_data_wrapper(syntax.wrapper()) else {
            return (
                Missing,
                Reject,
                Some(format!(
                    "Foreign-data wrapper \"{}\" does not exist",
                    syntax.wrapper()
                )),
            );
        };
        let resolution = Resolved(wrapper.name().to_owned());
        let mut options = HashSet::new();
        for option in syntax.options() {
            if !options.insert(option.name()) {
                return (
                    resolution,
                    Reject,
                    Some(format!(
                        "Foreign server option \"{}\" provided more than once",
                        option.name()
                    )),
                );
            }
        }
        (
            resolution,
            Register(ForeignServerDefinition {
                name: syntax.name().to_owned(),
                wrapper: wrapper.name().to_owned(),
            }),
            None,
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
    use std::path::Path;

    use crate::{
        ast::{Dialect, ObjectKind},
        context::{
            ExtensionInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead, ParseContext,
        },
        names::FullName,
        parse_statements::parse_statements,
        sem::{ForeignServerDeclaration, OwnershipIdentity, SemAst, ServerWrapperResolution},
        test_helpers::{
            create_cache_context,
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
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

        let mut empty = ownership_context();
        assert!(empty.foreign_data_wrapper("My Wrapper").is_none());
        server.apply(&mut empty);
        let applied = empty.freeze();
        let child = schema_layer(Path::new("server-child.sql"), &applied);
        assert_eq!(child.foreign_server("server_one"), Some(definition));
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
        let member = OwnershipIdentity::named(
            ObjectKind::FOREIGN_SERVER,
            &FullName::from_local_name("existing"),
        );
        let original = context.foreign_server("existing").unwrap().clone();
        assert_eq!(context.extension_membership_history(&member).len(), 1);

        for (sql, reference, resolution, declaration, diagnostics) in [
            (
                "CREATE SERVER existing FOREIGN DATA WRAPPER absent",
                "absent",
                ServerWrapperResolution::Skipped,
                ForeignServerDeclaration::Reject,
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
                ForeignServerDeclaration::Reject,
                1,
            ),
            (
                "CREATE SERVER rejected FOREIGN DATA WRAPPER wrapper OPTIONS (a '1', a '2')",
                "wrapper",
                ServerWrapperResolution::Resolved("wrapper".to_owned()),
                ForeignServerDeclaration::Reject,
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
            assert!(
                problems
                    .iter()
                    .all(|problem| problem.code() == "invalid_foreign_server")
            );
            context.finish_analysis(Ok(()))?;
            assert!(context.problems().is_empty());

            server.apply(&mut context);
            assert_eq!(context.foreign_server("existing"), Some(&original));
            assert_eq!(context.extension_membership_history(&member).len(), 1);
            assert!(context.foreign_server("rejected").is_none());
            let rejected = OwnershipIdentity::named(
                ObjectKind::FOREIGN_SERVER,
                &FullName::from_local_name("rejected"),
            );
            assert!(context.extension_membership_history(&rejected).is_empty());
        }

        let context = apply_ownership_sql(
            context,
            "CREATE SERVER rejected FOREIGN DATA WRAPPER wrapper",
        )?
        .into_context();
        assert_eq!(
            context.foreign_server("rejected").unwrap().wrapper(),
            "wrapper"
        );
        assert!(context.problems().is_empty());
        Ok(())
    }
}
