use crate::{
    catalog_objects::Operator,
    names::OperatorName,
    sem::{OperatorId, OperatorIdentity, OperatorKind, OperatorLinks},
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
pub trait OperatorInfoRead {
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
    fn operator_is_system_required(&self, _identity: &OperatorIdentity) -> bool {
        false
    }

    /// Read declaration links for an exact signature, including an operator shell.
    fn operator_links(&self, _identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        None
    }

    /// A catalog guarantee that the operator returns a non-null value when
    /// both operands are non-null. Strictness alone does not provide this.
    /// `None` means no guarantee is available, including custom implementations.
    fn operator_result_is_not_null(&self, _name: &OperatorName) -> Option<bool> {
        None
    }

    /// Read an exact catalog identity, without search-path expansion.
    /// Use `BaseParseContext::get_operator` to resolve SQL references.
    fn get_operator_op(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator>;
}
