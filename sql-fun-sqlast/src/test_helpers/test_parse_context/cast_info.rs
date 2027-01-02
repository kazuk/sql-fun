use crate::catalog_objects::Cast;
use std::{collections::HashSet, sync::OnceLock};

use crate::{
    context::{BaseContext, CastCatalogLayer, CastInfoRead},
    sem::{CastContext, TypeReference},
};

use crate::test_helpers::{
    conflict_masters::Masters,
    test_parse_context::{TestContext, TestParseContext},
};

impl TestParseContext {
    /// setup an exact cast declaration
    pub fn set_get_implicit_cast_result(
        &mut self,
        source_type: &TypeReference,
        target_type: &TypeReference,
        result_value: Option<Cast>,
    ) {
        if let Some(definition) = result_value {
            if source_type == target_type && definition.context().is_no_conversion() {
                return;
            }
            self.cast_declarations
                .entry(source_type.clone())
                .or_default()
                .insert(target_type.clone(), definition);
        } else if let Some(targets) = self.cast_declarations.get_mut(source_type) {
            targets.remove(target_type);
            if targets.is_empty() {
                self.cast_declarations.remove(source_type);
            }
        }
    }

    /// setup the fixture target inventory
    pub fn set_get_implicit_castable_result(
        &mut self,
        source_type: &TypeReference,
        target_types: &HashSet<TypeReference>,
    ) {
        for target in target_types {
            self.add_implicit_castable(source_type, target);
        }
    }

    /// add a single implicit castable target
    pub fn add_implicit_castable(
        &mut self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) {
        if source_type != target_type {
            self.cast_declarations
                .entry(source_type.clone())
                .or_default()
                .entry(target_type.clone())
                .or_insert_with(|| Cast::new(CastContext::implicit()));
        }
    }
}

impl<Constraints: std::fmt::Debug> CastInfoRead for TestContext<Constraints> {
    fn local_cast_is_removed(&self, _source: &TypeReference, _target: &TypeReference) -> bool {
        false
    }

    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        static BUILTINS: OnceLock<BaseContext> = OnceLock::new();
        CastCatalogLayer::Schema(BUILTINS.get_or_init(|| {
            Masters::new()
                .empty_postgres_base()
                .expect("empty builtin catalog")
        }))
    }

    fn local_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> Option<&Cast> {
        self.cast_declarations.get(source)?.get(target)
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        self.cast_declarations.keys().cloned().collect()
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        if let Some(targets) = self.cast_declarations.get(source) {
            targets.keys().cloned().collect()
        } else {
            Vec::new()
        }
    }
}
