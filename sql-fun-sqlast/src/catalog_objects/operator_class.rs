use crate::{
    context::ParseContext,
    names::FullName,
    sem::{
        CatalogTypeIdentity, OperatorClassDefinition, OperatorClassId, OperatorFamilyIdentity,
        OperatorFamilyKey, TypeReference,
    },
};

/// An installed operator class and its family, input type and default bindings.
#[derive(Debug, Clone, Eq, PartialEq, serde::Deserialize)]
#[serde(transparent)]
pub struct OperatorClass(OperatorClassDefinition);

impl OperatorClass {
    pub(crate) fn from_definition(
        definition: &OperatorClassDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(definition.clone())
    }

    pub(crate) const fn id(&self) -> Option<OperatorClassId> {
        self.0.id()
    }

    pub(crate) const fn bind(&mut self, id: OperatorClassId) {
        self.0.bind(id);
    }

    pub(crate) const fn is_system_required(&self) -> bool {
        self.0.is_system_required()
    }

    pub(crate) fn rename(&mut self, name: &FullName) {
        self.0.rename(name);
    }

    pub(crate) fn set_family(&mut self, family: &OperatorFamilyKey) {
        self.0.set_family(family);
    }

    pub(crate) fn belongs_to(&self, key: &OperatorFamilyKey) -> bool {
        self.0.belongs_to(key)
    }

    pub(crate) fn input_reference(&self) -> TypeReference {
        self.0.input_reference()
    }

    /// Retained `schema` catalog property.
    pub fn schema(&self) -> &str {
        self.0.schema()
    }

    /// Retained `name` catalog property.
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Retained `access_method` catalog property.
    pub fn access_method(&self) -> &str {
        self.0.access_method()
    }

    /// Retained `family` catalog property.
    pub const fn family(&self) -> &OperatorFamilyIdentity {
        self.0.family()
    }

    /// Retained `input_type` catalog property.
    pub const fn input_type(&self) -> &CatalogTypeIdentity {
        self.0.input_type()
    }

    /// Retained `default` catalog property.
    pub const fn default(&self) -> bool {
        self.0.default()
    }

    /// Retained `key_type` catalog property.
    pub const fn key_type(&self) -> &Option<CatalogTypeIdentity> {
        self.0.key_type()
    }

    /// Exact schema-qualified catalog name, without display-string parsing.
    pub fn qualified_name(&self) -> FullName {
        self.0.qualified_name()
    }
}
