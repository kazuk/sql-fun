//! Resolve direct extension drops and plan their registered catalog effects.

use std::collections::HashSet;

use crate::{
    ast,
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalPlan, DependencyRemovalSource,
        },
    },
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, DropDependencyBehavior, SemAst,
        SourcePathWithSpan,
    },
};

/// A PostgreSQL DROP EXTENSION statement with its validated catalog effects.
#[derive(Clone, Debug)]
pub struct DropExtension {
    names: Vec<String>,
    if_exists: bool,
    behavior: DropDependencyBehavior,
    source: Option<SourcePathWithSpan>,
    removals: Option<DependencyRemovalPlan>,
}

impl DropExtension {
    /// Extension names in statement order, including repeated names.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether an absent target is skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }

    /// The requested dependency behavior, including the PostgreSQL default.
    pub const fn behavior(&self) -> DropDependencyBehavior {
        self.behavior
    }

    /// Whether all targets and registered removals passed analysis.
    pub const fn is_applicable(&self) -> bool {
        self.removals.is_some()
    }

    /// Location of the initiating statement.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropExtension,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_extension(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::drop_extension(statement),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropExtension,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            names: ast.names().clone(),
            if_exists: ast.if_exists(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        };
        let Some(roots) = statement.resolve_roots(context)? else {
            return Ok(statement);
        };
        statement.removals = statement.plan(roots, statement.behavior.is_cascade(), context)?;
        Ok(statement)
    }

    fn resolve_roots(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<Option<Vec<DependencyRegistration>>, AnalysisError> {
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        let mut applicable = true;
        for name in &self.names {
            if !seen.insert(name) {
                continue;
            }
            if context.extension_exists(name) {
                roots.push(DependencyRegistration::extension_removal(
                    name,
                    DependencyKind::Normal,
                ));
            } else if !self.if_exists {
                applicable = false;
                context.report_analysis_problem(AnalysisProblem::extension_not_found(name))?;
            }
        }
        if applicable {
            Ok(Some(roots))
        } else {
            Ok(None)
        }
    }

    fn plan(
        &self,
        roots: Vec<DependencyRegistration>,
        cascade: bool,
        context: &mut impl ParseContext,
    ) -> Result<Option<DependencyRemovalPlan>, AnalysisError> {
        let removals = match DependencyDropAnalysis::default()
            .resolve_registered_roots(context, roots, cascade)?
        {
            Ok(removals) => removals,
            Err(blocker) => {
                let name = diagnostic_name(&blocker, context);
                context
                    .report_analysis_problem(AnalysisProblem::drop_extension_dependency(name))?;
                return Ok(None);
            }
        };
        let source = DependencyRemovalSource::from_extension_drop(self);
        if let Some(blocker) = removals.blocking_removal(context, source)? {
            let name = diagnostic_name(blocker, context);
            context.report_analysis_problem(
                AnalysisProblem::drop_extension_unsupported_removal(name),
            )?;
            return Ok(None);
        }
        Ok(Some(removals))
    }
}

fn diagnostic_name(identity: &DependencyIdentity, context: &impl ParseContext) -> String {
    match identity.diagnostic_name(context) {
        Some(name) => name.to_string(),
        None => "a registered dependent object".to_owned(),
    }
}

#[cfg(test)]
mod catalog_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use crate::{
        ast::{Dialect, ObjectKind, StatementNode},
        context::{
            BaseParseContext, ExtensionInfoRead, ParseContext, SchemaFileContext, TypeInfoRead,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
                DependencyRemovalSource,
            },
        },
        names::FullName,
        sem::{AnalysisError, DropExtension, OwnershipIdentity, TypeReference},
        test_helpers::{
            public_analysis,
            schema_creation::{apply, child, postgres},
        },
    };

    #[test]
    fn restrict_removes_required_extensions_together_in_child_catalog() -> testresult::TestResult {
        let mut parent = postgres(
            r#"CREATE EXTENSION "Base.Ext" WITH SCHEMA public;
               CREATE EXTENSION consumer;
               CREATE DOMAIN public.payload AS integer;
               ALTER EXTENSION "Base.Ext" ADD DOMAIN public.payload;"#,
        )?;
        parent.register_extension_requirements("consumer", &["Base.Ext".to_owned()]);
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "payload");
        let member = OwnershipIdentity::named(ObjectKind::DOMAIN, &name);
        let id = parent.type_id_impl(&name).unwrap();
        let identities = [
            DependencyIdentity::Extension("Base.Ext".to_owned()),
            DependencyIdentity::Extension("consumer".to_owned()),
            DependencyIdentity::named_type(TypeReference::bound(id, false)),
        ];

        let rejected = apply(
            child(parent.clone()),
            r#"DROP EXTENSION "Base.Ext", missing"#,
        )?;
        assert_eq!(rejected.problems()[0].code(), "extension_not_found");
        assert!(rejected.extension_exists("Base.Ext"));
        assert!(rejected.extension_exists("consumer"));
        assert_eq!(rejected.extension_membership(&member), Some("Base.Ext"));

        let removed = apply(
            child(parent.clone()),
            r#"DROP EXTENSION IF EXISTS missing, "Base.Ext", consumer, "Base.Ext" RESTRICT"#,
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("Base.Ext"));
        assert!(!removed.extension_exists("consumer"));
        assert!(removed.extension_schema("Base.Ext").is_none());
        assert!(removed.type_id_impl(&name).is_none());
        assert!(removed.extension_membership(&member).is_none());
        for identity in &identities {
            assert!(removed.registered_dependents(identity).is_empty());
            assert!(removed.dependency_targets(identity).is_empty());
        }

        let recreated = apply(
            removed,
            r#"CREATE EXTENSION "Base.Ext";
               CREATE DOMAIN public.payload AS integer;
               DROP EXTENSION "Base.Ext";"#,
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert!(recreated.type_id_impl(&name).is_some());
        assert!(parent.extension_exists("Base.Ext"));
        assert!(parent.extension_exists("consumer"));
        assert_eq!(parent.type_id_impl(&name), Some(id));
        assert_eq!(parent.extension_membership(&member), Some("Base.Ext"));
        assert!(!parent.registered_dependents(&identities[0]).is_empty());
        Ok(())
    }

    #[test]
    fn rejects_entire_plan_even_if_diagnostic_delivery_is_suppressed() -> testresult::TestResult {
        #[derive(Debug)]
        struct RemovalProbe {
            supported: bool,
            calls: Arc<AtomicUsize>,
        }

        impl CatalogDependent for RemovalProbe {
            fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
                self.supported
            }

            fn remove(
                &self,
                _context: &mut SchemaFileContext,
                _source: DependencyRemovalSource<'_>,
            ) -> Result<(), AnalysisError> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        }

        let mut context = postgres("CREATE EXTENSION first; CREATE EXTENSION second;")?;
        let calls = Arc::new(AtomicUsize::new(0));
        for (extension, supported) in [("first", true), ("second", false)] {
            context.register_dependency(
                DependencyIdentity::Extension(extension.to_owned()),
                DependencyRegistration::new(
                    DependencyIdentity::Relation(FullName::with_schema("public", extension)),
                    DependencyKind::Normal,
                    Arc::new(RemovalProbe {
                        supported,
                        calls: calls.clone(),
                    }),
                ),
            );
        }
        let parent = context.freeze();
        let mut context = child(parent.clone());
        let statement =
            public_analysis::statement("DROP EXTENSION first, second CASCADE", Dialect::postgres());
        let StatementNode::DropExtension(ast) = statement.node() else {
            panic!("expected DROP EXTENSION");
        };
        context.begin_parameter_type_analysis();
        let drop = DropExtension::analyze(ast, &mut context)?;
        let diagnostics = context.analysis_state_mut().take_problems();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code(), "drop_extension_unsupported_removal");
        context.finish_analysis(Ok(()))?;
        assert!(!drop.is_applicable());
        let context = context.apply_drop_extension(&drop)?;
        assert!(context.problems().is_empty());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        for name in ["first", "second"] {
            let identity = DependencyIdentity::Extension(name.to_owned());
            assert!(context.extension_exists(name));
            assert_eq!(
                context.registered_dependents(&identity).len(),
                parent.registered_dependents(&identity).len(),
            );
        }
        Ok(())
    }
}
