use crate::{
    context::{
        SchemaFileContext, TypeId, TypeInfoRead,
        dependency::{CatalogDependent, DependencyIdentity, DependencyRemovalSource},
    },
    sem::AnalysisError,
};

#[derive(Debug)]
pub struct CompositeTypeRelation(TypeId);

impl CompositeTypeRelation {
    pub const fn new(type_id: TypeId) -> Self {
        Self(type_id)
    }
}

impl CatalogDependent for CompositeTypeRelation {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let catalog = &mut context.inner.catalog;
        let Some((name, definition)) = catalog
            .type_declaration_impl(self.0)
            .filter(|(_, ty)| ty.is_composite_type())
        else {
            return AnalysisError::raise_unexpected_input("composite type relation missing");
        };
        let name = name.clone();
        let columns = definition.get_composite_type_columns();
        for (column, _) in columns.named_types() {
            catalog
                .clear_dependencies(&DependencyIdentity::CompositeColumn(self.0, column.clone()));
        }
        catalog.renamed_relations.insert(name);
        Ok(())
    }
}
