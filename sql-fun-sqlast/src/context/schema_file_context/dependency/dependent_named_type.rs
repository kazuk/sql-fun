use std::sync::Arc;

use crate::{
    context::{
        SchemaFileContext, TypeId,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    sem::{AnalysisError, TypeReference},
};

#[derive(Debug)]
pub struct DependentNamedType(TypeId);

impl DependentNamedType {
    pub const fn new(type_id: TypeId) -> Self {
        Self(type_id)
    }

    pub fn registration(id: TypeId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Type(TypeReference::bound(id, false)),
            kind,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for DependentNamedType {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.inner.catalog.remove_named_type(self.0, source);
        Ok(())
    }
}
