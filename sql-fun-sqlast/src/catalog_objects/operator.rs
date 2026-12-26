//! Installed operator overloads.
use crate::{
    context::ParseContext,
    sem::{
        BinaryOperatorDefinition, CreateOperator, OperatorDefinition, OperatorIdentity,
        OperatorKind, OperatorLinks, TypeReference, UnaryOperatorDefinition,
    },
};

/// Overloads stored together under one catalog name and operand placement.
#[derive(Debug, Clone)]
pub struct Operator {
    definition: OperatorDefinition,
}

impl Operator {
    pub(crate) fn from_create_operator<'a>(
        statement: &'a CreateOperator,
        _context: &impl ParseContext,
    ) -> Option<(&'a OperatorIdentity, Self)> {
        let (identity, definition) = statement.definition()?;
        Some((identity, Self { definition }))
    }

    #[cfg(test)]
    pub(crate) const fn from_definition(definition: OperatorDefinition) -> Self {
        Self { definition }
    }

    /// Operand placement shared by these overloads.
    #[must_use]
    pub const fn kind(&self) -> OperatorKind {
        self.definition.kind()
    }

    pub(crate) fn visit_operands(
        &self,
        visit: impl FnMut(Option<&TypeReference>, Option<&TypeReference>),
    ) {
        self.definition.visit_operands(visit)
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
        match &self.definition {
            OperatorDefinition::Binary(entries) => {
                for entry in entries {
                    visit(
                        Some(entry.left_arg_type()),
                        Some(entry.right_arg_type()),
                        Self::binary(std::slice::from_ref(entry)),
                        entry.settings(),
                    );
                }
            }
            OperatorDefinition::LeftUnary(entries) => {
                for entry in entries {
                    visit(
                        Some(entry.arg_type()),
                        None,
                        Self::left_unary(std::slice::from_ref(entry)),
                        entry.settings(),
                    );
                }
            }
            OperatorDefinition::RightUnary(entries) => {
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
        self.definition.is_empty()
    }

    pub(crate) fn has_operands(
        &self,
        left: Option<&TypeReference>,
        right: Option<&TypeReference>,
    ) -> bool {
        self.definition.has_operands(left, right)
    }

    /// Install binary overloads.
    #[must_use]
    pub fn binary(entries: &[BinaryOperatorDefinition]) -> Self {
        Self {
            definition: OperatorDefinition::binary(entries),
        }
    }

    /// Borrow the binary overloads if present.
    #[must_use]
    pub const fn as_binary(&self) -> Option<&[BinaryOperatorDefinition]> {
        self.definition.as_binary()
    }

    pub(crate) const fn as_binary_mut(&mut self) -> Option<&mut Vec<BinaryOperatorDefinition>> {
        self.definition.as_binary_mut()
    }

    /// Install left unary overloads.
    #[must_use]
    pub fn left_unary(entries: &[UnaryOperatorDefinition]) -> Self {
        Self {
            definition: OperatorDefinition::left_unary(entries),
        }
    }

    /// Borrow the left unary overloads if present.
    #[must_use]
    pub const fn as_left_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        self.definition.as_left_unary()
    }

    /// Install right unary overloads.
    #[must_use]
    pub fn right_unary(entries: &[UnaryOperatorDefinition]) -> Self {
        Self {
            definition: OperatorDefinition::right_unary(entries),
        }
    }

    /// Borrow the right unary overloads if present.
    #[must_use]
    pub const fn as_right_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        self.definition.as_right_unary()
    }

    pub(crate) const fn as_right_unary_mut(&mut self) -> Option<&mut Vec<UnaryOperatorDefinition>> {
        self.definition.as_right_unary_mut()
    }
}
