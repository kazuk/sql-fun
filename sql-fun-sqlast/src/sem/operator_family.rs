//! PostgreSQL operator families and their effective membership.

mod alter;
mod drop;
mod member;
mod seed;

pub use self::{alter::AlterOperatorFamily, drop::DropOperatorFamily};
pub(crate) use self::{member::resolve_family_member, seed::load as load_operator_families};
use crate::sem::{OperatorClassId, OperatorId};

use std::{collections::HashMap, sync::Arc};

use crate::{
    ast::{CreateOperatorFamily as Syntax, Name},
    context::{BaseParseContext, ParseContext},
    names::{FullName, OperatorName},
    sem::{
        AccessMethodKind, AnalysisError, AnalysisProblem, TypeReference,
        search_path::{postgres_creation_schema, search_schemas},
    },
};

/// Identity of one operator family declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OperatorFamilyId(u64);

impl OperatorFamilyId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("operator family identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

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

    pub(crate) const fn from_parts(
        key: OperatorFamilyKey,
        members: HashMap<FamilySlot, FamilyMember>,
    ) -> Self {
        Self { key, members }
    }

    pub(crate) const fn parts(&self) -> (&OperatorFamilyKey, &HashMap<FamilySlot, FamilyMember>) {
        (&self.key, &self.members)
    }

    pub(crate) fn into_parts(self) -> (OperatorFamilyKey, HashMap<FamilySlot, FamilyMember>) {
        (self.key, self.members)
    }

    pub(crate) fn new(key: OperatorFamilyKey) -> Self {
        Self {
            key,
            members: HashMap::new(),
        }
    }

    pub(crate) fn publish_validated_member(&mut self, slot: FamilySlot, member: FamilyMember) {
        self.members.insert(slot, member);
    }

    pub(crate) fn insert(&mut self, slot: FamilySlot, member: FamilyMember) -> Result<(), String> {
        if let Some(existing) = self.members.get(&slot) {
            let occupied = match &existing.object {
                MemberObject::Operator(operator, _) => operator.to_string(),
                MemberObject::Function(name) => name.to_string(),
            };
            return Err(format!(
                "{:?} slot {} for ({}, {}) is already occupied by {occupied}",
                slot.kind, slot.number, slot.left, slot.right
            ));
        }
        if let MemberObject::Operator(operator, _) = &member.object
            && self.members.iter().any(|(existing_slot, existing)| {
                matches!(&existing.object, MemberObject::Operator(other, _) if operator == other)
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

impl FamilySlot {
    pub(crate) fn for_strategy(strategy: OperatorFamilyStrategy, input: &TypeReference) -> Self {
        let input = Arc::new(input.clone());
        Self {
            kind: MemberKind::Operator,
            number: strategy.0,
            left: Arc::clone(&input),
            right: input,
        }
    }

    pub(crate) const fn number(&self) -> i32 {
        self.number
    }
    pub(crate) fn left(&self) -> &TypeReference {
        &self.left
    }
    pub(crate) fn right(&self) -> &TypeReference {
        &self.right
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct FamilyMember {
    object: MemberObject,
    order_family: Option<Box<OperatorFamilyKey>>,
    owner: MemberOwner,
}

impl FamilyMember {
    pub(crate) const fn object(&self) -> &MemberObject {
        &self.object
    }
    pub(crate) const fn operator_id(&self) -> Option<OperatorId> {
        match self.object {
            MemberObject::Operator(_, id) => id,
            MemberObject::Function(_) => None,
        }
    }

    pub(crate) const fn owner(&self) -> &MemberOwner {
        &self.owner
    }
    pub(crate) fn order_family(&self) -> Option<&OperatorFamilyKey> {
        self.order_family.as_deref()
    }
    pub(crate) const fn bind_operator(&mut self, id: Option<OperatorId>) {
        if let MemberObject::Operator(_, current) = &mut self.object
            && current.is_none()
        {
            *current = id;
        }
    }

    pub(crate) fn rename_operator(&mut self, old: &OperatorName, new: &OperatorName) {
        if let MemberObject::Operator(name, _) = &mut self.object
            && name == old
        {
            name.clone_from(new);
        }
    }

    pub(crate) fn rename_sort_family(&mut self, old: &OperatorFamilyKey, new: &OperatorFamilyKey) {
        if self.order_family.as_deref() == Some(old) {
            self.order_family = Some(Box::new(new.clone()));
        }
    }

    pub(crate) fn bind_class(&mut self, resolve: &impl Fn(&FullName) -> Option<OperatorClassId>) {
        if let MemberOwner::Class(name) = &self.owner
            && let Some(id) = resolve(name)
        {
            self.owner = MemberOwner::BoundClass(id);
        }
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) enum MemberObject {
    Operator(OperatorName, Option<OperatorId>),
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

impl<'a> OperatorFamilyMember<'a> {
    pub(crate) const fn new(slot: &'a FamilySlot, member: &'a FamilyMember) -> Self {
        Self { slot, member }
    }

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
            MemberObject::Operator(name, _) => name.full_name(),
            MemberObject::Function(name) => Some(name.clone()),
        }
    }
    /// Ordering family for an ordering operator.
    pub fn order_family(&self) -> Option<&OperatorFamilyKey> {
        self.member.order_family.as_deref()
    }
}
