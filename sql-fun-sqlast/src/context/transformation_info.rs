use crate::sem::{TransformDefinition, TransformIdentity};

/// Read PostgreSQL transforms by canonical data type and language.
pub trait TransformationInfoRead {
    /// Look up a validated definition in the effective catalog.
    fn transformation(&self, _identity: &TransformIdentity) -> Option<&TransformDefinition> {
        None
    }
}

/// Register PostgreSQL transforms in a writable catalog layer.
pub trait TransformationInfoWrite: Sized {
    /// Publish a validated transform and its dependencies.
    fn register_transformation(self, definition: &TransformDefinition) -> Self;
}
