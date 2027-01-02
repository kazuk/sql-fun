use crate::{
    context::{CatalogLayerAccess, OperatorClassBinding},
    error::AnalysisError,
    sem::{DropOperatorClass, OperatorClassId},
};

/// Apply validated changes to this catalog component.
pub trait OperatorClassInfoWrite: Sized {
    /// Apply a validated DROP OPERATOR CLASS.
    fn apply_drop_operator_class(self, drop: &DropOperatorClass) -> Result<Self, AnalysisError>;
}

/// Read operator class bindings.
pub trait OperatorClassInfoRead {
    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn operator_class_binding(
        &self,
        access: CatalogLayerAccess,
        key: &String,
    ) -> Option<&OperatorClassBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn operator_class_key(
        &self,
        access: CatalogLayerAccess,
        id: OperatorClassId,
    ) -> Option<&String>;
}
