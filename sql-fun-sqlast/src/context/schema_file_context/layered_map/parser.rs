//! Keep effective parser names and stable identities in the shared layered map.

use crate::{
    catalog_objects::TextSearchParser,
    context::{
        FrozenBaseContext, TextSearchParserDeletion, TextSearchParserInfoRead,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    names::FullName,
    sem::{AnalysisError, SourcePathWithSpan, TextSearchParserId},
};

impl Definition<FullName> for TextSearchParser {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.text_search_parser(key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &FullName,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        let deletion = base.deleted_text_search_parser(key)?;
        Some((deletion.definition(), deletion.source()))
    }
}

impl IdentifiedDefinition<FullName> for TextSearchParser {
    type Id = TextSearchParserId;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&FullName> {
        Some(base.text_search_parser_by_id(id)?.name())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ParserCatalog(LayeredCatalogMap<FullName, TextSearchParser>);

impl ParserCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn get(&self, name: &FullName) -> Option<&TextSearchParser> {
        self.0.get(name)
    }

    pub(crate) fn by_id(&self, id: TextSearchParserId) -> Option<&TextSearchParser> {
        Some(self.0.by_id(id)?.1)
    }

    pub(crate) fn insert(&mut self, definition: &TextSearchParser) {
        self.0.insert(definition.name(), definition.clone());
    }

    pub(in crate::context) fn remove(
        &mut self,
        id: TextSearchParserId,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let Some((key, definition)) = self.0.by_id(id) else {
            return Err(AnalysisError::unexpected_input_error(
                "text search parser scheduled for removal is missing",
            ));
        };
        if self
            .0
            .remove(&key.clone(), definition.clone(), source.cloned())
            .is_none()
        {
            return Err(AnalysisError::unexpected_input_error(
                "missing text search parser during removal",
            ));
        }
        Ok(())
    }

    pub(in crate::context) fn rename(
        &mut self,
        id: TextSearchParserId,
        new: &FullName,
    ) -> Result<(), RekeyError> {
        let mut definition = self.by_id(id).ok_or(RekeyError::MissingSource)?.clone();
        self.0.rekey(definition.name(), new)?;
        definition.set_catalog_name(new);
        self.insert(&definition);
        Ok(())
    }

    pub(crate) fn deleted(&self, name: &FullName) -> Option<TextSearchParserDeletion<'_>> {
        let (definition, source) = self.0.deleted(name)?;
        Some(TextSearchParserDeletion::new(definition, source))
    }

    #[cfg(not(test))]
    pub(in crate::context) fn visit_local(&self, visit: &mut dyn FnMut(&TextSearchParser)) {
        for (_, slot) in self.0.slots.iter() {
            if let Some(definition) = slot.live() {
                visit(definition);
            }
        }
    }
}
