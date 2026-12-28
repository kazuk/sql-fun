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
pub struct OperatorClass {
    #[serde(skip)]
    id: Option<OperatorClassId>,
    schema: String,
    name: String,
    access_method: String,
    family: OperatorFamilyIdentity,
    input_type: CatalogTypeIdentity,
    default: bool,
    key_type: Option<CatalogTypeIdentity>,
    #[serde(skip)]
    declared_input: Option<TypeReference>,
    #[serde(skip)]
    declared_storage: Option<TypeReference>,
}

impl OperatorClass {
    pub(crate) fn from_definition(
        definition: &OperatorClassDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: None,
            schema: definition.schema().to_owned(),
            name: definition.name().to_owned(),
            access_method: definition.access_method().to_owned(),
            family: definition.family().clone(),
            input_type: definition.input_type().clone(),
            default: definition.default(),
            key_type: definition.key_type().clone(),
            declared_input: definition.declared_input().clone(),
            declared_storage: definition.declared_storage().clone(),
        }
    }

    pub(crate) const fn id(&self) -> Option<OperatorClassId> {
        self.id
    }

    pub(crate) const fn bind(&mut self, id: OperatorClassId) {
        self.id = Some(id);
    }

    pub(crate) const fn is_system_required(&self) -> bool {
        // Deserialization skips declared_input; every master class is fixed,
        // including classes outside pg_catalog.
        self.declared_input.is_none()
    }

    pub(crate) fn rename(&mut self, name: &FullName) {
        self.schema = name
            .schema()
            .expect("qualified operator class")
            .as_str()
            .to_owned();
        self.name = name.name().as_str().to_owned();
    }

    pub(crate) fn set_family(&mut self, family: &OperatorFamilyKey) {
        self.family.set_name(family.name());
    }

    pub(crate) fn belongs_to(&self, key: &OperatorFamilyKey) -> bool {
        self.family.access_method() == key.method() && self.family.qualified_name() == *key.name()
    }

    pub(crate) fn input_reference(&self) -> TypeReference {
        self.declared_input
            .clone()
            .unwrap_or_else(|| self.input_type.type_reference())
    }
}

#[cfg(test)]
mod test_extracted_class_input {
    use crate::{catalog_objects::OperatorClass, names::FullName, sem::TypeReference};

    #[test]
    fn uses_catalog_array_element_even_when_the_name_has_no_underscore() -> testresult::TestResult {
        let class: OperatorClass = serde_json::from_value(serde_json::json!({
            "schema": "public", "name": "widgets", "access_method": "btree",
            "family": {"schema": "public", "name": "widgets", "access_method": "btree"},
            "input_type": {
                "schema": "public", "name": "array_catalog_name",
                "array_element": {"schema": "public", "name": "widget"}
            },
            "default": true, "key_type": null
        }))?;
        assert_eq!(
            class.input_reference(),
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "widget"), true,)
        );
        assert_ne!(
            class.input_reference(),
            TypeReference::concrete_type_ref(
                &FullName::with_schema("public", "array_catalog_name"),
                false,
            )
        );
        Ok(())
    }
}

impl OperatorClass {
    pub(crate) fn declared_type_references(&self) -> impl Iterator<Item = &TypeReference> {
        self.declared_input.iter().chain(&self.declared_storage)
    }

    /// Retained `schema` catalog property.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// Retained `name` catalog property.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Retained `access_method` catalog property.
    pub fn access_method(&self) -> &str {
        &self.access_method
    }

    /// Retained `family` catalog property.
    pub const fn family(&self) -> &OperatorFamilyIdentity {
        &self.family
    }

    /// Retained `input_type` catalog property.
    pub const fn input_type(&self) -> &CatalogTypeIdentity {
        &self.input_type
    }

    /// Retained `default` catalog property.
    pub const fn default(&self) -> bool {
        self.default
    }

    /// Retained `key_type` catalog property.
    pub const fn key_type(&self) -> &Option<CatalogTypeIdentity> {
        &self.key_type
    }

    /// Exact schema-qualified catalog name, without display-string parsing.
    pub fn qualified_name(&self) -> FullName {
        FullName::with_schema(&self.schema, &self.name)
    }
}
