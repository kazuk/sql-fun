use crate::{
    ast,
    context::{
        ParseContext, TypeId,
        dependency::{DependencyDropAnalysis, DependencyIdentity, DependencyRegistration},
    },
    names::{CatalogName, FullName},
    sem::{
        AnalysisError, AnalysisProblem, DropDependencyBehavior, SourcePathWithSpan, TypeDefinition,
        TypeReference, search_path::postgres_database,
    },
};

/// A PostgreSQL type drop and its validated catalog removal plan.
#[derive(Clone, Debug)]
pub struct DropType {
    source: Option<SourcePathWithSpan>,
    applicable: bool,
    roots: Vec<TypeId>,
    dependency_removals: Vec<DependencyRegistration>,
}

impl DropType {
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn applicable(&self) -> bool {
        self.applicable
    }

    pub(crate) fn roots(&self) -> &[TypeId] {
        &self.roots
    }

    pub(crate) fn dependency_removals(&self) -> &[DependencyRegistration] {
        &self.dependency_removals
    }

    pub(crate) fn analyze(
        ast: &ast::DropType,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            source: context.get_source_path_with_span().cloned(),
            applicable: true,
            roots: Vec::new(),
            dependency_removals: Vec::new(),
        };
        for target in ast.targets() {
            let name = FullName::from_ast_name(target.name())?;
            let lookup = resolve_target(
                context,
                &name,
                !target.array_bounds().is_empty(),
                ast.domain(),
            );
            let problem = match lookup {
                DropTypeLookup::Resolved(id) => {
                    if !drop.roots.contains(&id) {
                        drop.roots.push(id);
                    }
                    None
                }
                DropTypeLookup::Missing if ast.if_exists() => None,
                DropTypeLookup::Missing => Some(AnalysisProblem::drop_type_missing(&name)),
                DropTypeLookup::WrongKind => Some(AnalysisProblem::drop_type_wrong_kind(&name)),
                DropTypeLookup::CrossDatabase => {
                    Some(AnalysisProblem::drop_type_cross_database(&name))
                }
            };
            if let Some(problem) = problem {
                drop.applicable = false;
                context.report_analysis_problem(problem)?;
            }
        }
        if drop.applicable {
            let behavior = DropDependencyBehavior::from_ast(&ast.behavior());
            drop.plan_dependencies(context, behavior)?;
        }
        Ok(drop)
    }

    fn plan_dependencies(
        &mut self,
        context: &mut impl ParseContext,
        behavior: DropDependencyBehavior,
    ) -> Result<(), AnalysisError> {
        let roots = self
            .roots
            .iter()
            .map(|id| DependencyIdentity::Type(TypeReference::bound(*id, false)))
            .collect::<Vec<_>>();
        match DependencyDropAnalysis::default().resolve_all(context, &roots, behavior.is_cascade())
        {
            Ok(removals) => self.dependency_removals = removals,
            Err(dependent) => {
                let name = dependent.diagnostic_name(context).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("unnamed dependency on dropped type")
                })?;
                self.applicable = false;
                context
                    .report_analysis_problem(AnalysisProblem::DropTypeDependency(name.into()))?;
            }
        }
        Ok(())
    }
}

enum DropTypeLookup {
    Resolved(TypeId),
    Missing,
    WrongKind,
    CrossDatabase,
}

fn resolve_target(
    context: &impl ParseContext,
    name: &FullName,
    array: bool,
    domain: bool,
) -> DropTypeLookup {
    if postgres_database(name.catalog().map(CatalogName::as_str), context).is_err() {
        return DropTypeLookup::CrossDatabase;
    }
    let local = FullName::new(&None, &name.schema().cloned(), name.name());
    let Some(reference) = context.resolve_signature_type(&local, array, true) else {
        return DropTypeLookup::Missing;
    };
    if reference.is_array() == Some(true) {
        return DropTypeLookup::WrongKind;
    }
    let id = if let TypeReference::Bound(bound) = reference {
        bound.id()
    } else if let Some(name) = reference.full_name()
        && let Some(id) = context.catalog_type_id(name)
    {
        id
    } else {
        return DropTypeLookup::WrongKind;
    };
    match context.catalog_type_definition(id) {
        Some(TypeDefinition::Domain(_)) => DropTypeLookup::Resolved(id),
        Some(
            TypeDefinition::Enum(_)
            | TypeDefinition::CompositeType(_)
            | TypeDefinition::Base(_)
            | TypeDefinition::Shell(_),
        ) if !domain => DropTypeLookup::Resolved(id),
        _ => DropTypeLookup::WrongKind,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{BaseParseContext, ObjectInfoRead, ParseContext, TypeInfoRead},
        names::FullName,
        test_helpers::schema_creation::{apply, child, postgres},
    };

    #[test]
    fn replaces_inherited_type_with_a_fresh_identity_and_source() -> testresult::TestResult {
        use crate::test_helpers::{ownership::apply_located_ownership_sql, schema_layer};
        use std::path::Path;

        let name = FullName::with_schema("public", "item");
        let array = FullName::with_schema("public", "_item");
        let parent = postgres("CREATE TYPE public.item AS ENUM ('old')")?.freeze();
        let old = parent.type_id_impl(&name).expect("parent type");
        let drop = "DROP TYPE public.item";
        let create = "CREATE DOMAIN public.item AS integer";
        let source = format!("{drop};\n{create};");
        let layer = schema_layer(Path::new("replacement.sql"), &parent);
        let dropped = apply_located_ownership_sql(layer, &source, drop)?;
        assert!(dropped.type_id_impl(&name).is_none());
        assert!(dropped.type_declaration_impl(old).is_none());
        assert!(dropped.array_type_by_catalog_name(&array).is_none());
        assert_eq!(parent.type_id_impl(&name), Some(old));

        let recreated = apply_located_ownership_sql(dropped, &source, create)?;
        assert_ne!(recreated.type_id_impl(&name), Some(old));
        assert!(recreated.type_declaration_impl(old).is_none());
        let location = recreated
            .type_creation_location(&name)
            .expect("new type source");
        assert_eq!(location.source_path(), Path::new("replacement.sql"));
        assert_eq!(location.span().offset(), drop.len() + 2);
        assert_eq!(location.span().len(), create.len());
        Ok(())
    }

    #[rstest::rstest]
    #[case("DROP TYPE public.free, public.absent", "drop_type_missing")]
    #[case("DROP TYPE public.free, public.used", "drop_type_dependency")]
    fn rejected_multi_target_drop_preserves_every_type(
        #[case] statement: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let parent = postgres(
            "CREATE TYPE public.free AS ENUM ('value');
             CREATE TYPE public.used AS ENUM ('value');
             CREATE TABLE public.consumer (items public.used[])",
        )?
        .freeze();
        let child = apply(child(parent.clone()), statement)?;
        assert_eq!(child.problems().last().unwrap().code(), diagnostic);
        for name in ["free", "used"] {
            let name = FullName::with_schema("public", name);
            assert_eq!(child.type_id_impl(&name), parent.type_id_impl(&name));
        }
        Ok(())
    }

    #[test]
    fn removes_renamed_composite_relation_from_the_active_layer() -> testresult::TestResult {
        let name = FullName::with_schema("public", "renamed");
        let parent = postgres(
            "CREATE TYPE public.item AS (value integer); ALTER TYPE public.item RENAME TO renamed",
        )?
        .freeze();
        assert!(parent.object_kind(&name).is_some());
        let dropped = apply(child(parent.clone()), "DROP TYPE public.renamed")?;
        assert!(dropped.object_kind(&name).is_none());
        assert!(dropped.type_id_impl(&name).is_none());
        assert!(parent.object_kind(&name).is_some());
        let recreated = apply(dropped, "CREATE TABLE public.renamed (value integer)")?;
        assert_eq!(recreated.object_kind(&name), Some(crate::sem::Kind::Table));
        Ok(())
    }

    #[test]
    fn drops_domains_and_owned_array_types_in_dependency_order() -> testresult::TestResult {
        let item = FullName::with_schema("public", "item");
        let domain = FullName::with_schema("public", "wrapped");
        let parent = postgres(
            "CREATE TYPE public.item AS ENUM ('old'); CREATE DOMAIN public.wrapped AS public.item[]",
        )?.freeze();
        let cascaded = apply(child(parent.clone()), "DROP TYPE public.item CASCADE")?;
        assert!(cascaded.type_id_impl(&item).is_none());
        assert!(cascaded.type_id_impl(&domain).is_none());
        let explicit = apply(
            child(parent),
            "DROP TYPE public.item, public.wrapped RESTRICT",
        )?;
        assert!(explicit.type_id_impl(&item).is_none());
        assert!(explicit.type_id_impl(&domain).is_none());

        let context = postgres("CREATE DOMAIN public.d AS integer; DROP DOMAIN public.d")?;
        assert!(
            context
                .type_id_impl(&FullName::with_schema("public", "d"))
                .is_none()
        );
        Ok(())
    }
}
