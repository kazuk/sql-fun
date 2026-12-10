use crate::context::{
    ConflictMasters,
    base_context::{BaseContext as BaseContextBaseContext, deserialize_from_path},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use crate::{
    TrieMap,
    context::{CastCatalogLayer, CastInfoRead, type_info::CatalogTypeKey},
    names::FullName,
    sem::{
        AnalysisError, CastContext, CastDefinition, TypeReference,
        cast::{CastFunction, CastMethod},
    },
};

/// Loads builtin cast definitions from the selected master file.
pub struct PgBuiltinCasts {}

#[derive(Debug, serde::Deserialize)]
pub struct CastInfo {
    func: String,
    method: CastMethod,
    context: String,
    #[serde(default, rename = "is_prefferd")]
    preferred: bool,
}

// alias: source_type -> target_type -> CastInfo
pub type CastMap = HashMap<String, HashMap<String, CastInfo>>;

type LoadedCasts = (TrieMap<TrieMap<CastDefinition>>, HashSet<FullName>);

impl PgBuiltinCasts {
    pub(super) fn load<P: AsRef<Path>>(
        path: P,
        masters: &ConflictMasters,
    ) -> Result<LoadedCasts, AnalysisError> {
        let casts: CastMap = deserialize_from_path(path)?;

        let mut result = TrieMap::new();
        let mut binary_ordered = HashSet::new();
        for (source, m) in casts {
            let mut group = TrieMap::new();
            for (target, ci) in m {
                let cc = match ci.context.as_str() {
                    "i" if ci.preferred => CastContext::ImplicitPrefeerd,
                    "i" => CastContext::Implicit,
                    "a" => CastContext::Assignment,
                    "e" => CastContext::Explicit,
                    e => panic!("unexpected cast context {e}"),
                };
                let def = if matches!(ci.method, CastMethod::Function) {
                    CastDefinition::function(cc, CastFunction::Builtin(ci.func.into()))
                } else {
                    CastDefinition::declared(cc, ci.method)
                };
                if def.is_implicit_binary()
                    && masters.type_ordered(&FullName::with_schema("pg_catalog", &target))
                {
                    binary_ordered.insert(FullName::with_schema("pg_catalog", &source));
                }
                group.insert(&target, def);
            }
            result.insert(&source, group);
        }
        Ok((result, binary_ordered))
    }
}

#[cfg(test)]
mod test_load {
    use crate::{
        context::{ConflictMasters, base_context::builtin_casts::PgBuiltinCasts},
        sem::CastContext,
    };

    use crate::test_helpers::cast_catalog as test_helpers;

    #[rstest::rstest]
    #[case::preferred_implicit("i", Some(true), CastContext::ImplicitPrefeerd)]
    #[case::ordinary_implicit("i", Some(false), CastContext::Implicit)]
    #[case::legacy_implicit("i", None, CastContext::Implicit)]
    #[case::preferred_assignment("a", Some(true), CastContext::Assignment)]
    #[case::preferred_explicit("e", Some(true), CastContext::Explicit)]
    fn loader_preserves_preference_only_for_implicit_casts(
        #[case] context: &str,
        #[case] preferred: Option<bool>,
        #[case] expected: CastContext,
    ) -> testresult::TestResult {
        let catalog = test_helpers::cast_catalog(context, preferred)?;
        let (casts, _) = PgBuiltinCasts::load(catalog.path(), &ConflictMasters::sqlite())?;
        let cast = casts.get("source").unwrap().get("target").unwrap();
        assert_eq!(cast.context(), expected);
        assert_eq!(cast.use_in_implicit(), expected.use_in_implicit());
        assert_eq!(
            cast.context().overload_priority_score(),
            expected.overload_priority_score()
        );
        Ok(())
    }
}

impl CastInfoRead for BaseContextBaseContext {
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        CastCatalogLayer::Builtin
    }

    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        let source = Self::builtin_cast_key(source)?;
        let target = Self::builtin_cast_key(target)?;
        let source =
            TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", source), false);
        let target =
            TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", target), false);
        self.casts
            .get(&CatalogTypeKey::from_reference(self, &source))?
            .get(&CatalogTypeKey::from_reference(self, &target))
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        let mut sources: Vec<_> = self
            .casts
            .keys()
            .filter_map(|key| key.reference(self))
            .collect();
        sources.sort_by_cached_key(ToString::to_string);
        sources
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        let Some(name) = Self::builtin_cast_key(source) else {
            return Vec::new();
        };
        let source =
            TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", name), false);
        let Some(targets) = self
            .casts
            .get(&CatalogTypeKey::from_reference(self, &source))
        else {
            return Vec::new();
        };
        let mut targets: Vec<_> = targets
            .keys()
            .filter_map(|key| key.reference(self))
            .collect();
        targets.sort_by_cached_key(ToString::to_string);
        targets
    }
}

impl BaseContextBaseContext {
    pub(super) fn bind_builtin_casts(&mut self, casts: &TrieMap<TrieMap<CastDefinition>>) {
        for (source, targets) in casts.iter() {
            let source = TypeReference::concrete_type_ref(
                &FullName::with_schema("pg_catalog", &source),
                false,
            );
            let source = CatalogTypeKey::from_reference(self, &source);
            let targets = targets
                .iter()
                .map(|(target, definition)| {
                    let target = TypeReference::concrete_type_ref(
                        &FullName::with_schema("pg_catalog", &target),
                        false,
                    );
                    (
                        CatalogTypeKey::from_reference(self, &target),
                        definition.clone(),
                    )
                })
                .collect();
            self.casts.insert(source, targets);
        }
    }

    pub(super) fn builtin_cast_key(ty: &TypeReference) -> Option<&str> {
        let name = ty.full_name()?;
        if ty.is_dynamic()
            || ty.is_array() != Some(false)
            || name.catalog().is_some()
            || name
                .schema()
                .is_some_and(|schema| schema.as_str() != "pg_catalog")
        {
            return None;
        }
        Some(name.name().as_str())
    }
}

#[cfg(test)]
mod test_implicit_array_cast_nullability {
    use crate::{
        TrieMap,
        context::{BaseParseContext, FrozenBaseContext, SchemaFileContext},
        names::ColumnName,
        sem::cast_resolution::CastResolution,
        sem::{
            CastContext, CastDefinition, ColumnDefinition, ColumnReferenceExpr, PgBuiltInType,
            ScalarConstExpr, SemScalarExpr, TypeDefinition, TypeReference, cast::CastFunction,
        },
        test_helpers::{TestParseContext, conflict_masters::Masters},
    };

    #[rstest::rstest]
    #[case::non_null_array(true)]
    #[case::typed_null(false)]
    fn preserves_outer_nullability(#[case] not_null: bool) {
        let mut catalog = Masters::new().empty_postgres_base().unwrap();
        let source_type = TypeReference::from_master_type_name("jsonb");
        let target = PgBuiltInType::int4();
        for ty in [&source_type, &target] {
            let name = ty.full_name().unwrap();
            catalog.types.insert(
                &name.to_string(),
                TypeDefinition::builtin_with_category(name, None, None),
            );
        }
        let mut conversions = TrieMap::new();
        conversions.insert(
            "int4",
            CastDefinition::function(
                CastContext::implicit(),
                CastFunction::Builtin("int4(jsonb)".into()),
            ),
        );
        let mut casts = TrieMap::new();
        casts.insert("jsonb", conversions);
        catalog.bind_builtin_casts(&casts);

        let source_array = source_type.array_type();
        let source = if not_null {
            let column = ColumnDefinition::new(
                &Some(ColumnName::from("items")),
                Some(&source_array),
                Some(true),
                &[],
            );
            SemScalarExpr::column_reference(ColumnReferenceExpr::output_column(0, &column))
        } else {
            SemScalarExpr::explicit_cast(&ScalarConstExpr::null(), &source_array)
        };
        let target_array = target.array_type();
        let options = TestParseContext::default().with_postgres_version("18");
        let context = SchemaFileContext::new(
            std::path::Path::new("implicit-array.sql"),
            &FrozenBaseContext::from(catalog),
            options.get_args(),
            options.metadata(),
        );
        let conversion = context
            .get_implicit_cast(&source_array, &target_array)
            .unwrap();
        assert!(
            conversion
                .element_conversion()
                .unwrap()
                .may_return_null_for_non_null_input(&context)
        );
        let converted = SemScalarExpr::implicit_cast_with_conversion(
            &context,
            &target_array,
            &source,
            Some(&conversion),
        );
        let SemScalarExpr::ImplicitCast(cast) = &converted else {
            panic!("expected implicit cast");
        };
        assert_eq!(cast.element_result_may_be_null(), Some(true));
        assert_eq!(converted.get_type(), Some(target_array));
        assert_eq!(converted.is_not_null(), Some(not_null));
    }
}
