use crate::{
    context::ParseContext,
    sem::{AccessMethodDefinition, AccessMethodKind},
};

/// An installed database-wide access method.
#[derive(Clone, Debug)]
pub struct AccessMethod {
    name: String,
    kind: AccessMethodKind,
    handler: Vec<String>,
    builtin: bool,
}

impl AccessMethod {
    pub(crate) fn from_definition(
        definition: &AccessMethodDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            name: definition.name().to_owned(),
            kind: definition.kind(),
            handler: definition.handler().to_vec(),
            builtin: false,
        }
    }

    pub(crate) const fn with_builtin_snapshot(mut self, builtin: bool) -> Self {
        self.builtin = builtin;
        self
    }

    pub(crate) const fn is_builtin(&self) -> bool {
        self.builtin
    }

    /// Normalized SQL identifier and catalog key.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The declared access-method kind.
    #[must_use]
    pub const fn kind(&self) -> AccessMethodKind {
        self.kind
    }

    /// Written handler identifier components, including any qualification.
    #[must_use]
    pub fn handler(&self) -> &[String] {
        &self.handler
    }
}
