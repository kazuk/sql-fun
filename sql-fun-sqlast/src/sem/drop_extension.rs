//! Resolve direct extension drops and plan their registered catalog effects.

use std::collections::HashSet;

use crate::{
    ast,
    context::{
        ParseContext,
        dependency::{
            DependencyKind, DependencyRegistration, DependencyRemovalPlan, DependencyRemovalSource,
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
        statement.removals = DependencyRemovalPlan::analyze_roots(
            context,
            roots,
            statement.behavior.is_cascade(),
            DependencyRemovalSource::from_extension_drop(&statement),
            AnalysisProblem::drop_extension_dependency,
            AnalysisProblem::drop_extension_unsupported_removal,
        )?;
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
            if let Some(extension) = context.extension_definition(name) {
                roots.push(DependencyRegistration::extension_removal(
                    extension.id(),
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
}

#[cfg(test)]
mod catalog_tests {
    use crate::context::ExtensionInfoWrite;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use crate::{
        ast::{Dialect, ObjectKind, StatementNode},
        context::{
            ParseContext, SchemaFileContext,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
                DependencyRemovalSource,
            },
        },
        names::FullName,
        sem::{AnalysisError, DropExtension, OwnershipIdentity, TypeReference},
        test_helpers,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[test]
    fn restrict_removes_required_extensions_together_in_child_catalog() -> testresult::TestResult {
        let mut parent = postgres(
            r#"CREATE EXTENSION "Base.Ext" WITH SCHEMA public;
               CREATE EXTENSION consumer;
               CREATE DOMAIN public.payload AS integer;
               ALTER EXTENSION "Base.Ext" ADD DOMAIN public.payload;"#,
        )?;
        parent.register_extension_requirements("consumer", &["Base.Ext".to_owned()])?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "payload");
        let member = OwnershipIdentity::named(ObjectKind::DOMAIN, &name);
        let id = parent.catalog().type_id_impl(&name).unwrap();
        let identities = [
            DependencyIdentity::Extension(
                parent
                    .catalog()
                    .extension_definition("Base.Ext")
                    .unwrap()
                    .id(),
            ),
            DependencyIdentity::Extension(
                parent
                    .catalog()
                    .extension_definition("consumer")
                    .unwrap()
                    .id(),
            ),
            DependencyIdentity::named_type(TypeReference::bound(id, false)),
        ];

        let rejected = apply(
            child(parent.clone()),
            r#"DROP EXTENSION "Base.Ext", missing"#,
        )?;
        assert_eq!(rejected.problems()[0].code(), "extension_not_found");
        assert!(rejected.as_catalog().extension_exists("Base.Ext"));
        assert!(rejected.as_catalog().extension_exists("consumer"));
        assert_eq!(
            rejected.as_catalog().extension_membership(&member),
            Some("Base.Ext")
        );

        let removed = apply(
            child(parent.clone()),
            r#"DROP EXTENSION IF EXISTS missing, "Base.Ext", consumer, "Base.Ext" RESTRICT"#,
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.as_catalog().extension_exists("Base.Ext"));
        assert!(!removed.as_catalog().extension_exists("consumer"));
        assert!(removed.as_catalog().extension_schema("Base.Ext").is_none());
        assert!(removed.as_catalog().type_id_impl(&name).is_none());
        assert!(removed.as_catalog().extension_membership(&member).is_none());
        for identity in &identities {
            assert!(
                removed
                    .as_catalog()
                    .registered_dependents(identity)
                    .is_empty()
            );
            assert!(removed.as_catalog().dependency_targets(identity).is_empty());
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
        assert!(recreated.as_catalog().type_id_impl(&name).is_some());
        assert!(parent.catalog().extension_exists("Base.Ext"));
        assert!(parent.catalog().extension_exists("consumer"));
        assert_eq!(parent.catalog().type_id_impl(&name), Some(id));
        assert_eq!(
            parent.catalog().extension_membership(&member),
            Some("Base.Ext")
        );
        assert!(
            !parent
                .catalog()
                .registered_dependents(&identities[0])
                .is_empty()
        );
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
                DependencyIdentity::Extension(
                    context
                        .as_catalog()
                        .extension_definition(extension)
                        .unwrap()
                        .id(),
                ),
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
        let statement = test_helpers::public_analysis_statement(
            "DROP EXTENSION first, second CASCADE",
            Dialect::postgres(),
        );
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
            let identity = DependencyIdentity::Extension(
                context
                    .as_catalog()
                    .extension_definition(name)
                    .unwrap()
                    .id(),
            );
            assert!(context.as_catalog().extension_exists(name));
            assert_eq!(
                context.as_catalog().registered_dependents(&identity).len(),
                parent.catalog().registered_dependents(&identity).len(),
            );
        }
        Ok(())
    }
}
