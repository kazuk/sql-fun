#[cfg(test)]
use crate::context::OperatorFamilyCatalog;
use crate::{
    catalog_objects::{OperatorClass, OperatorFamily},
    context::{
        DeletedCatalogBinding, FrozenCatalogAccess, OperatorFamilyBinding, type_info::TypeMap,
    },
    names::FullName,
    sem::{
        AnalysisError, DropOperatorFamily, OperatorClassDefinition, OperatorClassId,
        OperatorFamily as FamilyDefinition, OperatorFamilyId, OperatorFamilyKey, OperatorIdentity,
        TypeReference,
    },
};

/// One search strategy in a method-qualified operator family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchRegistration<'a>(&'a OperatorFamilyKey, i32);

impl<'a> SearchRegistration<'a> {
    /// Construct a registration from a catalog entry.
    pub const fn new(family: &'a OperatorFamilyKey, strategy: i32) -> Self {
        Self(family, strategy)
    }

    /// The registered family and index access method.
    pub const fn family(&self) -> &'a OperatorFamilyKey {
        self.0
    }

    /// The strategy number interpreted by this access method.
    pub const fn strategy(&self) -> i32 {
        self.1
    }
}

/// A dependency on a declaration can exist for either operator purpose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperatorRegistration<'a> {
    /// A strategy available for searching.
    Search(SearchRegistration<'a>),
    /// An ordering member participates in catalog changes only.
    Ordering(&'a OperatorFamilyKey),
}

impl<'a> OperatorRegistration<'a> {
    /// The owning family, independent of search eligibility.
    pub const fn family(&self) -> &'a OperatorFamilyKey {
        match self {
            Self::Search(entry) => entry.family(),
            Self::Ordering(key) => key,
        }
    }
}

/// Retain each slot's original key for both insertion and removal. A copied
/// extraction may still refer to a type by name when project SQL binds it.
#[derive(Clone, Debug, Default)]
pub(super) struct RegistrationIndex(
    std::collections::HashMap<OperatorIdentity, Vec<(OperatorFamilyKey, Option<i32>)>>,
);

impl RegistrationIndex {
    pub(super) fn insert(&mut self, family: &OperatorFamily) {
        for (operator, strategy) in family.operator_members() {
            self.0
                .entry(operator)
                .or_default()
                .push((family.key().clone(), strategy));
        }
    }

    pub(super) fn remove(&mut self, family: &OperatorFamily) {
        for (operator, _) in family.operator_members() {
            if let std::collections::hash_map::Entry::Occupied(mut entry) = self.0.entry(operator) {
                entry
                    .get_mut()
                    .retain(|(registered, _)| registered != family.key());
                if entry.get().is_empty() {
                    entry.remove();
                }
            }
        }
    }

    // The loader and DDL can independently bind either side of a cross-type
    // slot. Probe the exact name and ID representations, at most four keys.
    fn operand_keys(types: &TypeMap, ty: &TypeReference) -> impl Iterator<Item = TypeReference> {
        let bound = types.bind(ty.clone());
        let named = if let TypeReference::Bound(reference) = &bound
            && let Some((name, _)) = types.declaration(reference.id())
        {
            Some(TypeReference::concrete_type_ref(name, reference.is_array()))
        } else {
            None
        };
        std::iter::once(bound).chain(named)
    }

    pub(super) fn get(
        &self,
        types: &TypeMap,
        operator: &OperatorIdentity,
    ) -> Vec<OperatorRegistration<'_>> {
        let operands = operator.operands();
        let Some(left) = operands.left() else {
            return Vec::new();
        };
        let mut matches = Vec::new();
        for lhs in Self::operand_keys(types, left) {
            for rhs in Self::operand_keys(types, operands.right()) {
                let key = OperatorIdentity::bound(operator.name(), Some(&lhs), &rhs);
                if let Some(entries) = self.0.get(&key) {
                    matches.extend(entries.iter().map(|(family, strategy)| match strategy {
                        Some(number) => {
                            OperatorRegistration::Search(SearchRegistration::new(family, *number))
                        }
                        None => OperatorRegistration::Ordering(family),
                    }));
                }
            }
        }
        matches
    }
}

/// Read access to the effective operator family catalog.
pub trait OperatorFamilyInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_operator_families(&self, access: FrozenCatalogAccess)
    -> Option<&OperatorFamilyCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_operator_family_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&OperatorFamilyBinding>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_operator_family_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, OperatorFamilyBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_operator_family_key(
        &self,
        access: FrozenCatalogAccess,
        id: OperatorFamilyId,
    ) -> Option<&String>;

    /// All registrations for one declaration, including ordering-only members.
    fn operator_registrations(&self, operator: &OperatorIdentity) -> Vec<OperatorRegistration<'_>>;

    /// Read an immutable class from the master catalog by its qualified key.
    fn master_operator_class(&self, _name: &FullName, _method: &str) -> Option<&OperatorClass>;

    /// Resolve an operator class to the identity of its declaration.
    fn operator_class_id(&self, name: &FullName, method: &str) -> Option<OperatorClassId>;

    /// Read the effective definition of one operator class declaration.
    fn operator_class_by_id(&self, id: OperatorClassId) -> Option<&OperatorClass>;

    /// Default class candidates for one method and input type.
    fn operator_class_defaults(&self, _method: &str, _input: &TypeReference)
    -> Vec<&OperatorClass>;

    /// Class candidates belonging to one method-qualified family.
    fn operator_family_classes(&self, _key: &OperatorFamilyKey) -> Vec<&OperatorClass>;

    /// Class selected for member ownership in this family and exact input type.
    fn operator_class_for_family_type(
        &self,
        _key: &OperatorFamilyKey,
        _typ: &TypeReference,
    ) -> Option<&OperatorClass>;

    /// Whether the effective catalog has a default class for the method and input type.
    fn has_default_operator_class(&self, _method: &str, _typ: &TypeReference) -> bool;

    /// Read a family by exact identity.
    fn operator_family(&self, _key: &OperatorFamilyKey) -> Option<&OperatorFamily>;

    /// Resolve a family key to the identity of its declaration.
    fn operator_family_id(&self, key: &OperatorFamilyKey) -> Option<OperatorFamilyId>;

    /// Read a family by its declaration identity.
    fn operator_family_by_id(&self, id: OperatorFamilyId) -> Option<&OperatorFamily>;
}

/// Write access to the current schema layer's operator family catalog.
pub trait OperatorFamilyInfoWrite: Sized {
    /// Apply a validated DROP OPERATOR FAMILY.
    fn apply_drop_operator_family(self, drop: &DropOperatorFamily) -> Result<Self, AnalysisError>;

    /// Publish a validated class and its associated family snapshot together.
    fn publish_operator_class(
        self,
        class: &OperatorClassDefinition,
        family: &FamilyDefinition,
    ) -> Self;

    /// Publish a validated complete family snapshot.
    fn publish_operator_family(self, family: &FamilyDefinition) -> Self;
}
