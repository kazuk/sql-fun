use crate::{
    catalog_objects::OperatorClass,
    context::ParseContext,
    names::{FullName, OperatorName},
    sem::{
        FamilyRemoval, FamilySlot, OperatorClassId, OperatorFamily as FamilyDefinition,
        OperatorFamilyKey, OperatorFamilyMember, OperatorFamilyStrategy, OperatorIdentity,
        TypeReference,
    },
};

/// An installed operator family and its effective member bindings.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub struct OperatorFamily(FamilyDefinition);

impl OperatorFamily {
    pub(crate) fn from_definition(
        definition: &FamilyDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    pub(crate) const fn from_seed(definition: FamilyDefinition) -> Self {
        Self(definition)
    }

    pub(crate) fn snapshot_for_ddl(&self) -> FamilyDefinition {
        self.0.clone()
    }

    /// Exact identity of this family.
    pub const fn key(&self) -> &OperatorFamilyKey {
        self.0.key()
    }

    /// All effective slots, regardless of class ownership.
    pub fn members(&self) -> impl Iterator<Item = OperatorFamilyMember<'_>> {
        self.0.members()
    }

    /// Members attributed to this exact class within its family.
    pub fn class_members<'a>(
        &'a self,
        class: &OperatorClass,
    ) -> impl Iterator<Item = OperatorFamilyMember<'a>> {
        self.0.class_members(class)
    }

    /// Whether every member has explicit ownership information.
    pub fn has_complete_ownership(&self) -> bool {
        self.0.has_complete_ownership()
    }

    pub(crate) fn is_system_required(&self) -> bool {
        self.0.is_system_required()
    }

    pub(crate) fn operator_members(
        &self,
    ) -> impl Iterator<Item = (OperatorIdentity, Option<i32>)> + '_ {
        self.0.operator_members()
    }

    pub(crate) fn operator_at(
        &self,
        strategy: OperatorFamilyStrategy,
        input: &TypeReference,
    ) -> Option<OperatorIdentity> {
        self.0.operator_at(strategy, input)
    }

    pub(crate) fn sort_families(&self) -> impl Iterator<Item = &OperatorFamilyKey> {
        self.0.sort_families()
    }

    pub(crate) fn removal_registrations(&self) -> Vec<FamilyRemoval> {
        self.0.removal_registrations()
    }

    pub(crate) fn rekey(&mut self, key: OperatorFamilyKey) {
        self.0.rekey(key);
    }

    pub(crate) fn rename_member_operator(&mut self, old: &OperatorName, new: &OperatorName) {
        self.0.rename_member_operator(old, new);
    }

    pub(crate) fn remove_class_members(&mut self, class: &FullName, id: Option<OperatorClassId>) {
        self.0.remove_class_members(class, id);
    }

    pub(crate) fn remove_sort_members(&mut self, sort_family: &OperatorFamilyKey) {
        self.0.remove_sort_members(sort_family);
    }

    pub(crate) fn remove_slots(&mut self, slots: &[FamilySlot]) {
        self.0.remove_slots(slots);
    }

    #[cfg(test)]
    pub(crate) fn member_count(&self) -> usize {
        self.0.member_count()
    }

    #[cfg(test)]
    pub(crate) fn has_slot(&self, slot: &FamilySlot) -> bool {
        self.0.has_slot(slot)
    }
}
