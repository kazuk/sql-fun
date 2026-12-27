use crate::{
    catalog_objects::Transform,
    sem::{TransformDefinition, TransformIdentity},
};

/// Read PostgreSQL transforms by canonical data type and language.
pub trait TransformationInfoRead {
    /// Look up an installed transform in the effective catalog.
    fn transformation(&self, _identity: &TransformIdentity) -> Option<&Transform> {
        None
    }
}

/// Register PostgreSQL transforms in a writable catalog layer.
pub trait TransformationInfoWrite: Sized {
    /// Publish a validated transform and its dependencies.
    fn register_transformation(self, definition: &TransformDefinition) -> Self;
}
