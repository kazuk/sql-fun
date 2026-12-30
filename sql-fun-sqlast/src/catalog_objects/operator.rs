//! Installed operator overloads.

use crate::{
    context::{BaseParseContext, ParseContext},
    names::{FullName, OperatorName},
    sem::{
        BinaryOperatorDefinition, CascadeRemoval, CascadeTarget, CreateOperator,
        OperatorDefinition, OperatorDependents, OperatorIdentity, OperatorKind, OperatorLinks,
        TypeReference, UnaryOperatorDefinition,
    },
};

/// Catalog identity of an operand requested by a consumer.
#[derive(Clone, Copy)]
pub enum OperatorOperandIdentity<'a> {
    /// The operand position is absent.
    Absent,
    /// The operand has the given catalog name and array status.
    Named(&'a FullName, bool),
    /// The operand has no catalog name and has the given array status.
    Unnamed(bool),
}

impl<'a> OperatorOperandIdentity<'a> {
    /// An absent operand position.
    #[must_use]
    pub const fn absent() -> Self {
        Self::Absent
    }

    /// A catalog name and its array status.
    #[must_use]
    pub const fn named(name: &'a FullName, array: bool) -> Self {
        Self::Named(name, array)
    }

    /// An operand without a catalog name and with the given array status.
    #[must_use]
    pub const fn unnamed(array: bool) -> Self {
        Self::Unnamed(array)
    }

    const fn is_absent(self) -> bool {
        matches!(self, Self::Absent)
    }

    fn matches(&self, reference: &TypeReference, catalog: &dyn BaseParseContext) -> bool {
        let array = reference.is_array() == Some(true);
        match self {
            Self::Absent => false,
            Self::Named(name, expected) => {
                array == *expected && reference.name_in_catalog(catalog) == Some(*name)
            }
            Self::Unnamed(expected) => {
                array == *expected && reference.name_in_catalog(catalog).is_none()
            }
        }
    }
}

/// A uniquely selected operator declaration.
pub struct SelectedOperator<'a>(SelectedOperatorEntry<'a>);

enum SelectedOperatorEntry<'a> {
    Binary(&'a BinaryOperatorDefinition),
    LeftUnary(&'a UnaryOperatorDefinition),
    RightUnary(&'a UnaryOperatorDefinition),
}

impl<'a> SelectedOperatorEntry<'a> {
    const fn binary(entry: &'a BinaryOperatorDefinition) -> Self {
        Self::Binary(entry)
    }

    const fn left_unary(entry: &'a UnaryOperatorDefinition) -> Self {
        Self::LeftUnary(entry)
    }

    const fn right_unary(entry: &'a UnaryOperatorDefinition) -> Self {
        Self::RightUnary(entry)
    }
}

impl<'a> SelectedOperator<'a> {
    const fn from_binary(entry: &'a BinaryOperatorDefinition) -> Self {
        Self(SelectedOperatorEntry::binary(entry))
    }

    const fn from_left_unary(entry: &'a UnaryOperatorDefinition) -> Self {
        Self(SelectedOperatorEntry::left_unary(entry))
    }

    const fn from_right_unary(entry: &'a UnaryOperatorDefinition) -> Self {
        Self(SelectedOperatorEntry::right_unary(entry))
    }

    /// The selected binary declaration, if applicable.
    #[must_use]
    pub const fn binary(&self) -> Option<&'a BinaryOperatorDefinition> {
        match self.0 {
            SelectedOperatorEntry::Binary(entry) => Some(entry),
            _ => None,
        }
    }

    /// The selected left-unary declaration, if applicable.
    #[must_use]
    pub const fn left_unary(&self) -> Option<&'a UnaryOperatorDefinition> {
        match self.0 {
            SelectedOperatorEntry::LeftUnary(entry) => Some(entry),
            _ => None,
        }
    }

    /// The selected right-unary declaration, if applicable.
    #[must_use]
    pub const fn right_unary(&self) -> Option<&'a UnaryOperatorDefinition> {
        match self.0 {
            SelectedOperatorEntry::RightUnary(entry) => Some(entry),
            _ => None,
        }
    }
}

/// More than one declaration matched the requested identity.
#[derive(Debug)]
pub struct AmbiguousOperator;

/// Tracks which search-path position first supplied each overload signature.
#[derive(Default)]
pub(crate) struct VisibleOperatorSignatures(
    std::collections::HashMap<(TypeReference, Option<TypeReference>), usize>,
);

impl VisibleOperatorSignatures {
    fn accepts_binary(
        &mut self,
        entry: &BinaryOperatorDefinition,
        position: usize,
        context: &impl ParseContext,
    ) -> bool {
        let signature = (
            entry.left_arg_type().bind_if_known(context),
            Some(entry.right_arg_type().bind_if_known(context)),
        );
        self.first_schema_accepts(signature, position)
    }

    fn accepts_unary(
        &mut self,
        entry: &UnaryOperatorDefinition,
        position: usize,
        context: &impl ParseContext,
    ) -> bool {
        let signature = (entry.arg_type().bind_if_known(context), None);
        self.first_schema_accepts(signature, position)
    }

    fn first_schema_accepts(
        &mut self,
        signature: (TypeReference, Option<TypeReference>),
        position: usize,
    ) -> bool {
        *self.0.entry(signature).or_insert(position) == position
    }
}

/// Overloads stored together under one catalog name and operand placement.
#[derive(Debug, Clone)]
pub struct Operator {
    entries: OperatorEntries,
}

#[derive(Debug, Clone)]
enum OperatorEntries {
    Binary(Vec<BinaryOperatorDefinition>),
    LeftUnary(Vec<UnaryOperatorDefinition>),
    RightUnary(Vec<UnaryOperatorDefinition>),
}

impl Operator {
    pub(crate) fn from_create_operator<'a>(
        statement: &'a CreateOperator,
        _context: &impl ParseContext,
    ) -> Option<(&'a OperatorIdentity, Self)> {
        if !statement.applicable() {
            return None;
        }
        let identity = statement.identity()?;
        let implementation = statement.implementation()?.overload();
        let result = implementation.ret_type().as_ref()?;
        let strict = implementation.is_strict();
        let operands = identity.operands();
        let operator = if let Some(left) = operands.left() {
            Self::binary(&[BinaryOperatorDefinition::new(
                left,
                operands.right(),
                result,
                strict,
            )])
        } else {
            Self::right_unary(&[UnaryOperatorDefinition::new(
                operands.right(),
                result,
                strict,
            )])
        };
        Some((identity, operator))
    }

    #[cfg(test)]
    pub(crate) fn from_definition(definition: &OperatorDefinition) -> Self {
        let entries = match definition {
            OperatorDefinition::Binary(entries) => OperatorEntries::Binary(entries.clone()),
            OperatorDefinition::LeftUnary(entries) => OperatorEntries::LeftUnary(entries.clone()),
            OperatorDefinition::RightUnary(entries) => OperatorEntries::RightUnary(entries.clone()),
        };
        Self { entries }
    }

    /// Operand placement shared by these overloads.
    #[must_use]
    pub const fn kind(&self) -> OperatorKind {
        match &self.entries {
            OperatorEntries::Binary(_) => OperatorKind::Binary,
            OperatorEntries::LeftUnary(_) => OperatorKind::LeftUnary,
            OperatorEntries::RightUnary(_) => OperatorKind::RightUnary,
        }
    }

    pub(crate) fn visit_operands(
        &self,
        mut visit: impl FnMut(Option<&TypeReference>, Option<&TypeReference>),
    ) {
        match &self.entries {
            OperatorEntries::Binary(entries) => {
                for entry in entries {
                    visit(Some(entry.left_arg_type()), Some(entry.right_arg_type()));
                }
            }
            OperatorEntries::LeftUnary(entries) => {
                for entry in entries {
                    visit(Some(entry.arg_type()), None);
                }
            }
            OperatorEntries::RightUnary(entries) => {
                for entry in entries {
                    visit(None, Some(entry.arg_type()));
                }
            }
        }
    }

    pub(crate) fn visit_declarations(
        &self,
        mut visit: impl FnMut(
            Option<&TypeReference>,
            Option<&TypeReference>,
            Self,
            Option<&OperatorLinks>,
        ),
    ) {
        match &self.entries {
            OperatorEntries::Binary(entries) => {
                for entry in entries {
                    visit(
                        Some(entry.left_arg_type()),
                        Some(entry.right_arg_type()),
                        Self::binary(std::slice::from_ref(entry)),
                        entry.settings(),
                    );
                }
            }
            OperatorEntries::LeftUnary(entries) => {
                for entry in entries {
                    visit(
                        Some(entry.arg_type()),
                        None,
                        Self::left_unary(std::slice::from_ref(entry)),
                        entry.settings(),
                    );
                }
            }
            OperatorEntries::RightUnary(entries) => {
                for entry in entries {
                    visit(
                        None,
                        Some(entry.arg_type()),
                        Self::right_unary(std::slice::from_ref(entry)),
                        entry.settings(),
                    );
                }
            }
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        match &self.entries {
            OperatorEntries::Binary(entries) => entries.is_empty(),
            OperatorEntries::LeftUnary(entries) | OperatorEntries::RightUnary(entries) => {
                entries.is_empty()
            }
        }
    }

    pub(crate) fn has_operands(
        &self,
        left: Option<&TypeReference>,
        right: Option<&TypeReference>,
    ) -> bool {
        match (&self.entries, left, right) {
            (OperatorEntries::Binary(entries), Some(left), Some(right)) => entries
                .iter()
                .any(|entry| entry.left_arg_type() == left && entry.right_arg_type() == right),
            (OperatorEntries::LeftUnary(entries), Some(arg), None)
            | (OperatorEntries::RightUnary(entries), None, Some(arg)) => {
                entries.iter().any(|entry| entry.arg_type() == arg)
            }
            _ => false,
        }
    }

    /// Select one declaration by its catalog operand identities.
    ///
    /// # Errors
    /// Returns an error if more than one declaration matches.
    pub fn select_unique(
        &self,
        left: OperatorOperandIdentity<'_>,
        right: OperatorOperandIdentity<'_>,
        catalog: &dyn BaseParseContext,
    ) -> Result<Option<SelectedOperator<'_>>, AmbiguousOperator> {
        match &self.entries {
            OperatorEntries::Binary(entries) => Self::select_binary(entries, left, right, catalog),
            OperatorEntries::LeftUnary(entries) => {
                Self::select_left_unary(entries, left, right, catalog)
            }
            OperatorEntries::RightUnary(entries) => {
                Self::select_right_unary(entries, left, right, catalog)
            }
        }
    }

    fn select_binary<'a>(
        entries: &'a [BinaryOperatorDefinition],
        left: OperatorOperandIdentity<'_>,
        right: OperatorOperandIdentity<'_>,
        catalog: &dyn BaseParseContext,
    ) -> Result<Option<SelectedOperator<'a>>, AmbiguousOperator> {
        let entry = Self::unique(entries.iter().filter(|entry| {
            left.matches(entry.left_arg_type(), catalog)
                && right.matches(entry.right_arg_type(), catalog)
        }))?;
        Ok(entry.map(SelectedOperator::from_binary))
    }

    fn select_left_unary<'a>(
        entries: &'a [UnaryOperatorDefinition],
        left: OperatorOperandIdentity<'_>,
        right: OperatorOperandIdentity<'_>,
        catalog: &dyn BaseParseContext,
    ) -> Result<Option<SelectedOperator<'a>>, AmbiguousOperator> {
        let entry = Self::select_unary(entries, left, right, catalog)?;
        Ok(entry.map(SelectedOperator::from_left_unary))
    }

    fn select_right_unary<'a>(
        entries: &'a [UnaryOperatorDefinition],
        left: OperatorOperandIdentity<'_>,
        right: OperatorOperandIdentity<'_>,
        catalog: &dyn BaseParseContext,
    ) -> Result<Option<SelectedOperator<'a>>, AmbiguousOperator> {
        let entry = Self::select_unary(entries, right, left, catalog)?;
        Ok(entry.map(SelectedOperator::from_right_unary))
    }

    fn select_unary<'a>(
        entries: &'a [UnaryOperatorDefinition],
        argument: OperatorOperandIdentity<'_>,
        absent: OperatorOperandIdentity<'_>,
        catalog: &dyn BaseParseContext,
    ) -> Result<Option<&'a UnaryOperatorDefinition>, AmbiguousOperator> {
        if !absent.is_absent() {
            return Ok(None);
        }
        Self::unique(
            entries
                .iter()
                .filter(|entry| argument.matches(entry.arg_type(), catalog)),
        )
    }

    fn unique<T>(mut matches: impl Iterator<Item = T>) -> Result<Option<T>, AmbiguousOperator> {
        let first = matches.next();
        if matches.next().is_some() {
            Err(AmbiguousOperator)
        } else {
            Ok(first)
        }
    }

    fn binary_entry(&self, identity: &OperatorIdentity) -> Option<&BinaryOperatorDefinition> {
        let operands = identity.operands();
        let OperatorEntries::Binary(entries) = &self.entries else {
            return None;
        };
        entries
            .iter()
            .find(|entry| entry.matches_operands(operands.left(), operands.right()))
    }

    fn right_unary_entry(&self, identity: &OperatorIdentity) -> Option<&UnaryOperatorDefinition> {
        let OperatorEntries::RightUnary(entries) = &self.entries else {
            return None;
        };
        entries
            .iter()
            .find(|entry| entry.matches_operand(identity.operands().right()))
    }

    pub(crate) fn exact_declaration(&self, identity: &OperatorIdentity) -> Option<Self> {
        match &self.entries {
            OperatorEntries::Binary(_) => Some(Self::binary(std::slice::from_ref(
                self.binary_entry(identity)?,
            ))),
            OperatorEntries::RightUnary(_) => Some(Self::right_unary(std::slice::from_ref(
                self.right_unary_entry(identity)?,
            ))),
            OperatorEntries::LeftUnary(_) => None,
        }
    }

    pub(crate) fn settings_for(&self, identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        match &self.entries {
            OperatorEntries::Binary(_) => self.binary_entry(identity)?.settings(),
            OperatorEntries::RightUnary(_) => self.right_unary_entry(identity)?.settings(),
            OperatorEntries::LeftUnary(_) => None,
        }
    }

    pub(crate) fn dependents_for(
        &self,
        identity: &OperatorIdentity,
    ) -> Option<&OperatorDependents> {
        match &self.entries {
            OperatorEntries::Binary(_) => Some(self.binary_entry(identity)?.dependents()),
            OperatorEntries::RightUnary(_) if identity.operands().left().is_none() => {
                Some(self.right_unary_entry(identity)?.dependents())
            }
            OperatorEntries::RightUnary(_) | OperatorEntries::LeftUnary(_) => None,
        }
    }

    pub(crate) fn update_dependent(
        &mut self,
        identity: &OperatorIdentity,
        target: &CascadeTarget,
        removal: Option<&dyn CascadeRemoval>,
    ) {
        let operands = identity.operands();
        let dependents = match &mut self.entries {
            OperatorEntries::Binary(entries) => entries
                .iter_mut()
                .find(|entry| entry.matches_operands(operands.left(), operands.right()))
                .map(BinaryOperatorDefinition::dependents_mut),
            OperatorEntries::RightUnary(entries) => entries
                .iter_mut()
                .find(|entry| operands.left().is_none() && entry.matches_operand(operands.right()))
                .map(UnaryOperatorDefinition::dependents_mut),
            OperatorEntries::LeftUnary(_) => None,
        };
        if let Some(dependents) = dependents {
            dependents.replace(target, removal);
        }
    }

    pub(crate) fn remove_identity(&mut self, identity: &OperatorIdentity) {
        let operands = identity.operands();
        match &mut self.entries {
            OperatorEntries::Binary(entries) => {
                entries.retain(|entry| !entry.matches_operands(operands.left(), operands.right()))
            }
            OperatorEntries::RightUnary(entries) => {
                entries.retain(|entry| !entry.matches_operand(operands.right()))
            }
            OperatorEntries::LeftUnary(_) => {}
        }
    }

    pub(crate) fn append_previous(&mut self, old: &Self) {
        match (&mut self.entries, &old.entries) {
            (OperatorEntries::Binary(new), OperatorEntries::Binary(old)) => {
                new.extend_from_slice(old)
            }
            (OperatorEntries::RightUnary(new), OperatorEntries::RightUnary(old)) => {
                new.extend_from_slice(old)
            }
            _ => {}
        }
    }

    pub(crate) fn catalog_match<'a>(
        &'a self,
        name: &OperatorName,
        left: Option<&TypeReference>,
        right: &TypeReference,
        context: &(impl BaseParseContext + ?Sized),
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        match &self.entries {
            OperatorEntries::Binary(entries) => {
                Self::catalog_match_binary(entries, name, left?, right, context)
            }
            OperatorEntries::RightUnary(entries) => {
                Self::catalog_match_unary(entries, name, right, context)
            }
            OperatorEntries::LeftUnary(_) => None,
        }
    }

    fn catalog_match_binary<'a>(
        entries: &'a [BinaryOperatorDefinition],
        name: &OperatorName,
        left: &TypeReference,
        right: &TypeReference,
        context: &(impl BaseParseContext + ?Sized),
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        let entry = entries
            .iter()
            .find(|entry| entry.matches_catalog_operands(left, right, context))?;
        Some((
            {
                let identity = OperatorIdentity::bound(
                    name,
                    Some(entry.left_arg_type()),
                    entry.right_arg_type(),
                );
                let id = context.operator_id(&identity);
                identity.with_id(id)
            },
            entry.get_return_type(),
        ))
    }

    fn catalog_match_unary<'a>(
        entries: &'a [UnaryOperatorDefinition],
        name: &OperatorName,
        right: &TypeReference,
        context: &(impl BaseParseContext + ?Sized),
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        let entry = entries
            .iter()
            .find(|entry| context.same_catalog_type(right, entry.arg_type()))?;
        Some((
            {
                let identity = OperatorIdentity::bound(name, None, entry.arg_type());
                let id = context.operator_id(&identity);
                identity.with_id(id)
            },
            entry.get_return_type(),
        ))
    }

    pub(crate) fn append_visible(
        &self,
        out: &mut OperatorDefinition,
        first_schema: &mut VisibleOperatorSignatures,
        position: usize,
        key: &OperatorName,
        context: &impl ParseContext,
    ) {
        match (&self.entries, out) {
            (OperatorEntries::Binary(entries), OperatorDefinition::Binary(out)) => {
                Self::append_visible_binary(entries, out, first_schema, position, key, context);
            }
            (OperatorEntries::LeftUnary(entries), OperatorDefinition::LeftUnary(out))
            | (OperatorEntries::RightUnary(entries), OperatorDefinition::RightUnary(out)) => {
                Self::append_visible_unary(entries, out, first_schema, position, key, context);
            }
            _ => {}
        }
    }

    fn append_visible_binary(
        entries: &[BinaryOperatorDefinition],
        out: &mut Vec<BinaryOperatorDefinition>,
        first_schema: &mut VisibleOperatorSignatures,
        position: usize,
        key: &OperatorName,
        context: &impl ParseContext,
    ) {
        for entry in entries {
            if first_schema.accepts_binary(entry, position, context) {
                out.push(entry.clone().with_declaration_name(key, context));
            }
        }
    }

    fn append_visible_unary(
        entries: &[UnaryOperatorDefinition],
        out: &mut Vec<UnaryOperatorDefinition>,
        first_schema: &mut VisibleOperatorSignatures,
        position: usize,
        key: &OperatorName,
        context: &impl ParseContext,
    ) {
        for entry in entries {
            if first_schema.accepts_unary(entry, position, context) {
                out.push(entry.clone().with_declaration_name(key));
            }
        }
    }

    /// Install binary overloads.
    #[must_use]
    pub fn binary(entries: &[BinaryOperatorDefinition]) -> Self {
        Self {
            entries: OperatorEntries::Binary(entries.to_vec()),
        }
    }

    /// Copy binary declarations for test inspection.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn test_binary_declarations(&self) -> Option<Vec<BinaryOperatorDefinition>> {
        match &self.entries {
            OperatorEntries::Binary(entries) => Some(entries.clone()),
            _ => None,
        }
    }

    /// Install left unary overloads.
    #[must_use]
    pub fn left_unary(entries: &[UnaryOperatorDefinition]) -> Self {
        Self {
            entries: OperatorEntries::LeftUnary(entries.to_vec()),
        }
    }

    /// Copy left-unary declarations for test inspection.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn test_left_unary_declarations(&self) -> Option<Vec<UnaryOperatorDefinition>> {
        match &self.entries {
            OperatorEntries::LeftUnary(entries) => Some(entries.clone()),
            _ => None,
        }
    }

    /// Install right unary overloads.
    #[must_use]
    pub fn right_unary(entries: &[UnaryOperatorDefinition]) -> Self {
        Self {
            entries: OperatorEntries::RightUnary(entries.to_vec()),
        }
    }

    /// Copy right-unary declarations for test inspection.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn test_right_unary_declarations(&self) -> Option<Vec<UnaryOperatorDefinition>> {
        match &self.entries {
            OperatorEntries::RightUnary(entries) => Some(entries.clone()),
            _ => None,
        }
    }
}
