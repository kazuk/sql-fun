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

    /// Look up a declaration with names bound in the effective analysis catalog.
    fn local_declared_cast_in(
        &self,
        _effective: &dyn BaseParseContext,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.local_declared_cast(source, target)
    }

    /// Render the source keys using the effective analysis catalog.
    fn local_cast_sources_in(&self, _effective: &dyn BaseParseContext) -> Vec<TypeReference> {
        self.local_cast_sources()
    }

    /// Look up and render the target keys using the effective analysis catalog.
    fn local_cast_targets_in(
        &self,
        _effective: &dyn BaseParseContext,
        source: &TypeReference,
    ) -> Vec<TypeReference> {
        self.local_cast_targets(source)
    }
    /// Find an inherited declaration using the effective catalog for type binding.
    fn has_declared_cast_in(
        &self,
        effective: &dyn BaseParseContext,
        source: &TypeReference,
        target: &TypeReference,
    ) -> bool {
        self.local_declared_cast_in(effective, source, target)
            .is_some()
            || matches!(
                self.cast_catalog_layer(),
                CastCatalogLayer::Schema(parent) if parent.has_declared_cast_in(effective, source, target)
            )
    }

    /// Whether an exact declaration exists in the current or inherited layers.
    fn has_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.local_declared_cast(source, target).is_some()
            || matches!(
                self.cast_catalog_layer(),
                CastCatalogLayer::Schema(parent) if parent.has_declared_cast(source, target)
            )
    }
}
