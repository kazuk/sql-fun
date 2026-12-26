use crate::sem::{
    OperatorClassDefinition, OperatorFamily, OperatorFamilyKey, OperatorIdentity, TypeReference,
};

/// Derived from the same family snapshots as the forward catalog.
/// A schema layer masks inherited entries whenever it owns the family key.
#[derive(Clone, Debug, Default)]
pub(super) struct SearchIndex(
    std::collections::HashMap<OperatorIdentity, Vec<(OperatorFamilyKey, i32)>>,
);

impl SearchIndex {
    pub(super) fn insert(&mut self, key: &OperatorFamilyKey, family: &OperatorFamily) {
        for (operator, strategy) in family.search_members() {
            self.0
                .entry(operator)
                .or_default()
                .push((key.clone(), strategy));
        }
    }

    pub(super) fn remove(&mut self, key: &OperatorFamilyKey, family: &OperatorFamily) {
        for (operator, _) in family.search_members() {
            if let std::collections::hash_map::Entry::Occupied(mut entry) = self.0.entry(operator) {
                entry.get_mut().retain(|(registered, _)| registered != key);
                if entry.get().is_empty() {
                    entry.remove();
                }
            }
        }
    }

    pub(super) fn get(&self, operator: &OperatorIdentity) -> Vec<(&OperatorFamilyKey, i32)> {
        self.0
            .get(operator)
            .into_iter()
            .flatten()
            .map(|(key, strategy)| (key, *strategy))
            .collect()
    }
}

/// Read access to the effective operator family catalog.
pub trait OperatorFamilyInfoRead {
    /// Search entries for one bound declaration in the effective catalog.
    fn operator_search_members(
        &self,
        _operator: &crate::sem::OperatorIdentity,
    ) -> Vec<(&crate::sem::OperatorFamilyKey, i32)> {
        Vec::new()
    }

    /// Families visible in the effective catalog snapshot.
    fn operator_families(&self) -> Vec<&OperatorFamily> {
        Vec::new()
    }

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
