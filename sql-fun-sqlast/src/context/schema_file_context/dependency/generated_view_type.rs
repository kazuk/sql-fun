use crate::{
    context::{
        SchemaFileContext, ViewInfoRead,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    sem::{AnalysisError, ViewId},
};

#[derive(Debug)]
pub struct GeneratedViewType(ViewId);

impl GeneratedViewType {
    pub const fn new(view_id: ViewId) -> Self {
        Self(view_id)
    }
}

impl CatalogDependent for GeneratedViewType {
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        source.removes_view(self.0)
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if ViewInfoRead::get_view_by_id(context, self.0).is_none() || source.removes_view(self.0) {
            return Ok(());
        }
        todo!(
            "remove generated type through its owning view when the owner must also be removed (#1197)"
        )
    }
}
