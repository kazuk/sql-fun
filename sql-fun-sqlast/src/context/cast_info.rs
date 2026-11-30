use crate::{
    context::BaseParseContext,
    sem::{CastDefinition, TypeReference},
};

/// Provenance of the current cast declaration layer.
#[derive(Clone, Copy, Debug)]
pub enum CastCatalogLayer<'a> {
    /// Declarations in the selected engine's builtin catalog.
    Builtin,
    /// Declarations introduced by a schema layer with this inherited catalog.
    Schema(&'a dyn BaseParseContext),
}

/// Access to exact cast declarations and the layers that own them.
pub trait CastInfoRead {
    /// Provenance of the current layer.
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_>;

    #[doc(hidden)]
    #[cfg(test)]
    fn has_test_cast_inventory(&self) -> bool {
        false
    }

    /// Exact declaration in this layer, independent of eligibility.
    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition>;

    /// Source keys of declarations in this layer.
    fn local_cast_sources(&self) -> Vec<TypeReference>;

    /// Target keys of declarations in this layer for the given source key.
    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference>;

    /// Whether an exact declaration exists in the current or inherited layers.
    fn has_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.local_declared_cast(source, target).is_some()
            || matches!(
                self.cast_catalog_layer(),
                CastCatalogLayer::Schema(parent) if parent.has_declared_cast(source, target)
            )
    }
}
