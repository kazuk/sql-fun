use crate::context::{
    CollationInfoRead, ExtensionInfoRead, ForeignTableInfoRead, LargeObjectInfoRead,
    ObjectInfoRead, OperatorClassInfoRead, OwnershipInfoRead, RoleInfoRead, SchemaInfoRead,
    TablespaceInfoRead, UserMappingInfoRead, ViewDeleteInfoRead, ViewInsertInfoRead,
    ViewMergeInfoRead, ViewUpdateInfoRead,
};
use std::path::Path;

use ::sql_fun_core::SqlFunArgs;

use crate::{
    context::{
        AccessMethodInfoRead, CastInfoRead, ConflictInfoRead, ConversionInfoRead,
        EventTriggerInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead, FunctionInfoRead,
        GetSourcePathWithSpan, GetSourcePathWithSpanOpt, IndexInfoRead, LanguageInfoRead,
        OperatorFamilyInfoRead, OperatorInfoRead, RuleInfoRead, SearchPathRead, SequenceInfoRead,
        TableInfoRead, TextSearchConfigurationInfoRead, TextSearchDictionaryInfoRead,
        TextSearchParserInfoRead, TextSearchTemplateInfoRead, TransformationInfoRead,
        TriggerInfoRead, TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyInfoRead},
    },
    names::FullName,
    sem::{Kind, SourcePathWithSpan, TableId, TypeReference, expand_relation_search_path},
};

/// A catalog object identified by its kind and name alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NamedCatalogKind<'a> {
    /// An explicit schema definition.
    Schema,
    /// Unqualified procedural language.
    Language,
    /// A relation, index, or standalone composite type.
    Relation(Kind),
    /// A named type definition.
    Type,
    /// An installed or declared extension.
    Extension,
    /// A foreign-data wrapper.
    ForeignDataWrapper,
    /// A foreign server.
    ForeignServer,
    /// An access method.
    AccessMethod,
    /// A collation.
    Collation,
    /// An encoding conversion.
    Conversion,
    /// A text search template.
    TextSearchTemplate,
    /// A PostgreSQL text search parser.
    TextSearchParser,
    /// A text search configuration.
    TextSearchConfiguration,
    /// A text search dictionary.
    TextSearchDictionary,
    /// A rule scoped to its owning relation.
    Rule(&'a FullName),
    /// A trigger, optionally scoped to its owning relation.
    Trigger(Option<&'a FullName>),
    /// An access-method-scoped operator class.
    OperatorClass(&'a str),
    /// An access-method-scoped operator family.
    OperatorFamily(&'a str),
}

/// Visitor for one semantic operator signature.
pub type OperatorSignatureVisitor<'a> =
    dyn FnMut(&FullName, Option<&TypeReference>, Option<&TypeReference>) + 'a;

/// Read the database metadata explicitly selected for catalog analysis.
pub trait CatalogMetadataRead {
    /// Resolved metadata for the database selected by the caller.
    fn metadata(&self) -> &::sql_fun_core::SqlFunMetadata;
}

/// Read-only catalog and analysis environment.
///
/// Component traits own catalog operations. This aggregate retains metadata,
/// arguments, and source provenance shared by every catalog consumer.
/// [`crate::context::ParseContext`] adds mutable analysis and publication.
pub trait BaseParseContext:
    SchemaInfoRead
    + TablespaceInfoRead
    + RoleInfoRead
    + OwnershipInfoRead
    + CastInfoRead
    + ConflictInfoRead
    + FunctionInfoRead
    + DependencyInfoRead
    + LanguageInfoRead
    + LargeObjectInfoRead
    + UserMappingInfoRead
    + OperatorClassInfoRead
    + CollationInfoRead
    + ExtensionInfoRead
    + ObjectInfoRead
    + IndexInfoRead
    + OperatorInfoRead
    + RuleInfoRead
    + EventTriggerInfoRead
    + ForeignDataWrapperInfoRead
    + ForeignServerInfoRead
    + ForeignTableInfoRead
    + TransformationInfoRead
    + AccessMethodInfoRead
    + TextSearchTemplateInfoRead
    + TextSearchParserInfoRead
    + ConversionInfoRead
    + TextSearchConfigurationInfoRead
    + TextSearchDictionaryInfoRead
    + OperatorFamilyInfoRead
    + TriggerInfoRead
    + SequenceInfoRead
    + TypeInfoRead
    + TableInfoRead
    + ViewInsertInfoRead
    + ViewUpdateInfoRead
    + ViewDeleteInfoRead
    + ViewMergeInfoRead
    + ViewInfoRead
    + SearchPathRead
    + GetSourcePathWithSpanOpt
    + std::fmt::Debug
{
    /// Exact outgoing targets of a visible table, including its expressions and declarations.
    /// Returns None for an identity absent from this catalog layer and its parents.
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>> {
        let (_, table) = self.get_table_by_id(id)?;
        Some(table.dependency_targets(self))
    }

    /// Resolve a relation key in search-path order across both tables and views.
    fn resolve_relation_name(&self, name: &FullName) -> Option<FullName> {
        expand_relation_search_path(self, name, |key| relation_name_at(self, key))
    }

    /// Return the originating SQL statement for an exact catalog type name.
    ///
    /// Generated array aliases use the effective element type's origin.
    /// Definitions without originating SQL return no location.
    fn type_creation_location(&self, name: &FullName) -> Option<&SourcePathWithSpan> {
        let definition = if let Some(array) = self.array_type_by_catalog_name(name) {
            match array {
                TypeReference::Bound(bound) => self.type_definition_impl(bound.id())?,
                _ => self.get_type_impl(array.full_name()?)?,
            }
        } else {
            self.get_type_impl(name)?
        };
        definition.creation_location(|id| {
            self.get_table_by_id(id)
                .map(|(_, table)| table.get_source_path_with_span())
        })
    }

    /// get context args
    fn get_args(&self) -> &SqlFunArgs;

    /// The selected `PostgreSQL` major and optional prerelease, when known.
    fn postgres_version(&self) -> Option<::sql_fun_core::PostgresVersion> {
        self.get_args()
            .postgres_version(self.metadata())
            .ok()?
            .to_string()
            .parse()
            .ok()
    }

    /// get SQL file path
    fn get_source_file_path(&self) -> Option<&Path>;
}

fn relation_name_at(
    context: &(impl BaseParseContext + ?Sized),
    key: &FullName,
) -> Option<FullName> {
    if context.get_table_impl(key).is_some()
        || context.get_view_impl(key).is_some()
        || context.foreign_table(key).is_some()
    {
        Some(key.clone())
    } else {
        None
    }
}

#[cfg(test)]
mod base_parse_context_tests {
    use crate::{
        context::{OperatorInfoRead, SearchPathWrite, TypeInfoRead},
        sem::{OperatorKind, PgBuiltInType},
        test_helpers::record,
    };

    use crate::{
        names::{FullName, OperatorName, SchemaName},
        sem::{TypeDefinition, TypeReference},
        test_helpers::{TestParseContext, lookup_context},
    };

    #[rstest::rstest]
    #[case::first_schema(&["a", "b", "pg_catalog"], None, Some("a"))]
    #[case::reversed_path(&["b", "a", "pg_catalog"], None, Some("b"))]
    #[case::qualified_outside_path(&["a"], Some("b"), Some("b"))]
    #[case::empty_path(&[], None, Some("pg_catalog"))]
    #[case::implicit_catalog_first(&["a", "b"], None, Some("pg_catalog"))]
    #[case::explicit_catalog_last(&["a", "pg_catalog"], None, Some("a"))]
    #[case::missing_schema(&["a"], Some("absent"), None)]
    #[case::quoted_schema(&["a.b"], Some("a.b"), Some("a.b"))]
    fn canonicalization_retains_the_matched_key(
        #[case] path: &[&str],
        #[case] qualifier: Option<&str>,
        #[case] expected_schema: Option<&str>,
        #[values(false, true)] array: bool,
    ) {
        let mut context = TestParseContext::default();
        let schemas: Vec<_> = path.iter().map(|name| SchemaName::from(name)).collect();
        context.set_search_path(&schemas);
        let declaration = TypeDefinition::builtin(&FullName::from_local_name("item"), None);
        for schema in ["a", "b", "a.b", "pg_catalog"] {
            context.set_get_type_impl_result(&FullName::with_schema(schema, "item"), &declaration);
        }
        let name = match qualifier {
            Some(schema) => FullName::with_schema(schema, "item"),
            None => FullName::from_local_name("item"),
        };
        let expected = expected_schema.map(|schema| {
            TypeReference::concrete_type_ref(&FullName::with_schema(schema, "item"), array)
        });
        assert_eq!(
            context.canonicalize_type_ref(&TypeReference::concrete_type_ref(&name, array)),
            expected
        );
    }

    #[test]
    fn canonicalization_preserves_owned_anonymous_identity() {
        let context = TestParseContext::default();
        let row = record(&PgBuiltInType::int4());
        assert_eq!(context.canonicalize_type_ref(&row), Some(row.clone()));
        let array = row.array_type();
        assert_eq!(context.canonicalize_type_ref(&array), Some(array));
    }
    #[rstest::rstest]
    #[case(&[], None, Some("pg_catalog"))]
    #[case(&["a"], None, Some("pg_catalog"))]
    #[case(&["a", "pg_catalog"], None, Some("a"))]
    #[case(&["b", "a", "pg_catalog"], None, Some("b"))]
    #[case(&["a"], Some("b"), Some("b"))]
    #[case(&["a"], Some("a.b"), Some("a.b"))]
    #[case(&[], Some("Mixed"), Some("Mixed"))]
    #[case(&[], Some("mixed"), None)]
    #[case(&[], Some("PG_CATALOG"), None)]
    #[case(&[], Some("missing"), None)]
    fn operators_follow_routine_search_path(
        #[case] path: &[&str],
        #[case] schema: Option<&str>,
        #[case] expected: Option<&str>,
        #[values((true, true), (true, false), (false, true))] operands: (bool, bool),
    ) {
        let context = lookup_context(path, operands.0, operands.1);
        let name = OperatorName::from_parts(schema, "+");
        let kind = OperatorKind::from_operands(operands.0, operands.1).unwrap();
        let resolved = context.resolve_operator_name(&name, kind);
        assert_eq!(
            resolved,
            expected.map(|schema| OperatorName::from_parts(Some(schema), "+"))
        );
        assert_eq!(
            context.get_operator(&name, kind).is_some(),
            expected.is_some()
        );
        assert!(
            context
                .get_operator(&OperatorName::invalid(), kind)
                .is_none()
        );
    }
}
