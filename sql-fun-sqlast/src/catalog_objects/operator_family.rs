mod removal;

use std::collections::HashMap;

use crate::{
    names::FullName,
    sem::{OperatorClassId, OperatorId},
};

use crate::{
    catalog_objects::OperatorClass,
    context::ParseContext,
    names::OperatorName,
    sem::{
        FamilyMember, FamilySlot, MemberObject, MemberOwner, OperatorFamily as FamilyDefinition,
        OperatorFamilyKey, OperatorFamilyMember, OperatorFamilyStrategy, OperatorIdentity,
        TypeReference,
    },
};

/// An installed operator family and its effective member bindings.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub struct OperatorFamily {
    key: OperatorFamilyKey,
    members: HashMap<FamilySlot, FamilyMember>,
}

impl OperatorFamily {
    pub(crate) fn from_definition(
        definition: &FamilyDefinition,
        context: &impl ParseContext,
    ) -> Self {
        let (key, members) = definition.parts();
        let mut family = Self {
            key: key.clone(),
            members: members.clone(),
        };
        family.bind_classes(&|name| context.operator_class_id(name, key.method()));
        family
    }

    pub(crate) fn from_seed(definition: FamilyDefinition) -> Self {
        let (key, members) = definition.into_parts();
        Self { key, members }
    }

    pub(crate) fn bind_classes(&mut self, resolve: &impl Fn(&FullName) -> Option<OperatorClassId>) {
        for member in self.members.values_mut() {
            member.bind_class(resolve);
        }
    }

    pub(crate) fn bind_operators(
        &mut self,
        resolve: &impl Fn(&OperatorIdentity) -> Option<OperatorId>,
    ) {
        for (slot, member) in &mut self.members {
            if let MemberObject::Operator(name, _) = member.object() {
                let signature = OperatorIdentity::bound(name, Some(slot.left()), slot.right());
                member.bind_operator(resolve(&signature));
            }
        }
    }

    pub(crate) fn snapshot_for_ddl(&self) -> FamilyDefinition {
        FamilyDefinition::from_parts(self.key.clone(), self.members.clone())
    }

    /// Exact identity of this family.
    pub const fn key(&self) -> &OperatorFamilyKey {
        &self.key
    }

    pub(crate) fn remove_slots(&mut self, slots: &[FamilySlot]) {
        for slot in slots {
            self.members.remove(slot);
        }
    }

    pub(crate) fn rekey(&mut self, key: OperatorFamilyKey) {
        self.key = key;
    }

    pub(crate) fn rename_member_operator(&mut self, old: &OperatorName, new: &OperatorName) {
        for member in self.members.values_mut() {
            member.rename_operator(old, new);
        }
    }

    pub(crate) fn rename_sort_family(&mut self, old: &OperatorFamilyKey, new: &OperatorFamilyKey) {
        for member in self.members.values_mut() {
            member.rename_sort_family(old, new);
        }
    }

    /// All effective slots, regardless of class ownership.
    pub fn members(&self) -> impl Iterator<Item = OperatorFamilyMember<'_>> {
        self.members
            .iter()
            .map(|(slot, member)| OperatorFamilyMember::new(slot, member))
    }

    /// Members attributed to this exact class within its family.
    pub fn class_members<'a>(
        &'a self,
        class: &OperatorClass,
    ) -> impl Iterator<Item = OperatorFamilyMember<'a>> {
        let name = class.qualified_name();
        let matches_family = class.belongs_to(&self.key);
        self.members.iter().filter_map(move |(slot, member)| {
            if matches_family
                && match member.owner() {
                    MemberOwner::Class(owner) => **owner == name,
                    MemberOwner::BoundClass(id) => class.id() == Some(*id),
                    _ => false,
                }
            {
                Some(OperatorFamilyMember::new(slot, member))
            } else {
                None
            }
        })
    }

    /// Whether every member has explicit ownership information.
    pub fn has_complete_ownership(&self) -> bool {
        self.members
            .values()
            .all(|member| *member.owner() != MemberOwner::Builtin)
    }

    pub(crate) fn is_system_required(&self) -> bool {
        // A whole-family drop also removes its slots. Extracted user families
        // can share the seed catalog, but cannot own bootstrap slots.
        self.members
            .values()
            .any(|member| matches!(member.owner(), MemberOwner::Builtin))
    }

    /// PostgreSQL operator slots use the operator's declared operand types.
    /// Concrete expression types never replace polymorphic keys here.
    pub(crate) fn operator_members(
        &self,
    ) -> impl Iterator<Item = (OperatorIdentity, Option<i32>)> + '_ {
        self.members.iter().filter_map(|(slot, member)| {
            let MemberObject::Operator(name, _) = member.object() else {
                return None;
            };
            let search = if member.order_family().is_none() {
                Some(slot.number())
            } else {
                None
            };
            Some((
                OperatorIdentity::bound(name, Some(slot.left()), slot.right())
                    .with_id(member.operator_id()),
                search,
            ))
        })
    }

    #[cfg(test)]
    pub(crate) fn has_slot(&self, slot: &FamilySlot) -> bool {
        self.members.contains_key(slot)
    }

    #[cfg(test)]
    pub(crate) fn member_count(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn operator_at(
        &self,
        strategy: OperatorFamilyStrategy,
        input: &TypeReference,
    ) -> Option<OperatorIdentity> {
        let slot = FamilySlot::for_strategy(strategy, input);
        let member = self.members.get(&slot)?;
        let MemberObject::Operator(name, _) = member.object() else {
            return None;
        };
        Some(
            OperatorIdentity::from_signature(name.clone(), Some(input.clone()), input.clone())
                .with_id(member.operator_id()),
        )
    }
}
