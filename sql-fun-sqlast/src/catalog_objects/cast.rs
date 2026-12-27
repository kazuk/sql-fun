//! Installed cast declarations.
use std::sync::Arc;

use crate::{
    context::ParseContext,
    sem::{CastContext, CastFunction, CastMethod, CreateCast, OwnershipIdentity, ResolvedCast},
};

/// An installed declaration keyed by source and target in its catalog.
#[derive(Debug, Clone)]
pub struct Cast {
    cast_context: CastContext,
    method: Option<CastMethod>,
    function: Option<CastFunction>,
}

impl Cast {
    pub(crate) fn from_create_cast(statement: &CreateCast, _context: &impl ParseContext) -> Self {
        let (_, _, definition) = statement.entry();
        Self {
            cast_context: definition.context(),
            method: definition.method(),
            function: definition.conversion_function().cloned(),
        }
    }

    /// Create a declaration with no specified conversion method.
    #[must_use]
    pub const fn new(cast_context: CastContext) -> Self {
        Self {
            cast_context,
            method: None,
            function: None,
        }
    }

    pub(crate) fn declared(cast_context: CastContext, method: CastMethod) -> Self {
        Self {
            method: Some(method),
            ..Self::new(cast_context)
        }
    }

    pub(crate) fn function(cast_context: CastContext, function: &CastFunction) -> Self {
        Self {
            function: Some(function.clone()),
            ..Self::declared(cast_context, CastMethod::Function)
        }
    }

    pub(crate) fn resolve_direct(&self) -> ResolvedCast {
        ResolvedCast::direct(self)
    }

    /// Conversion mechanism recorded on the declaration.
    #[must_use]
    pub const fn method(&self) -> Option<CastMethod> {
        self.method
    }

    /// Original builtin conversion signature, if recorded.
    #[must_use]
    pub fn builtin_signature(&self) -> Option<&str> {
        match &self.function {
            Some(CastFunction::Builtin(signature)) => Some(signature),
            _ => None,
        }
    }

    /// Backing routine for a schema-declared function cast.
    pub fn schema_function(&self) -> Option<&OwnershipIdentity> {
        self.schema_function_arc().map(Arc::as_ref)
    }

    pub(crate) const fn schema_function_arc(&self) -> Option<&Arc<OwnershipIdentity>> {
        match &self.function {
            Some(CastFunction::Schema(identity)) => Some(identity),
            _ => None,
        }
    }

    pub(crate) fn may_return_null_for_non_null_input(&self, context: &impl ParseContext) -> bool {
        self.function
            .as_ref()
            .is_some_and(|function| function.may_return_null_for_non_null_input(context))
    }

    pub(crate) const fn has_conversion_method(&self) -> bool {
        self.method.is_some()
    }

    pub(crate) const fn is_implicit_binary(&self) -> bool {
        self.use_in_implicit() && matches!(self.method, Some(CastMethod::Binary))
    }

    /// Whether the declaration is eligible for explicit coercion.
    #[must_use]
    pub const fn use_in_explicit(&self) -> bool {
        self.cast_context.use_in_explicit()
    }

    /// Whether the declaration is eligible for implicit coercion.
    #[must_use]
    pub const fn use_in_implicit(&self) -> bool {
        self.cast_context.use_in_implicit()
    }

    /// Declared coercion context.
    #[must_use]
    pub const fn context(&self) -> CastContext {
        self.cast_context
    }
}
