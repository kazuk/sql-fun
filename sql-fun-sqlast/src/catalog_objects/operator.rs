//! Installed operator overloads.
#[cfg(test)]
use crate::sem::OperatorDefinition;

use crate::{
    context::ParseContext,
    sem::{
        BinaryOperatorDefinition, CreateOperator, OperatorIdentity, OperatorKind, OperatorLinks,
        TypeReference, UnaryOperatorDefinition,
    },
};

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

    /// Install binary overloads.
    #[must_use]
    pub fn binary(entries: &[BinaryOperatorDefinition]) -> Self {
        Self {
            entries: OperatorEntries::Binary(entries.to_vec()),
        }
    }

    /// Borrow the binary overloads if present.
    #[must_use]
    pub const fn as_binary(&self) -> Option<&[BinaryOperatorDefinition]> {
        match &self.entries {
            OperatorEntries::Binary(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub(crate) const fn as_binary_mut(&mut self) -> Option<&mut Vec<BinaryOperatorDefinition>> {
        match &mut self.entries {
            OperatorEntries::Binary(entries) => Some(entries),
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

    /// Borrow the left unary overloads if present.
    #[must_use]
    pub const fn as_left_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        match &self.entries {
            OperatorEntries::LeftUnary(entries) => Some(entries.as_slice()),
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

    /// Borrow the right unary overloads if present.
    #[must_use]
    pub const fn as_right_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        match &self.entries {
            OperatorEntries::RightUnary(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub(crate) const fn as_right_unary_mut(&mut self) -> Option<&mut Vec<UnaryOperatorDefinition>> {
        match &mut self.entries {
            OperatorEntries::RightUnary(entries) => Some(entries),
            _ => None,
        }
    }
}
