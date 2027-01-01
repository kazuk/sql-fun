use crate::{
    catalog_objects::Language,
    context::{
        DeletedCatalogBinding, FrozenCatalogAccess,
        schema_file_context::layered_map::LanguageBinding,
    },
    names::FullName,
    sem::LanguageDefinition,
};

/// Read stored procedural-language definitions.
pub trait LanguageInfoRead {
    /// Return the validated declaration for a visible procedural language.
    fn language_definition(&self, name: &FullName) -> Option<&Language>;

    #[doc(hidden)]
    fn language_binding(
        &self,
        access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<&LanguageBinding>;
    #[doc(hidden)]
    fn deleted_language_binding(
        &self,
        access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<DeletedCatalogBinding<'_, LanguageBinding>>;
    #[doc(hidden)]
    fn language_binding_key(&self, access: FrozenCatalogAccess, id: u64) -> Option<&FullName>;
}

/// Apply validated changes to this catalog component.
pub trait LanguageInfoWrite: Sized {
    /// Store a validated language definition and synchronize its dependencies.
    fn publish_language_definition(&mut self, definition: &LanguageDefinition, is_new: bool);
}
