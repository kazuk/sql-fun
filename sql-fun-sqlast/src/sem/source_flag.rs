//! Lexical provenance is retained for edits but excluded from semantic equality.
use crate::sem::definition::Catalog;
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SourceFlag(bool);
impl SourceFlag {
    pub(crate) const fn new(value: bool) -> Self {
        Self(value)
    }
    pub(crate) const fn get(self) -> bool {
        self.0
    }
}
impl PartialEq for SourceFlag {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}
impl Eq for SourceFlag {}
impl std::hash::Hash for SourceFlag {
    fn hash<H: std::hash::Hasher>(&self, _state: &mut H) {}
}

impl crate::sem::definition::Definition for SourceFlag {
    fn serialize_definition<S: ::serde::Serializer>(
        &self,
        serializer: S,
        _catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(self.get())
    }
}
