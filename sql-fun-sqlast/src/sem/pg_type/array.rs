use crate::{
    context::{ResolvedTypeReference, TypeInfoRead},
    names::TableName,
    sem::TypeReference,
};

/// A structural array with a fully retained element type.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ArrayTypeDefinition {
    element: TypeReference,
    #[serde(skip)]
    bound_element: Option<ResolvedTypeReference>,
}

impl ArrayTypeDefinition {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.element.rename_relation(old, new);
    }

    pub(crate) fn new(element: &TypeReference) -> Self {
        Self {
            element: element.clone(),
            bound_element: None,
        }
    }

    pub(super) fn bind_element(&mut self, catalog: &impl TypeInfoRead) {
        if self.bound_element.is_none() {
            self.bound_element = ResolvedTypeReference::bind(catalog, &self.element);
            self.element.bind_structural_members(catalog);
        }
    }

    pub(super) fn project_element(&mut self, catalog: &impl TypeInfoRead) -> bool {
        if let Some(bound) = self.bound_element {
            if let Some(element) = bound.named_reference(catalog) {
                self.element = element;
                return true;
            }
            return false;
        }
        self.element.project_structural_members(catalog)
    }

    /// The element's identity, including anonymous record fields.
    #[must_use]
    pub const fn element(&self) -> &TypeReference {
        &self.element
    }
}
