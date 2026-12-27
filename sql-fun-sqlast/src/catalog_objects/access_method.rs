use crate::{
    context::ParseContext,
    sem::{AccessMethodDefinition, AccessMethodKind},
};

/// An installed database-wide access method.
#[derive(Clone, Debug)]
pub struct AccessMethod(AccessMethodDefinition);

impl AccessMethod {
    pub(crate) fn from_definition(
        definition: &AccessMethodDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    pub(crate) fn with_builtin_snapshot(self, builtin: bool) -> Self {
        Self(self.0.with_builtin_snapshot(builtin))
    }

    pub(crate) const fn is_builtin(&self) -> bool {
        self.0.is_builtin()
    }

    /// Normalized SQL identifier and catalog key.
    #[must_use]
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// The declared access-method kind.
    #[must_use]
    pub const fn kind(&self) -> AccessMethodKind {
        self.0.kind()
    }

    /// Written handler identifier components, including any qualification.
    #[must_use]
    pub fn handler(&self) -> &[String] {
        self.0.handler()
    }
}
