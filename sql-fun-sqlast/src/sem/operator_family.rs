//! PostgreSQL operator families and their effective membership.

mod alter;
mod drop;
mod member;
mod removal;
mod seed;

pub use self::{alter::AlterOperatorFamily, drop::DropOperatorFamily};
pub(crate) use self::{
    member::resolve_family_member, removal::FamilyRemoval, seed::load as load_operator_families,
};
use crate::sem::OperatorClassId;

use std::{collections::HashMap, sync::Arc};

use crate::{
    ast::{CreateOperatorFamily as Syntax, Name},
    catalog_objects::OperatorClass,
    context::{BaseParseContext, ParseContext},
    names::{FullName, OperatorName},
    sem::{
        AccessMethodKind, AnalysisError, AnalysisProblem, OperatorIdentity, TypeReference,
        search_path::{postgres_creation_schema, search_schemas},
    },
};

/// Schema-qualified family name scoped to one index method.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OperatorFamilyKey {
    name: FullName,
    method: String,
}

impl OperatorFamilyKey {
    /// The schema-qualified name of the operator family.
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// The index access method of the operator family.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// Create an exact key from a schema-qualified name and method.
    pub fn new(name: FullName, method: &str) -> Self {
        Self {
            name,
            method: method.to_owned(),
        }
    }

    pub(crate) fn resolve(
        name: &Name,
        method: &str,
        context: &impl BaseParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let name = FullName::from_ast_name(name)?;
        if name.catalog().is_some() {
            return Ok(None);
        }
        let exists = |name| {
            let key = Self::new(name, method);
            context.operator_family(&key).map(|_| key)
        };
        if name.schema().is_some() {
            return Ok(exists(name));
        }
        Ok(search_schemas(context, false)
            .iter()
            .filter(|schema| !schema.as_str().starts_with("pg_temp_"))
            .find_map(|schema| exists(name.replace_schema(schema))))
    }
}

/// Complete family state published by a schema layer.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub struct OperatorFamily {
    key: OperatorFamilyKey,
    members: HashMap<FamilySlot, FamilyMember>,
}

impl OperatorFamily {
    /// Exact identity of this family.
    pub const fn key(&self) -> &OperatorFamilyKey {
        &self.key
    }

    pub(crate) fn bind_class_members(&mut self, name: &FullName, id: OperatorClassId) {
        for member in self.members.values_mut() {
            if matches!(&member.owner, MemberOwner::Class(owner) if owner.as_ref() == name) {
                member.owner = MemberOwner::BoundClass(id);
            }
        }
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
            if let MemberObject::Operator(name) = &mut member.object
                && name == old
            {
                name.clone_from(new);
            }
        }
    }

    /// All effective slots, regardless of class ownership.
    pub fn members(&self) -> impl Iterator<Item = OperatorFamilyMember<'_>> {
        self.members
            .iter()
            .map(|(slot, member)| OperatorFamilyMember { slot, member })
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
                && match &member.owner {
                    MemberOwner::Class(owner) => **owner == name && class.id().is_none(),
                    MemberOwner::BoundClass(id) => class.id() == Some(*id),
                    _ => false,
                }
            {
                Some(OperatorFamilyMember { slot, member })
            } else {
                None
            }
        })
    }

    /// Whether every member has explicit ownership information.
    pub fn has_complete_ownership(&self) -> bool {
        self.members
            .values()
            .all(|member| member.owner != MemberOwner::Builtin)
    }

    pub(crate) fn new(key: OperatorFamilyKey) -> Self {
        Self {
            key,
            members: HashMap::new(),
        }
    }

    pub(crate) fn is_system_required(&self) -> bool {
        // A whole-family drop also removes its slots. Extracted user families
        // can share the seed catalog, but cannot own bootstrap slots.
        self.members
            .values()
            .any(|member| matches!(member.owner, MemberOwner::Builtin))
    }

    /// PostgreSQL operator slots use the operator's declared operand types.
    /// Concrete expression types never replace polymorphic keys here.
    pub(crate) fn operator_members(
        &self,
    ) -> impl Iterator<Item = (OperatorIdentity, Option<i32>)> + '_ {
        self.members.iter().filter_map(|(slot, member)| {
            let MemberObject::Operator(name) = &member.object else {
                return None;
            };
            let search = if member.order_family.is_none() {
                Some(slot.number)
            } else {
                None
            };
            Some((
                OperatorIdentity::bound(name, Some(&slot.left), &slot.right),
                search,
            ))
        })
    }

    pub(crate) fn publish_validated_member(&mut self, slot: FamilySlot, member: FamilyMember) {
        self.members.insert(slot, member);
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
        let input_ref = Arc::new(input.clone());
        let slot = FamilySlot {
            kind: MemberKind::Operator,
            number: strategy.0,
            left: Arc::clone(&input_ref),
            right: input_ref,
        };
        let MemberObject::Operator(name) = &self.members.get(&slot)?.object else {
            return None;
        };
        Some(OperatorIdentity::from_signature(
            name.clone(),
            Some(input.clone()),
            input.clone(),
        ))
    }

    pub(crate) fn insert(&mut self, slot: FamilySlot, member: FamilyMember) -> Result<(), String> {
        if let Some(existing) = self.members.get(&slot) {
            let occupied = match &existing.object {
                MemberObject::Operator(operator) => operator.to_string(),
                MemberObject::Function(name) => name.to_string(),
            };
            return Err(format!(
                "{:?} slot {} for ({}, {}) is already occupied by {occupied}",
                slot.kind, slot.number, slot.left, slot.right
            ));
        }
        if let MemberObject::Operator(operator) = &member.object
            && self.members.iter().any(|(existing_slot, existing)| {
                matches!(&existing.object, MemberObject::Operator(other) if operator == other)
                    && slot.left == existing_slot.left
                    && slot.right == existing_slot.right
                    && member.order_family.is_some() == existing.order_family.is_some()
            })
        {
            return Err("operator already occupies a slot of the same purpose".to_owned());
        }
        self.members.insert(slot, member);
        Ok(())
    }
}

/// Operator strategy number in an index access method's family.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct OperatorFamilyStrategy(i32);

impl OperatorFamilyStrategy {
    const BTREE_LESS: Self = Self(1);
    pub(crate) const BTREE_EQUALITY: Self = Self(3);
    const BTREE_GREATER: Self = Self(5);
    pub(crate) const HASH_EQUALITY: Self = Self(1);

    pub(crate) const fn is_ordering(strategy: i32) -> bool {
        matches!(Self(strategy), Self::BTREE_LESS | Self::BTREE_GREATER)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum MemberKind {
    Operator,
    Function,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct FamilySlot {
    kind: MemberKind,
    number: i32,
    left: Arc<TypeReference>,
    right: Arc<TypeReference>,
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct FamilyMember {
    object: MemberObject,
    order_family: Option<Box<OperatorFamilyKey>>,
    owner: MemberOwner,
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) enum MemberObject {
    Operator(OperatorName),
    Function(FullName),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum MemberOwner {
    Builtin,
    Family,
    Loose,
    Class(Box<FullName>),
    BoundClass(OperatorClassId),
}

pub(crate) fn report_family_problem(
    context: &mut impl ParseContext,
    message: impl Into<String>,
) -> Result<(), AnalysisError> {
    context.report_analysis_problem(AnalysisProblem::invalid_operator_family_declaration(
        message.into(),
    ))
}

pub(crate) fn require_index_method(
    method: &str,
    context: &mut impl ParseContext,
) -> Result<bool, AnalysisError> {
    match context.access_method(method) {
        Some(definition) if definition.kind() == AccessMethodKind::Index => Ok(true),
        Some(_) => {
            report_family_problem(
                context,
                format!("access method {method:?} is not of type INDEX"),
            )?;
            Ok(false)
        }
        None => {
            report_family_problem(context, format!("access method {method:?} does not exist"))?;
            Ok(false)
        }
    }
}

pub(crate) fn creation_name(
    name: &Name,
    context: &mut impl ParseContext,
) -> Result<Option<FullName>, AnalysisError> {
    let name = FullName::from_ast_name(name)?;
    if name.catalog().is_some() {
        report_family_problem(context, "cross-database operator family or class reference")?;
        return Ok(None);
    }
    if let Some(schema) = postgres_creation_schema(context, name.schema()) {
        return Ok(Some(name.replace_schema(&schema)));
    }
    let problem = name.schema().map_or_else(
        || "no schema selected for operator family or class creation".to_owned(),
        |schema| format!("schema {schema} does not exist"),
    );
    report_family_problem(context, problem)?;
    Ok(None)
}

/// An analyzed standalone operator family declaration.
#[derive(Clone, Debug)]
pub struct CreateOperatorFamily {
    definition: Option<OperatorFamily>,
}

impl CreateOperatorFamily {
    /// Definition supplied by an applicable declaration.
    pub const fn definition(&self) -> Option<&OperatorFamily> {
        self.definition.as_ref()
    }

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let method = syntax.access_method();
        if !require_index_method(method, context)? {
            return Ok(Self { definition: None });
        }
        let Some(name) = creation_name(syntax.name(), context)? else {
            return Ok(Self { definition: None });
        };
        let key = OperatorFamilyKey::new(name, method);
        if context.operator_family(&key).is_some() {
            report_family_problem(
                context,
                format!(
                    "operator family {} already exists for access method {method:?}",
                    key.name
                ),
            )?;
            return Ok(Self { definition: None });
        }
        Ok(Self {
            definition: Some(OperatorFamily::new(key)),
        })
    }

    pub(crate) fn apply<C: ParseContext>(&self, context: C) -> C {
        if let Some(definition) = self.definition() {
            context.publish_operator_family(definition)
        } else {
            context
        }
    }
}

/// Borrowed view of an operator family slot.
pub struct OperatorFamilyMember<'a> {
    slot: &'a FamilySlot,
    member: &'a FamilyMember,
}

impl OperatorFamilyMember<'_> {
    /// Strategy or support number.
    pub const fn number(&self) -> i32 {
        self.slot.number
    }
    /// Whether this slot holds a strategy operator.
    pub const fn is_operator(&self) -> bool {
        matches!(self.slot.kind, MemberKind::Operator)
    }
    /// Left slot type.
    pub fn left(&self) -> &TypeReference {
        &self.slot.left
    }
    /// Right slot type.
    pub fn right(&self) -> &TypeReference {
        &self.slot.right
    }
    /// Object name, if valid.
    pub fn name(&self) -> Option<FullName> {
        match &self.member.object {
            MemberObject::Operator(name) => name.full_name(),
            MemberObject::Function(name) => Some(name.clone()),
        }
    }
    /// Ordering family for an ordering operator.
    pub fn order_family(&self) -> Option<&OperatorFamilyKey> {
        self.member.order_family.as_deref()
    }
}
