use crate::sem::{OperatorClassId, SourcePathWithSpan};
use std::collections::HashMap;

use crate::{
    context::{
        BaseParseContext, OperatorFamilyInfoRead, SchemaFileContext, dependency::DependencyIdentity,
    },
    names::FullName,
    sem::{
        AnalysisError, CascadeRemoval, CascadeTarget, OperatorIdentity,
        operator_family::{
            FamilySlot, MemberObject, MemberOwner, OperatorFamily, OperatorFamilyKey,
        },
    },
};

#[derive(Clone, Debug)]
pub(crate) struct FamilyRemoval {
    family: OperatorFamilyKey,
    operator: OperatorIdentity,
    slots: Vec<FamilySlot>,
    classes: Vec<DependencyIdentity>,
}

impl CascadeRemoval for FamilyRemoval {
    fn target(&self) -> CascadeTarget {
        CascadeTarget::OperatorFamily(self.family.clone(), Box::new(self.operator.clone()))
    }

    fn restrict_problem(
        &self,
        _name: Option<&FullName>,
        context: &dyn BaseParseContext,
    ) -> Option<String> {
        self.classes.first().map(|class| match class {
            DependencyIdentity::OperatorClass(name, _) => {
                format!("operator class {name} depends on the operator")
            }
            DependencyIdentity::BoundOperatorClass(id) => match context.operator_class_by_id(*id) {
                Some(class) => format!(
                    "operator class {} depends on the operator",
                    class.qualified_name()
                ),
                None => "an operator class depends on the operator".to_owned(),
            },
            _ => unreachable!("family removal only records operator class identities"),
        })
    }

    fn operator_class_dependencies(&self) -> &[DependencyIdentity] {
        &self.classes
    }

    fn clone_box(&self) -> Box<dyn CascadeRemoval> {
        Box::new(self.clone())
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let Some(mut family) = context.operator_family(&self.family).cloned() else {
            return AnalysisError::raise_unexpected_input(
                "dependent operator family missing from catalog",
            );
        };
        for slot in &self.slots {
            family.members.remove(slot);
        }
        context.apply_operator_family_removal(&family, &self.classes, source);
        Ok(())
    }
}

impl FamilyRemoval {
    pub(crate) const fn operator(&self) -> &OperatorIdentity {
        &self.operator
    }
}

impl OperatorFamily {
    pub(crate) fn remove_class_members(&mut self, class: &FullName, id: Option<OperatorClassId>) {
        self.members.retain(|_, member| match &member.owner {
            MemberOwner::Class(owner) => id.is_some() || owner.as_ref() != class,
            MemberOwner::BoundClass(owner) => id != Some(*owner),
            _ => true,
        });
    }

    pub(crate) fn sort_families(&self) -> impl Iterator<Item = &OperatorFamilyKey> {
        self.members
            .values()
            .filter_map(|member| member.order_family.as_deref())
    }

    pub(crate) fn remove_sort_members(&mut self, sort_family: &OperatorFamilyKey) {
        self.members
            .retain(|_, member| member.order_family.as_deref() != Some(sort_family));
    }

    pub(crate) fn removal_registrations(&self) -> Vec<FamilyRemoval> {
        let mut by_operator = HashMap::new();
        let mut by_class: HashMap<DependencyIdentity, Vec<&FamilySlot>> = HashMap::new();
        for (slot, member) in &self.members {
            let class = match &member.owner {
                MemberOwner::Class(name) => Some(DependencyIdentity::OperatorClass(
                    name.as_ref().clone(),
                    self.key.method().to_owned(),
                )),
                MemberOwner::BoundClass(id) => Some(DependencyIdentity::BoundOperatorClass(*id)),
                _ => None,
            };
            if let Some(class) = &class {
                by_class.entry(class.clone()).or_default().push(slot);
            }
            let MemberObject::Operator(name) = &member.object else {
                continue;
            };
            let operator = OperatorIdentity::bound(name, Some(&slot.left), &slot.right);
            let registration =
                by_operator
                    .entry(operator.clone())
                    .or_insert_with(|| FamilyRemoval {
                        family: self.key.clone(),
                        operator,
                        slots: Vec::new(),
                        classes: Vec::new(),
                    });
            if let Some(class) = class {
                if !registration.classes.contains(&class) {
                    registration.classes.push(class);
                }
            } else {
                registration.slots.push(slot.clone());
            }
        }
        for removal in by_operator.values_mut() {
            for class in &removal.classes {
                if let Some(slots) = by_class.get(class) {
                    removal
                        .slots
                        .extend(slots.iter().map(|slot| (*slot).clone()));
                }
            }
        }
        by_operator.into_values().collect()
    }
}
