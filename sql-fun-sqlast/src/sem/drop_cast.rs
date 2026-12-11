use std::sync::Arc;

use crate::{
    ast::{DropBehavior, drop_cast as ast},
    context::{
        ParseContext,
        dependency::{
            CastIdentity, DependencyDropAnalysis, DependencyIdentity, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::{CatalogName, FullName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, OwnershipIdentity, SemAst,
        SourcePathWithSpan, TypeReference, search_path::postgres_database,
    },
};

/// An analyzed PostgreSQL DROP CAST statement.
#[derive(Clone, Debug)]
pub struct DropCast {
    source: Option<SourcePathWithSpan>,
    endpoints: [Option<TypeReference>; 2],
    outcome: DropCastOutcome,
    dependency_removals: Vec<DependencyRegistration>,
}

#[derive(Clone, Debug)]
enum DropCastOutcome {
    Skipped,
    Rejected,
    Remove(Arc<CastIdentity>),
}

impl DropCast {
    /// The resolved endpoints in source-to-target order.
    pub const fn endpoints(&self) -> &[Option<TypeReference>; 2] {
        &self.endpoints
    }

    /// Whether the statement was accepted, including a skipped `IF EXISTS` drop.
    pub const fn valid(&self) -> bool {
        !matches!(self.outcome, DropCastOutcome::Rejected)
    }

    /// Whether the statement can update the catalog.
    pub const fn applicable(&self) -> bool {
        matches!(self.outcome, DropCastOutcome::Remove(_))
    }

    pub(crate) const fn removal(&self) -> Option<&Arc<CastIdentity>> {
        match &self.outcome {
            DropCastOutcome::Remove(identity) => Some(identity),
            _ => None,
        }
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    pub(crate) const fn removal_source(&self) -> DependencyRemovalSource<'_> {
        DependencyRemovalSource::from_cast_drop(self.source.as_ref())
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropCast,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_drop_cast(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropCast(Box::new(statement)),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &ast::DropCast,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            source: context.get_source_path_with_span().cloned(),
            endpoints: [None, None],
            outcome: DropCastOutcome::Rejected,
            dependency_removals: Vec::new(),
        };
        let mut cross_database = false;
        for (slot, endpoint) in drop.endpoints.iter_mut().zip(ast.endpoints()) {
            let name = FullName::from_ast_name(endpoint.name())?;
            if postgres_database(name.catalog().map(CatalogName::as_str), context).is_err() {
                Self::report(
                    context,
                    format!("cross-database reference to cast type {name}"),
                )?;
                cross_database = true;
            } else {
                *slot = OwnershipIdentity::argument_type_from_ast(endpoint, context)?;
            }
        }
        if !cross_database {
            drop.plan_removal(ast, context)?;
        }
        Ok(drop)
    }

    fn plan_removal(
        &mut self,
        ast: &ast::DropCast,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let [Some(source), Some(target)] = &self.endpoints else {
            return self.missing(ast, context, "cast type does not exist".to_owned());
        };
        let describe = |context: &_| {
            format!(
                "cast ({} AS {})",
                source.diagnostic_type(context),
                target.diagnostic_type(context),
            )
        };
        if !context.has_bound_cast(source, target) {
            return self.missing(
                ast,
                context,
                format!("{} does not exist", describe(context)),
            );
        }
        if context
            .cast_declaration_layer()
            .is_builtin_declaration(source, target)
        {
            return Self::report(
                context,
                format!("{} is required by the database system", describe(context)),
            );
        }
        let member = OwnershipIdentity::cast(&self.endpoints);
        if let Some(extension) = context.extension_membership(&member)
            && context.active_extension() != Some(extension)
        {
            return Self::report(
                context,
                format!("extension {extension} requires {}", describe(context)),
            );
        }
        let root = DependencyIdentity::cast(source, target);
        let Some(removals) = DependencyDropAnalysis::default().resolve(
            context,
            root.clone(),
            ast.behavior() == DropBehavior::Cascade,
        )?
        else {
            return Self::report(context, format!("objects depend on {}", describe(context)));
        };
        let removal_source = self.removal_source().with_dependents(&removals);
        for edge in &removals {
            if !edge.supports_removal_in(context, removal_source)?
                || removal_source.blocks_extension_removal(edge.dependent(), context)
            {
                return Self::report(
                    context,
                    format!("unsupported dependent removal for {}", describe(context)),
                );
            }
        }
        let DependencyIdentity::Cast(identity) = root else {
            unreachable!("cast identity");
        };
        self.outcome = DropCastOutcome::Remove(identity);
        self.dependency_removals = removals;
        Ok(())
    }

    fn missing(
        &mut self,
        ast: &ast::DropCast,
        context: &mut impl ParseContext,
        message: String,
    ) -> Result<(), AnalysisError> {
        if ast.if_exists() {
            self.outcome = DropCastOutcome::Skipped;
            Ok(())
        } else {
            Self::report(context, message)
        }
    }

    fn report(context: &mut impl ParseContext, message: String) -> Result<(), AnalysisError> {
        let span = context.get_span().map(Into::into);
        context.report_analysis_problem(AnalysisProblem::InvalidCastDeclaration(message, span))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{BaseParseContext, ParseContext, dependency::DependencyIdentity},
        names::FullName,
        sem::{SemAst, cast_resolution::CastResolution},
        test_helpers::{
            ownership::apply_ownership_sql,
            schema_creation::{apply, child, postgres},
        },
    };

    #[rstest::rstest]
    #[case::direct("DROP CAST (public.src[] AS public.dst[])", false)]
    #[case::cascade("DROP TYPE public.src CASCADE", true)]
    fn removes_registered_cast_from_child(
        #[case] sql: &str,
        #[case] drops_type: bool,
    ) -> testresult::TestResult {
        let parent = postgres(
            "CREATE TYPE public.src AS ENUM ('one');
             CREATE TYPE public.dst AS ENUM ('one');
             CREATE CAST (public.src[] AS public.dst[]) WITH INOUT AS IMPLICIT;
             CREATE CAST (public.dst[] AS public.src[]) WITH INOUT AS IMPLICIT;
             CREATE CAST (public.src AS public.dst) WITH INOUT;",
        )?
        .freeze();
        let source_name = FullName::with_schema("public", "src");
        let target_name = FullName::with_schema("public", "dst");
        let parent_context = child(parent.clone());
        let source = parent
            .resolve_signature_type(&source_name, true, false)
            .unwrap()
            .bind_if_known(&parent_context);
        let target = parent
            .resolve_signature_type(&target_name, true, false)
            .unwrap()
            .bind_if_known(&parent_context);
        let cast = DependencyIdentity::cast(&source, &target);
        let source_dependency = DependencyIdentity::Type(source.clone());
        let target_dependency = DependencyIdentity::Type(target.clone());

        let dropped = apply(child(parent.clone()), sql)?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        let dropped = child(dropped.freeze());
        assert!(!dropped.has_bound_cast(&source, &target));
        assert!(!dropped.get_implicit_castable(&source).contains(&target));
        assert!(dropped.dependency_targets(&cast).is_empty());
        for endpoint in [&source_dependency, &target_dependency] {
            assert!(
                parent
                    .direct_dependents(endpoint)
                    .iter()
                    .any(|edge| edge.dependent() == &cast)
            );
            assert!(
                dropped
                    .direct_dependents(endpoint)
                    .iter()
                    .all(|edge| edge.dependent() != &cast)
            );
        }
        assert_eq!(parent.dependency_targets(&cast).len(), 2);
        assert!(parent_context.has_bound_cast(&source, &target));
        assert!(
            parent_context
                .get_implicit_castable(&source)
                .contains(&target)
        );

        let mut replacement = dropped;
        if drops_type {
            replacement = apply(replacement, "CREATE TYPE public.src AS ENUM ('two')")?;
        } else {
            assert!(replacement.has_bound_cast(&target, &source));
            assert!(replacement.has_bound_cast(&source.element_type(), &target.element_type()));
        }
        let replacement = apply(
            replacement,
            "CREATE CAST (public.src[] AS public.dst[]) WITH INOUT;",
        )?;
        assert!(
            replacement.problems().is_empty(),
            "{:?}",
            replacement.problems()
        );
        let new_source = replacement
            .resolve_signature_type(&source_name, true, false)
            .unwrap()
            .bind_if_known(&replacement);
        assert_eq!(new_source != source, drops_type);
        let new_cast = DependencyIdentity::cast(&new_source, &target);
        assert!(replacement.has_bound_cast(&new_source, &target));
        assert!(
            !replacement
                .get_implicit_castable(&new_source)
                .contains(&target)
        );
        assert_eq!(replacement.dependency_targets(&new_cast).len(), 2);
        assert!(
            replacement
                .direct_dependents(&target_dependency)
                .iter()
                .any(|edge| edge.dependent() == &new_cast)
        );
        Ok(())
    }

    #[test]
    fn rejects_missing_cast_and_continues_with_local_removal() -> testresult::TestResult {
        let context = postgres(
            "CREATE TYPE public.src AS ENUM ('one');
             CREATE TYPE public.dst AS ENUM ('one');
             CREATE CAST (public.src AS public.dst) WITH INOUT;",
        )?;
        let rejected = apply_ownership_sql(context, "DROP CAST (public.dst AS public.src)")?;
        let SemAst::DropCast(drop) = rejected.ast() else {
            panic!("expected DROP CAST");
        };
        assert!(!drop.valid());
        assert!(!drop.applicable());
        let [Some(target), Some(source)] = drop.endpoints() else {
            panic!("expected bound endpoints");
        };
        let target = target.clone();
        let source = source.clone();
        let context = rejected.into_context();
        assert_eq!(context.problems().len(), 1);
        assert_eq!(context.problems()[0].code(), "invalid_cast_declaration");
        assert!(context.has_bound_cast(&source, &target));

        let applied = apply_ownership_sql(context, "DROP CAST (public.src AS public.dst)")?;
        assert!(matches!(applied.ast(), SemAst::DropCast(drop) if drop.applicable()));
        let skipped = apply_ownership_sql(
            applied.into_context(),
            "DROP CAST IF EXISTS (public.src AS public.dst)",
        )?;
        assert!(
            matches!(skipped.ast(), SemAst::DropCast(drop) if drop.valid() && !drop.applicable())
        );
        let context = apply(
            skipped.into_context(),
            "DROP CAST IF EXISTS (public.absent AS public.dst)",
        )?;
        assert_eq!(context.problems().len(), 1);
        assert!(!context.has_bound_cast(&source, &target));
        assert!(context.get_explicit_cast(&source, &target).is_none());
        assert!(
            context
                .dependency_targets(&DependencyIdentity::cast(&source, &target))
                .is_empty()
        );
        Ok(())
    }
}
