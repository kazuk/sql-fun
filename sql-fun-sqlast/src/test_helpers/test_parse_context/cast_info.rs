use std::collections::HashSet;

use crate::{
    context::{CastCatalogLayer, CastInfoRead},
    sem::{CastDefinition, TypeReference},
};

use crate::test_helpers::test_parse_context::{TestContext, TestParseContext};

impl TestParseContext {
    /// setup an exact cast declaration
    pub fn set_get_implicit_cast_result(
        &mut self,
        source_type: &TypeReference,
        target_type: &TypeReference,
        result_value: Option<CastDefinition>,
    ) {
        let val = self
            .implicit_cast_results
            .entry(source_type.clone())
            .or_default();
        val.insert(target_type.clone(), result_value);
    }

    /// setup the fixture target inventory
    pub fn set_get_implicit_castable_result(
        &mut self,
        source_type: &TypeReference,
        target_types: &HashSet<TypeReference>,
    ) {
        self.implicit_castable_results
            .insert(source_type.clone(), target_types.clone());
    }

    /// add a single implicit castable target
    pub fn add_implicit_castable(
        &mut self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) {
        self.implicit_castable_results
            .entry(source_type.clone())
            .or_default()
            .insert(target_type.clone());
    }
}

impl<Constraints: std::fmt::Debug> CastInfoRead for TestContext<Constraints> {
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        CastCatalogLayer::Builtin
    }

    fn has_test_cast_inventory(&self) -> bool {
        true
    }

    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.implicit_cast_results
            .get(source)?
            .get(target)?
            .as_ref()
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        self.implicit_cast_results.keys().cloned().collect()
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        if let Some(targets) = self.implicit_castable_results.get(source) {
            targets.iter().cloned().collect()
        } else {
            Vec::new()
        }
    }
}
