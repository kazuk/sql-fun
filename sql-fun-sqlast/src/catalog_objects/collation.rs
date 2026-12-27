use crate::{
    context::{BaseParseContext, ParseContext},
    names::FullName,
    sem::CollationDefinition,
};

/// An installed collation and its provider and locale properties.
#[derive(Debug, Clone, Eq, PartialEq, serde::Deserialize)]
#[serde(transparent)]
pub struct Collation(CollationDefinition);

impl Collation {
    pub(crate) fn from_definition(
        definition: &CollationDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    pub(crate) fn copy_as(&self, name: &FullName) -> Self {
        Self(self.0.copy_as(name))
    }

    pub(crate) fn definition_for_copy(&self, name: &FullName) -> CollationDefinition {
        self.0.copy_as(name)
    }

    pub(crate) fn is_system_required(&self, context: &impl BaseParseContext) -> bool {
        self.0.is_system_required(context)
    }

    pub(crate) fn matches_name(&self, name: &FullName) -> bool {
        self.0.matches_name(name)
    }

    /// Retained `schema` catalog property.
    pub fn schema(&self) -> &str {
        self.0.schema()
    }
    /// Retained `name` catalog property.
    pub fn name(&self) -> &str {
        self.0.name()
    }
    /// Retained `encoding` catalog property.
    pub const fn encoding(&self) -> i32 {
        self.0.encoding()
    }
    /// Retained `provider` catalog property.
    pub fn provider(&self) -> &str {
        self.0.provider()
    }
    /// Retained `deterministic` catalog property.
    pub const fn deterministic(&self) -> bool {
        self.0.deterministic()
    }
    /// Retained `collate` catalog property.
    pub const fn collate(&self) -> &Option<String> {
        self.0.collate()
    }
    /// Retained `ctype` catalog property.
    pub const fn ctype(&self) -> &Option<String> {
        self.0.ctype()
    }
    /// Retained `locale` catalog property.
    pub const fn locale(&self) -> &Option<String> {
        self.0.locale()
    }
    /// Retained `icu_rules` catalog property.
    pub const fn icu_rules(&self) -> &Option<String> {
        self.0.icu_rules()
    }
    /// Retained `version` catalog property.
    pub const fn version(&self) -> &Option<String> {
        self.0.version()
    }
    /// Exact schema-qualified catalog name, without display-string parsing.
    pub fn qualified_name(&self) -> FullName {
        self.0.qualified_name()
    }
}
