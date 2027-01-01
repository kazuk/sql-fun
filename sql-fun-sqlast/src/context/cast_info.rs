use crate::{
    catalog_objects::Cast,
    context::{BaseParseContext, ParseContext},
    error::AnalysisError,
    names::FullName,
    sem::{CreateCast, DropCast, TypeReference},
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
    /// Cast declarations supplied by the current catalog layer.
    #[doc(hidden)]
    fn cast_declaration_layer(&self) -> CastDeclarationLayer<'_>
    where
        Self: Sized + BaseParseContext,
    {
        CastDeclarationLayer::new(self)
    }

    /// Check an exact cast after binding its endpoints in this analysis catalog.
    fn has_bound_cast(&self, source: &TypeReference, target: &TypeReference) -> bool
    where
        Self: ParseContext,
    {
        self.has_declared_cast(&source.bind_if_known(self), &target.bind_if_known(self))
    }

    /// Provenance of the current layer.
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_>;

    /// Exact declaration in this layer, independent of eligibility.
    fn local_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> Option<&Cast>;

    /// Whether this layer masks an inherited declaration for this pair.
    fn local_cast_is_removed(&self, _source: &TypeReference, _target: &TypeReference) -> bool;

    /// Source keys of declarations in this layer.
    fn local_cast_sources(&self) -> Vec<TypeReference>;

    /// Target keys of declarations in this layer for the given source key.
    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference>;

    /// Whether an exact declaration exists in the current or inherited layers.
    fn has_declared_cast(&self, source: &TypeReference, target: &TypeReference) -> bool {
        !self.local_cast_is_removed(source, target)
            && (self.local_declared_cast(source, target).is_some()
                || matches!(
                    self.cast_catalog_layer(),
                    CastCatalogLayer::Schema(parent) if parent.has_declared_cast(source, target)
                ))
    }
}

/// Read-only declarations from one cast catalog layer.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct CastDeclarationLayer<'a>(&'a dyn BaseParseContext);

impl<'a> CastDeclarationLayer<'a> {
    pub(crate) fn new(catalog: &'a dyn BaseParseContext) -> Self {
        Self(catalog)
    }

    pub(crate) fn parent(self) -> Option<Self> {
        match self.0.cast_catalog_layer() {
            CastCatalogLayer::Builtin => None,
            CastCatalogLayer::Schema(parent) => Some(Self(parent)),
        }
    }

    pub(crate) fn local_declared_cast(
        self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&'a Cast> {
        self.0.local_declared_cast(source, target)
    }

    pub(crate) fn local_cast_is_removed(
        self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> bool {
        self.0.local_cast_is_removed(source, target)
    }

    pub(crate) fn is_builtin_declaration(
        self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> bool {
        if self.local_cast_is_removed(source, target) {
            return false;
        }
        match self.parent() {
            None => self.local_declared_cast(source, target).is_some(),
            Some(parent) => {
                self.local_declared_cast(source, target).is_none()
                    && parent.is_builtin_declaration(source, target)
            }
        }
    }

    pub(crate) fn local_cast_sources(self) -> Vec<TypeReference> {
        self.0.local_cast_sources()
    }

    pub(crate) fn local_cast_targets(self, source: &TypeReference) -> Vec<TypeReference> {
        self.0.local_cast_targets(source)
    }

    pub(crate) fn type_references(self) -> Vec<TypeReference> {
        self.0.type_references()
    }

    pub(crate) fn local_type_references(self) -> Vec<TypeReference> {
        self.0.local_type_references()
    }

    pub(crate) fn get_array_item_type(self, reference: &TypeReference) -> Option<TypeReference> {
        self.0.get_array_item_type(reference)
    }

    pub(crate) fn contains_type(self, name: &FullName) -> bool {
        self.0.get_type_impl(name).is_some()
    }
}

/// Apply validated cast catalog statements.
pub trait CastInfoWrite: Sized {
    /// Publish an analyzed cast declaration.
    ///
    /// # Errors
    /// Returns an error if this context has no writable cast catalog.
    fn apply_create_cast(self, _statement: &CreateCast) -> Result<Self, AnalysisError>;

    /// Apply a validated DROP CAST statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply an applicable statement.
    fn apply_drop_cast(self, statement: &DropCast) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_drop_cast(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_drop_cast(self, statement: &DropCast) -> Result<Self, AnalysisError>;
}
