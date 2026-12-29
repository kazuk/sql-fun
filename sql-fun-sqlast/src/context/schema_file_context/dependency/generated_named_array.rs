use crate::{
    context::{
        SchemaFileContext, TypeId,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    sem::AnalysisError,
};

#[derive(Debug)]
pub struct GeneratedNamedArray(TypeId);

impl GeneratedNamedArray {
    pub const fn new(type_id: TypeId) -> Self {
        Self(type_id)
    }
}

impl CatalogDependent for GeneratedNamedArray {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.inner.catalog.generated_arrays.remove(self.0);
        Ok(())
    }
}
