//! Installed cast declarations.
use crate::{
    context::ParseContext,
    sem::{
        CastContext, CastDefinition, CastMethod, CreateCast, OwnershipIdentity, ResolvedCast,
        cast::CastFunction,
    },
};

/// An installed declaration keyed by source and target in its catalog.
#[derive(Debug, Clone)]
pub struct Cast {
    definition: CastDefinition,
}

impl Cast {
    pub(crate) fn from_create_cast(statement: &CreateCast, _context: &impl ParseContext) -> Self {
        let (_, _, definition) = statement.entry();
        Self {
            definition: definition.clone(),
        }
    }

    /// Create a declaration with no specified conversion method.
    #[must_use]
    pub const fn new(context: CastContext) -> Self {
        Self {
            definition: CastDefinition::new(context),
        }
    }

    pub(crate) fn declared(context: CastContext, method: CastMethod) -> Self {
        Self {
            definition: CastDefinition::declared(context, method),
        }
    }

    pub(crate) fn function(context: CastContext, function: CastFunction) -> Self {
        Self {
            definition: CastDefinition::function(context, function),
        }
    }

    pub(crate) fn resolve_direct(&self) -> ResolvedCast {
        ResolvedCast::direct(&self.definition)
    }

    /// Conversion mechanism recorded on the declaration.
    #[must_use]
    pub const fn method(&self) -> Option<CastMethod> {
        self.definition.method()
    }

    /// Original builtin conversion signature, if recorded.
    #[must_use]
    pub fn builtin_signature(&self) -> Option<&str> {
        self.definition.builtin_signature()
    }

    /// Backing routine for a schema-declared function cast.
    pub fn schema_function(&self) -> Option<&OwnershipIdentity> {
        self.definition.schema_function()
    }

    pub(crate) const fn has_conversion_method(&self) -> bool {
        self.definition.has_conversion_method()
    }

    pub(crate) const fn is_implicit_binary(&self) -> bool {
        self.definition.is_implicit_binary()
    }

    /// Whether the declaration is eligible for explicit coercion.
    #[must_use]
    pub const fn use_in_explicit(&self) -> bool {
        self.definition.use_in_explicit()
    }

    /// Whether the declaration is eligible for implicit coercion.
    #[must_use]
    pub const fn use_in_implicit(&self) -> bool {
        self.definition.use_in_implicit()
    }

    /// Declared coercion context.
    #[must_use]
    pub const fn context(&self) -> CastContext {
        self.definition.context()
    }
}

#[cfg(test)]
impl From<CastDefinition> for Cast {
    fn from(definition: CastDefinition) -> Self {
        Self { definition }
    }
}
