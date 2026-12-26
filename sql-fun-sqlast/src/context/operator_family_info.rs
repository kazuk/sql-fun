use crate::{
    context::type_info::TypeMap,
    sem::{
        OperatorClassDefinition, OperatorFamily, OperatorFamilyKey, OperatorIdentity, TypeReference,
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

/// Derived from the same family snapshots as the forward catalog.
/// A schema layer masks inherited entries whenever it owns the family key.
#[derive(Clone, Debug, Default)]
pub(super) struct SearchIndex(
    std::collections::HashMap<OperatorIdentity, Vec<(OperatorFamilyKey, i32)>>,
);

impl SearchIndex {
    // Use the same catalog identities on both sides of a lookup, including
    // symbolic declaration types for which the catalog has a nominal ID.
    fn key(types: &TypeMap, operator: &OperatorIdentity) -> OperatorIdentity {
        let operands = operator.operands();
        OperatorIdentity::from_signature(
            operator.name().clone(),
            operands.left().map(|ty| types.bind(ty.clone())),
            types.bind(operands.right().clone()),
        )
    }

    pub(super) fn insert(&mut self, types: &TypeMap, family: &OperatorFamily) {
        for (operator, strategy) in family.search_members() {
            self.0
                .entry(Self::key(types, &operator))
                .or_default()
                .push((family.key().clone(), strategy));
        }
    }

    pub(super) fn remove(&mut self, types: &TypeMap, family: &OperatorFamily) {
        for (operator, _) in family.search_members() {
            if let std::collections::hash_map::Entry::Occupied(mut entry) =
                self.0.entry(Self::key(types, &operator))
            {
                entry
                    .get_mut()
                    .retain(|(registered, _)| registered != family.key());
                if entry.get().is_empty() {
                    entry.remove();
                }
            }
        }
    }

    pub(super) fn get(
        &self,
        types: &TypeMap,
        operator: &OperatorIdentity,
    ) -> Vec<SearchRegistration<'_>> {
        self.0
            .get(&Self::key(types, operator))
            .into_iter()
            .flatten()
            .map(|(key, strategy)| SearchRegistration::new(key, *strategy))
            .collect()
    }
}

/// Read access to the effective operator family catalog.
pub trait OperatorFamilyInfoRead {
    /// Search entries for one bound declaration in the effective catalog.
    fn operator_search_members(&self, operator: &OperatorIdentity) -> Vec<SearchRegistration<'_>>;

    /// Definitions of operator classes in the effective catalog.
    fn operator_classes(&self) -> Vec<&OperatorClassDefinition> {
        Vec::new()
    }

    /// Class selected for member ownership in this family and exact input type.
    fn operator_class_for_family_type(
        &self,
        _key: &OperatorFamilyKey,
        _typ: &TypeReference,
    ) -> Option<&OperatorClassDefinition> {
        None
    }

    /// Whether the effective catalog has a default class for the method and input type.
    fn has_default_operator_class(&self, _method: &str, _typ: &TypeReference) -> bool {
        false
    }

    /// Read a family by exact identity.
    fn operator_family(&self, _key: &OperatorFamilyKey) -> Option<&OperatorFamily> {
        None
    }
}

/// Write access to the current schema layer's operator family catalog.
pub trait OperatorFamilyInfoWrite: Sized {
    /// Publish a validated class and its associated family snapshot together.
    fn publish_operator_class(
        self,
        class: &OperatorClassDefinition,
        family: &OperatorFamily,
    ) -> Self;

    /// Publish a validated complete family snapshot.
    fn publish_operator_family(self, family: &OperatorFamily) -> Self;
}
