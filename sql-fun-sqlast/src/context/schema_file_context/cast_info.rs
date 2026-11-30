use std::str::FromStr;

use crate::{
    context::{CastCatalogLayer, CastInfoRead, schema_file_context::SchemaCatalog},
    sem::{CastDefinition, TypeReference},
};

impl CastInfoRead for SchemaCatalog {
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        CastCatalogLayer::Schema(&self.base)
    }

    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.casts
            .get(&source.to_string())?
            .get(&target.to_string())
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        self.casts
            .iter()
            .map(|(source, _)| TypeReference::from_str(&source).expect("canonical cast source"))
            .collect()
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        let Some(targets) = self.casts.get(&source.to_string()) else {
            return Vec::new();
        };
        targets
            .iter()
            .map(|(target, _)| TypeReference::from_str(&target).expect("canonical cast target"))
            .collect()
    }
}

#[cfg(test)]
mod test_local_declarations {
    use crate::{
        context::{CastCatalogLayer, CastInfoRead},
        sem::CastContext,
        test_helpers::cast_layers,
    };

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
