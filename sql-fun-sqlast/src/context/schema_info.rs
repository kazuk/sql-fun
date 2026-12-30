use crate::{
    catalog_objects::{
        Collation, Conversion, ForeignTable, Function, Index, OperatorClass, OperatorFamily,
        Sequence, Table, TextSearchConfiguration, TextSearchDictionary, TextSearchParser,
        TextSearchTemplate, Type, View,
    },
    names::FullName,
    sem::{OperatorIdentity, OwnershipIdentity},
};

/// A visible object registered as a member of a schema.
pub enum SchemaMember<'a> {
    /// A table and its effective catalog name.
    Table(&'a FullName, &'a Table),
    /// A view or materialized view and its effective catalog name.
    View(&'a FullName, &'a View),
    /// A sequence and its effective catalog name.
    Sequence(&'a FullName, &'a Sequence),
    /// A routine overload and its effective definition.
    Routine(&'a OwnershipIdentity, &'a Function),
    /// A foreign table and its effective catalog name.
    ForeignTable(&'a FullName, &'a ForeignTable),
    /// A type and its effective catalog name.
    Type(&'a FullName, &'a Type),
    /// An index.
    Index(&'a Index),
    /// A collation.
    Collation(&'a Collation),
    /// An encoding conversion.
    Conversion(&'a Conversion),
    /// A text search parser.
    TextSearchParser(&'a TextSearchParser),
    /// A text search template.
    TextSearchTemplate(&'a TextSearchTemplate),
    /// A text search dictionary.
    TextSearchDictionary(&'a TextSearchDictionary),
    /// A text search configuration and its effective catalog name.
    TextSearchConfiguration(&'a FullName, &'a TextSearchConfiguration),
    /// An operator overload.
    Operator(Box<OperatorIdentity>),
    /// An operator class.
    OperatorClass(&'a OperatorClass),
    /// An operator family.
    OperatorFamily(&'a OperatorFamily),
}

/// Reads effective schema membership without enumerating unrelated objects.
pub trait SchemaInfoRead {
    /// Resolved live members registered directly against the given schema.
    fn schema_members(&self, _schema: &str) -> Vec<SchemaMember<'_>> {
        Vec::new()
    }
}
