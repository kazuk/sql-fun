#[cfg(test)]
use crate::context::OperatorCatalog;
use crate::{
    catalog_objects::Operator,
    context::{
        DeletedCatalogBinding, FrozenCatalogAccess, OperatorRecord, OperatorSignatureVisitor,
        SearchPathRead,
    },
    error::AnalysisError,
    names::OperatorName,
    sem::{
        AlterOperator, CreateOperator, DropOperator, OperatorId, OperatorIdentity, OperatorKind,
        OperatorLinks, expand_operator_search_path,
    },
};

// The immutable provider groups overloads by name rather than storing one
// catalog binding per overload. This index assigns IDs once when those groups
// are loaded and supports reverse lookup without copying their definitions.
// LayeredCatalogMap overlays a frozen provider and cannot serve as that
// provider without duplicating its groups. Mutable layers use it instead;
// when an overload is materialized, its record retains the provider ID.
#[derive(Clone, Debug, Default)]
pub(crate) struct OperatorIdentities {
    by_signature: std::collections::HashMap<OperatorIdentity, OperatorId>,
    by_id: std::collections::HashMap<OperatorId, OperatorIdentity>,
}

impl OperatorIdentities {
    pub(crate) fn insert(&mut self, identity: OperatorIdentity) -> OperatorId {
        let id = OperatorId::allocate();
        self.by_signature.insert(identity.clone(), id);
        self.by_id.insert(id, identity);
        id
    }

    pub(crate) fn id(&self, identity: &OperatorIdentity) -> Option<OperatorId> {
        self.by_signature.get(identity).copied()
    }

    pub(crate) fn signature(&self, id: OperatorId) -> Option<OperatorIdentity> {
        self.by_id.get(&id).cloned()
    }
}

/// get operator definition
pub trait OperatorInfoRead: SearchPathRead {
    /// Look up an operator through the effective routine search path.
    /// Qualified names are looked up directly without selecting another schema.
    fn get_operator(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator> {
        expand_operator_search_path(self, name, |key| self.get_operator_op(key, kind))
    }

    /// Retain the exact catalog identity selected for an operator reference.
    fn resolve_operator_name(
        &self,
        name: &OperatorName,
        kind: OperatorKind,
    ) -> Option<OperatorName> {
        expand_operator_search_path(self, name, |key| {
            self.get_operator_op(key, kind)?;
            Some(key.clone())
        })
    }

    /// Non-null result guarantee for the operator selected by name resolution.
    fn resolved_operator_result_is_not_null(&self, name: &OperatorName) -> Option<bool> {
        let name = self.resolve_operator_name(name, OperatorKind::Binary)?;
        self.operator_result_is_not_null(&name)
    }

    #[cfg(test)]
    #[doc(hidden)]
    fn test_operators(&self, access: FrozenCatalogAccess) -> Option<&OperatorCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_operator_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&OperatorRecord>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_operator_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorRecord>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_operator_key(&self, access: FrozenCatalogAccess, id: OperatorId) -> Option<&String>;

    #[doc(hidden)]
    fn frozen_operator_shells(
        &self,
        access: FrozenCatalogAccess,
        name: &OperatorName,
    ) -> &[OperatorIdentity];

    /// Enumerate operator signatures supplied by this layer.
    fn local_operators(&self, _visit: &mut OperatorSignatureVisitor<'_>);

    /// Resolve an exact operator signature to its declaration identity.
    fn operator_id(&self, identity: &OperatorIdentity) -> Option<OperatorId>;

    /// Read the effective signature of an operator declaration.
    fn operator_by_id(&self, id: OperatorId) -> Option<OperatorIdentity>;

    /// Whether an identified operator is required by the system catalog.
    fn operator_id_is_system_required(&self, id: OperatorId) -> bool {
        self.operator_by_id(id)
            .is_some_and(|identity| self.operator_is_system_required(&identity))
    }

    /// Whether the builtin catalog requires this exact operator.
    fn operator_is_system_required(&self, _identity: &OperatorIdentity) -> bool;

    /// Read declaration links for an exact signature, including an operator shell.
    fn operator_links(&self, _identity: &OperatorIdentity) -> Option<&OperatorLinks>;

    /// A catalog guarantee that the operator returns a non-null value when
    /// both operands are non-null. Strictness alone does not provide this.
    /// `None` means no guarantee is available, including custom implementations.
    fn operator_result_is_not_null(&self, _name: &OperatorName) -> Option<bool>;

    /// Read an exact catalog identity, without search-path expansion.
    /// Use `BaseParseContext::get_operator` to resolve SQL references.
    fn get_operator_op(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator>;
}

/// Apply validated operator catalog statements.
pub trait OperatorInfoWrite: Sized {
    /// Publish an analyzed operator declaration.
    ///
    /// # Errors
    /// Returns an error when the context cannot publish an applicable declaration.
    fn apply_create_operator(self, statement: &CreateOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_create_operator(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_create_operator(
        self,
        statement: &CreateOperator,
    ) -> Result<Self, AnalysisError>;

    /// Apply a validated DROP OPERATOR statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply an applicable statement.
    fn apply_drop_operator(self, statement: &DropOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_drop_operator(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_drop_operator(self, statement: &DropOperator)
    -> Result<Self, AnalysisError>;

    /// Apply a validated ALTER OPERATOR SET statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply a valid statement.
    fn apply_alter_operator(self, statement: &AlterOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_alter_operator(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_alter_operator(
        self,
        statement: &AlterOperator,
    ) -> Result<Self, AnalysisError>;
}
