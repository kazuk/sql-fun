use crate::{
    context::{
        BaseParseContext, CastCatalogLayer, CastInfoRead, schema_file_context::SchemaCatalog,
        type_info::CatalogTypeKey,
    },
    sem::{CastDefinition, TypeReference},
};

impl CastInfoRead for SchemaCatalog {
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        CastCatalogLayer::Schema(&self.base)
    }

    fn has_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.has_declared_cast_in(self, source, target)
    }

    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.local_declared_cast_in(self, source, target)
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        self.local_cast_sources_in(self)
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        self.local_cast_targets_in(self, source)
    }

    fn local_declared_cast_in(
        &self,
        effective: &dyn BaseParseContext,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.casts
            .get(&CatalogTypeKey::from_reference(effective, source))?
            .get(&CatalogTypeKey::from_reference(effective, target))
    }

    fn local_cast_sources_in(&self, effective: &dyn BaseParseContext) -> Vec<TypeReference> {
        let mut sources: Vec<_> = self
            .casts
            .keys()
            .filter_map(|key| key.reference(effective))
            .collect();
        sources.sort_by_cached_key(ToString::to_string);
        sources
    }

    fn local_cast_targets_in(
        &self,
        effective: &dyn BaseParseContext,
        source: &TypeReference,
    ) -> Vec<TypeReference> {
        let Some(targets) = self
            .casts
            .get(&CatalogTypeKey::from_reference(effective, source))
        else {
            return Vec::new();
        };
        let mut targets: Vec<_> = targets
            .keys()
            .filter_map(|key| key.reference(effective))
            .collect();
        targets.sort_by_cached_key(ToString::to_string);
        targets
    }
}

#[cfg(test)]
mod test_local_declarations {
    use crate::{
        context::{CastCatalogLayer, CastInfoRead, ParseContext},
        names::FullName,
        sem::{CastContext, TypeReference},
        test_helpers::{cast_layers, ownership::apply_ownership_sql, schema_creation},
    };

    #[test]
    fn inherited_cast_uses_the_effective_layer_type_identity() -> testresult::TestResult {
        let parent = schema_creation::postgres(
            "CREATE TYPE public.source AS ENUM ('ok');
             CREATE TYPE public.target AS ENUM ('ok');
             CREATE CAST (public.source AS public.target) WITH INOUT AS IMPLICIT;",
        )?
        .freeze();
        let child = schema_creation::child(parent.clone());
        let child = apply_ownership_sql(child, "ALTER TYPE public.source RENAME TO renamed")?
            .into_context();
        let child =
            apply_ownership_sql(child, "CREATE TYPE public.source AS ENUM ('new')")?.into_context();
        let source = TypeReference::from_full_name(FullName::with_schema("public", "source"));
        let renamed = TypeReference::from_full_name(FullName::with_schema("public", "renamed"));
        let target = TypeReference::from_full_name(FullName::with_schema("public", "target"));
        assert!(parent.has_declared_cast(&source, &target));
        assert!(!parent.has_declared_cast(&renamed, &target));
        assert!(!child.has_declared_cast(&source, &target));
        assert!(child.has_declared_cast(&renamed, &target));
        Ok(())
    }

    #[test]
    fn local_keys_and_declarations_keep_ineligible_shadowing_entries() {
        let (mut layer, source, shared, inherited) = cast_layers::cast_layer();
        cast_layers::register(&mut layer, &source, &shared, CastContext::explicit());

        assert_eq!(layer.local_cast_sources(), vec![source.clone()]);
        assert_eq!(layer.local_cast_targets(&source), vec![shared.clone()]);
        let local = layer.local_declared_cast(&source, &shared).unwrap();
        assert_eq!(local.context(), CastContext::explicit());
        assert!(layer.local_declared_cast(&source, &inherited).is_none());
        let CastCatalogLayer::Schema(parent) = layer.cast_catalog_layer() else {
            panic!("expected inherited schema layer");
        };
        assert!(
            parent
                .local_declared_cast(&source, &shared)
                .unwrap()
                .use_in_implicit()
        );
        assert!(parent.local_declared_cast(&source, &inherited).is_some());
    }
}
