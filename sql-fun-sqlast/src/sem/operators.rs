mod binary_cast_candidate;
pub(crate) use self::binary_cast_candidate::BinaryCastCandidate;

use crate::{
    names::OperatorName,
    sem::{
        CascadeRemoval, CascadeTarget, OperatorIdentity, OperatorLinks, TypeReference,
        parameter_resolution::Signature,
    },
};

type RegisteredRemovals = Vec<Box<dyn CascadeRemoval>>;

// Catalog dependents do not participate in the identity of a bound expression.
#[derive(Debug, Clone, Default)]
pub(crate) struct OperatorDependents(Option<std::sync::Arc<RegisteredRemovals>>);

impl PartialEq for OperatorDependents {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for OperatorDependents {}

impl std::hash::Hash for OperatorDependents {
    fn hash<H: std::hash::Hasher>(&self, _state: &mut H) {}
}

impl OperatorDependents {
    pub(crate) fn entries(&self) -> &[Box<dyn CascadeRemoval>] {
        match &self.0 {
            Some(entries) => entries.as_slice(),
            None => &[],
        }
    }

    pub(crate) fn replace(&mut self, target: &CascadeTarget, removal: Option<&dyn CascadeRemoval>) {
        if let Some(entries) = &mut self.0 {
            std::sync::Arc::make_mut(entries).retain(|action| &action.target() != target);
        }
        if let Some(removal) = removal {
            let entries = self.0.get_or_insert_with(Default::default);
            std::sync::Arc::make_mut(entries).push(removal.clone_box());
        }
    }
}

/// Binary operators
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BinaryOperatorDefinition {
    left_arg_type: TypeReference,
    right_arg_type: TypeReference,
    result_type: TypeReference,
    strict: bool,
    #[serde(skip)]
    declaration: Option<Box<OperatorIdentity>>,
    #[serde(skip)]
    settings: Option<Box<OperatorLinks>>,
    #[serde(skip)]
    dependents: OperatorDependents,
}

impl BinaryOperatorDefinition {
    pub(crate) fn with_declaration_name(mut self, name: &OperatorName) -> Self {
        self.declaration = Some(Box::new(OperatorIdentity::from_signature(
            name.clone(),
            Some(self.left_arg_type.clone()),
            self.right_arg_type.clone(),
        )));
        self
    }

    pub(crate) fn declaration_name(&self) -> Option<&OperatorName> {
        self.declaration().map(OperatorIdentity::name)
    }

    pub(crate) fn declaration(&self) -> Option<&OperatorIdentity> {
        self.declaration.as_deref()
    }

    pub(crate) fn instantiate(
        &self,
        left: TypeReference,
        right: TypeReference,
        result: TypeReference,
    ) -> Self {
        Self {
            left_arg_type: left,
            right_arg_type: right,
            result_type: result,
            ..self.clone()
        }
    }

    pub(crate) const fn dependents(&self) -> &OperatorDependents {
        &self.dependents
    }

    pub(crate) const fn dependents_mut(&mut self) -> &mut OperatorDependents {
        &mut self.dependents
    }

    pub(crate) fn with_settings(mut self, settings: Option<OperatorLinks>) -> Self {
        self.settings = settings.map(Box::new);
        self
    }

    pub(crate) fn settings(&self) -> Option<&OperatorLinks> {
        self.settings.as_deref()
    }

    fn diagnostic_signature(&self) -> ::sql_fun_core::analysis_problem::OperatorSignature {
        ::sql_fun_core::analysis_problem::OperatorSignature::new(
            &[(&self.left_arg_type).into(), (&self.right_arg_type).into()],
            &(&self.result_type).into(),
            self.strict,
        )
    }

    /// create instance
    #[must_use]
    pub fn new(
        left_arg_type: &TypeReference,
        right_arg_type: &TypeReference,
        result_type: &TypeReference,
        strict: bool,
    ) -> Self {
        Self {
            left_arg_type: left_arg_type.clone(),
            right_arg_type: right_arg_type.clone(),
            result_type: result_type.clone(),
            strict,
            declaration: None,
            settings: None,
            dependents: OperatorDependents::default(),
        }
    }

    /// operator return type
    #[must_use]
    pub const fn get_return_type(&self) -> &TypeReference {
        &self.result_type
    }

    /// strict
    #[must_use]
    pub const fn is_strict(&self) -> bool {
        self.strict
    }

    /// left argument type
    #[must_use]
    pub const fn left_arg_type(&self) -> &TypeReference {
        &self.left_arg_type
    }

    /// right argument type
    #[must_use]
    pub const fn right_arg_type(&self) -> &TypeReference {
        &self.right_arg_type
    }
}

/// unary operator definitions
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UnaryOperatorDefinition {
    arg_type: TypeReference,
    result_type: TypeReference,
    strict: bool,
    #[serde(skip)]
    declaration_name: Option<Box<OperatorName>>,
    #[serde(skip)]
    settings: Option<Box<OperatorLinks>>,
    #[serde(skip)]
    dependents: OperatorDependents,
}

impl UnaryOperatorDefinition {
    pub(crate) fn with_declaration_name(mut self, name: &OperatorName) -> Self {
        self.declaration_name = Some(Box::new(name.clone()));
        self
    }

    pub(crate) fn declaration_name(&self) -> Option<&OperatorName> {
        self.declaration_name.as_deref()
    }

    pub(crate) const fn dependents(&self) -> &OperatorDependents {
        &self.dependents
    }

    pub(crate) const fn dependents_mut(&mut self) -> &mut OperatorDependents {
        &mut self.dependents
    }

    pub(crate) fn with_settings(mut self, settings: Option<OperatorLinks>) -> Self {
        self.settings = settings.map(Box::new);
        self
    }

    pub(crate) fn settings(&self) -> Option<&OperatorLinks> {
        self.settings.as_deref()
    }

    fn diagnostic_signature(&self) -> ::sql_fun_core::analysis_problem::OperatorSignature {
        ::sql_fun_core::analysis_problem::OperatorSignature::new(
            &[(&self.arg_type).into()],
            &(&self.result_type).into(),
            self.strict,
        )
    }

    /// create instance
    #[must_use]
    pub fn new(arg_type: &TypeReference, result_type: &TypeReference, strict: bool) -> Self {
        Self {
            arg_type: arg_type.clone(),
            result_type: result_type.clone(),
            strict,
            declaration_name: None,
            settings: None,
            dependents: OperatorDependents::default(),
        }
    }

    /// return type of operator
    #[must_use]
    pub const fn get_return_type(&self) -> &TypeReference {
        &self.result_type
    }

    /// strict
    #[must_use]
    pub const fn is_strict(&self) -> bool {
        self.strict
    }

    /// argument type
    #[must_use]
    pub const fn arg_type(&self) -> &TypeReference {
        &self.arg_type
    }
}

/// Binary / Unary operator
#[derive(Debug, Clone)]
pub enum OperatorDefinition {
    /// binary operator
    Binary(Vec<BinaryOperatorDefinition>),
    /// left assoc unary
    LeftUnary(Vec<UnaryOperatorDefinition>),
    /// right assoc unary
    RightUnary(Vec<UnaryOperatorDefinition>),
}

/// Operand placement of an operator group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperatorKind {
    /// Both operands are present.
    Binary,
    /// Only the left operand is present.
    LeftUnary,
    /// Only the right operand is present.
    RightUnary,
}

impl OperatorKind {
    /// Classify a pair of operand positions. An operator needs at least one operand.
    pub const fn from_operands(left: bool, right: bool) -> Option<Self> {
        match (left, right) {
            (true, true) => Some(Self::Binary),
            (true, false) => Some(Self::LeftUnary),
            (false, true) => Some(Self::RightUnary),
            (false, false) => None,
        }
    }
}

impl OperatorDefinition {
    /// Operand placement shared by these overloads.
    #[must_use]
    pub const fn kind(&self) -> OperatorKind {
        match self {
            Self::Binary(_) => OperatorKind::Binary,
            Self::LeftUnary(_) => OperatorKind::LeftUnary,
            Self::RightUnary(_) => OperatorKind::RightUnary,
        }
    }

    /// Borrow the binary overloads if present.
    #[must_use]
    pub const fn as_binary(&self) -> Option<&[BinaryOperatorDefinition]> {
        self.binary_overloads()
    }

    pub(crate) const fn as_binary_mut(&mut self) -> Option<&mut Vec<BinaryOperatorDefinition>> {
        match self {
            Self::Binary(entries) => Some(entries),
            _ => None,
        }
    }

    /// Borrow the left unary overloads if present.
    #[must_use]
    pub const fn as_left_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        match self {
            Self::LeftUnary(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Borrow the right unary overloads if present.
    #[must_use]
    pub const fn as_right_unary(&self) -> Option<&[UnaryOperatorDefinition]> {
        match self {
            Self::RightUnary(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub(crate) const fn as_right_unary_mut(&mut self) -> Option<&mut Vec<UnaryOperatorDefinition>> {
        match self {
            Self::RightUnary(entries) => Some(entries),
            _ => None,
        }
    }

    pub(crate) fn visit_operands(
        &self,
        mut visit: impl FnMut(Option<&TypeReference>, Option<&TypeReference>),
    ) {
        match self {
            Self::Binary(overloads) => {
                for overload in overloads {
                    visit(
                        Some(overload.left_arg_type()),
                        Some(overload.right_arg_type()),
                    );
                }
            }
            Self::LeftUnary(overloads) => {
                for overload in overloads {
                    visit(Some(overload.arg_type()), None);
                }
            }
            Self::RightUnary(overloads) => {
                for overload in overloads {
                    visit(None, Some(overload.arg_type()));
                }
            }
        }
    }

    pub(crate) fn single_declaration_name(&self) -> Option<&OperatorName> {
        fn shared_name<'a>(
            mut names: impl Iterator<Item = Option<&'a OperatorName>>,
        ) -> Option<&'a OperatorName> {
            let first = names.next()??;
            if names.all(|name| name == Some(first)) {
                Some(first)
            } else {
                None
            }
        }

        match self {
            Self::Binary(entries) => shared_name(
                entries
                    .iter()
                    .map(BinaryOperatorDefinition::declaration_name),
            ),
            Self::LeftUnary(entries) | Self::RightUnary(entries) => shared_name(
                entries
                    .iter()
                    .map(UnaryOperatorDefinition::declaration_name),
            ),
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        match self {
            Self::Binary(entries) => entries.is_empty(),
            Self::LeftUnary(entries) | Self::RightUnary(entries) => entries.is_empty(),
        }
    }

    pub(crate) fn has_operands(
        &self,
        left: Option<&TypeReference>,
        right: Option<&TypeReference>,
    ) -> bool {
        match (self, left, right) {
            (Self::Binary(overloads), Some(left), Some(right)) => {
                overloads.iter().any(|candidate| {
                    candidate.left_arg_type() == left && candidate.right_arg_type() == right
                })
            }
            (Self::LeftUnary(overloads), Some(arg), None)
            | (Self::RightUnary(overloads), None, Some(arg)) => overloads
                .iter()
                .any(|candidate| candidate.arg_type() == arg),
            _ => false,
        }
    }

    pub(crate) fn diagnostic_definition(
        &self,
        name: &OperatorName,
    ) -> ::sql_fun_core::analysis_problem::OperatorDefinition {
        let (left_operand, right_operand) = match self {
            Self::Binary(_) => (true, true),
            Self::LeftUnary(_) => (true, false),
            Self::RightUnary(_) => (false, true),
        };
        ::sql_fun_core::analysis_problem::OperatorDefinition::new(
            name,
            &self.diagnostic_signatures(),
            left_operand,
            right_operand,
        )
    }

    fn diagnostic_signatures(&self) -> Vec<::sql_fun_core::analysis_problem::OperatorSignature> {
        match self {
            Self::Binary(overloads) => overloads
                .iter()
                .map(BinaryOperatorDefinition::diagnostic_signature)
                .collect(),
            Self::LeftUnary(overloads) | Self::RightUnary(overloads) => overloads
                .iter()
                .map(UnaryOperatorDefinition::diagnostic_signature)
                .collect(),
        }
    }

    pub(crate) const fn binary_overloads(&self) -> Option<&[BinaryOperatorDefinition]> {
        match self {
            Self::Binary(overloads) => Some(overloads.as_slice()),
            _ => None,
        }
    }

    /// binary
    #[must_use]
    pub fn binary(binaries: &[BinaryOperatorDefinition]) -> Self {
        Self::Binary(Vec::from_iter(binaries.to_vec()))
    }

    /// left assoc unary
    #[must_use]
    pub fn left_unary(unaries: &[UnaryOperatorDefinition]) -> Self {
        Self::LeftUnary(Vec::from_iter(unaries.to_vec()))
    }

    /// right assoc unary
    #[must_use]
    pub fn right_unary(unaries: &[UnaryOperatorDefinition]) -> Self {
        Self::RightUnary(Vec::from_iter(unaries.to_vec()))
    }
}

impl BinaryOperatorDefinition {
    fn parameter_signature(&self) -> Signature {
        Signature::new(
            &[self.left_arg_type.clone(), self.right_arg_type.clone()],
            &self.result_type,
        )
    }
}

impl UnaryOperatorDefinition {
    fn parameter_signature(&self) -> Signature {
        Signature::new(std::slice::from_ref(&self.arg_type), &self.result_type)
    }
}

impl OperatorDefinition {
    pub(crate) fn parameter_signatures(&self) -> Vec<Signature> {
        match self {
            Self::Binary(overloads) => overloads
                .iter()
                .map(BinaryOperatorDefinition::parameter_signature)
                .collect(),
            Self::LeftUnary(overloads) | Self::RightUnary(overloads) => overloads
                .iter()
                .map(UnaryOperatorDefinition::parameter_signature)
                .collect(),
        }
    }
}
