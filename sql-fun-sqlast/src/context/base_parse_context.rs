use crate::{
    catalog_objects::{Function, Index, Language, Operator, Sequence, Table, Type},
    context::{
        ExtensionInfoRead, ForeignTableInfoRead, ObjectInfoRead, OwnershipInfoRead, RoleInfoRead,
        ViewDeleteInfoRead, ViewInsertInfoRead, ViewMergeInfoRead, ViewUpdateInfoRead,
        schema_file_context::table_dependency_targets,
    },
    sem::{OperatorKind, TableId},
};
use std::path::Path;

use ::sql_fun_core::SqlFunArgs;

use crate::{
    ast::ObjectKind,
    catalog_objects::View,
    context::{
        AccessMethodInfoRead, CastInfoRead, ConflictInfoRead, ConversionInfoRead,
        EventTriggerInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead, FunctionInfoRead,
        GetSourcePathWithSpan, GetSourcePathWithSpanOpt, IndexInfoRead, OperatorFamilyInfoRead,
        OperatorInfoRead, RuleInfoRead, SearchPathRead, SequenceInfoRead, TableInfoRead,
        TextSearchConfigurationInfoRead, TextSearchDictionaryInfoRead, TextSearchParserInfoRead,
        TextSearchTemplateInfoRead, TransformationInfoRead, TriggerInfoRead, TypeInfoRead,
        ViewInfoRead,
        dependency::{DependencyEdge, DependencyIdentity, DependencyRegistration},
    },
    names::{FullName, OperatorName, TableName, ViewName},
    sem::{
        ExactFunction, FunctionOverloadCollection, Kind, SourcePathWithSpan, TypeReference,
        expand_operator_search_path, expand_relation_search_path, expand_search_path_inst,
        expand_type_search_path,
    },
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

/// schema information database
///
/// `BaseParseContext` is a Immutable view of schema information,
///
/// [`crate::context::ParseContext`] presents mutate functions.
///
pub trait BaseParseContext:
    RoleInfoRead
    + OwnershipInfoRead
    + CastInfoRead
    + ConflictInfoRead
    + FunctionInfoRead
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
    /// Look up a PostgreSQL tablespace by its canonical name.
    fn tablespace(&self, _name: &str) -> Option<&crate::catalog_objects::Tablespace> {
        None
    }

    /// Resolve a PostgreSQL tablespace identity in the effective catalog.
    fn tablespace_by_id(
        &self,
        _id: crate::catalog_objects::TablespaceId,
    ) -> Option<&crate::catalog_objects::Tablespace> {
        None
    }

    /// Look up the placement recorded for a relation.
    fn relation_tablespace(
        &self,
        relation: &DependencyIdentity,
    ) -> Option<crate::catalog_objects::TablespaceId> {
        self.dependency_targets(relation).iter().find_map(|target| {
            if let DependencyIdentity::Tablespace(id) = target {
                Some(*id)
            } else {
                None
            }
        })
    }

    /// Enumerate operator signatures supplied by this layer.
    fn local_operators(&self, _visit: &mut OperatorSignatureVisitor<'_>) {}

    /// Enumerate retained routine definitions supplied by this layer.
    fn local_routines(&self, _visit: &mut dyn FnMut(&FullName, &Function)) {}

    /// Scan this layer's named objects for external listing and inspection.
    /// Cost grows with the layer size. Internal analysis must use targeted lookups.
    fn local_named_objects(&self, _visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName)) {
        #[cfg(test)]
        panic!("This API is for external use only");
    }

    /// Visit candidate schema keys across layers, including the method for access-method objects.
    /// Callers check visibility against the effective catalog.
    fn visit_schema_keys(&self, _visit: &mut dyn FnMut(&FullName, Option<&str>)) {}

    /// Return the validated declaration for a visible procedural language.
    fn language_definition(&self, _name: &FullName) -> Option<&Language> {
        None
    }

    /// Direct dependency registrations for a canonical target.
    fn registered_dependents(&self, _target: &DependencyIdentity) -> &[DependencyRegistration] {
        &[]
    }

    /// Targets on which the given dependent is directly registered.
    fn dependency_targets(&self, _dependent: &DependencyIdentity) -> &[DependencyIdentity] {
        &[]
    }

    /// Exact outgoing targets of a visible table, including its expressions and declarations.
    /// Returns None for an identity absent from this catalog layer and its parents.
    fn table_dependency_targets(&self, id: TableId) -> Option<Vec<DependencyIdentity>> {
        let (_, table) = self.get_table_by_id(id)?;
        Some(table_dependency_targets(self, table))
    }

    /// Bind a named type dependency to the visible declaration.
    #[doc(hidden)]
    fn bind_type_dependency(&self, identity: &DependencyIdentity) -> DependencyIdentity {
        if let DependencyIdentity::Type(reference) = identity
            && let Some(name) = reference.full_name()
            && let Some(id) = self.type_id_impl(name)
        {
            return DependencyIdentity::Type(TypeReference::bound(
                id,
                reference.is_array() == Some(true),
            ));
        }
        identity.clone()
    }

    /// Direct relationships whose target is the given object.
    fn direct_dependents(&self, target: &DependencyIdentity) -> Vec<DependencyEdge> {
        let target = &self.bind_type_dependency(target);
        self.registered_dependents(target)
            .iter()
            .map(|registration| DependencyEdge::new(target, registration))
            .collect()
    }

    /// Direct relationships whose dependent is the given object.
    fn direct_dependencies(&self, dependent: &DependencyIdentity) -> Vec<DependencyEdge> {
        let dependent = &self.bind_type_dependency(dependent);
        self.dependency_targets(dependent)
            .iter()
            .flat_map(|target| {
                self.registered_dependents(target)
                    .iter()
                    .filter(|registration| registration.dependent() == dependent)
                    .map(|registration| DependencyEdge::new(target, registration))
            })
            .collect()
    }

    /// Resolve an exact SQLite relation key using ASCII case-insensitive identifiers.
    fn sqlite_relation_identity(&self, name: &FullName) -> Option<FullName>;

    /// Resolved metadata for the database selected by the caller.
    fn metadata(&self) -> &::sql_fun_core::SqlFunMetadata;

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

    /// Whether another relation in the same namespace has this constraint name.
    fn constraint_name_exists_in_namespace(&self, target: &FullName, name: &str) -> bool {
        let Some(ids) = self.constraint_bindings(&target.replace_local_name(name)) else {
            return false;
        };
        ids.len() > 1
            || ids.iter().any(|id| {
                self.get_table_by_id(*id)
                    .is_some_and(|(key, _)| key != target)
            })
    }

    /// get SQL file path
    fn get_source_file_path(&self) -> Option<&Path>;

    /// Look up an operator through the effective routine search path.
    /// Qualified names are looked up directly without selecting another schema.
    fn get_operator(&self, name: &OperatorName, kind: OperatorKind) -> Option<&Operator> {
        expand_operator_search_path(self, name, |key| self.get_operator_op(key, kind))
    }

    /// Retain the exact catalog identity selected for an operator reference.
    fn resolve_operator_name(
        &self,
        name: &OperatorName,
        kind: OperatorKind,
    ) -> Option<OperatorName> {
        expand_operator_search_path(self, name, |key| {
            self.get_operator_op(key, kind)?;
            Some(key.clone())
        })
    }

    /// Non-null result guarantee for the operator selected by name resolution.
    fn resolved_operator_result_is_not_null(&self, name: &OperatorName) -> Option<bool> {
        let name = self.resolve_operator_name(name, OperatorKind::Binary)?;
        self.operator_result_is_not_null(&name)
    }

    /// get type by name
    fn get_type(&self, key: &FullName) -> Option<&Type> {
        self.get_declared_type(key)
            .filter(|definition| !definition.is_shell())
    }

    /// Look up a declared type, including an incomplete PostgreSQL shell.
    fn get_declared_type(&self, key: &FullName) -> Option<&Type> {
        expand_type_search_path(self, key, |k| self.get_type_impl(k))
    }

    /// Look up an index, expanding unqualified names through the active search path.
    /// Explicitly qualified names are read directly.
    fn get_index(&self, name: &FullName) -> Option<&Index> {
        expand_relation_search_path(self, name, |key| self.get_index_impl(key))
    }

    /// Resolve a type to the exact qualified catalog key selected by the search path.
    fn resolve_type_name(&self, name: &FullName) -> Option<FullName> {
        self.resolve_declared_type_name(name, false)
    }

    /// Resolve a function signature's type, allowing a scalar shell when requested.
    fn resolve_declared_type_name(&self, name: &FullName, allow_shell: bool) -> Option<FullName> {
        expand_type_search_path(self, name, |key| {
            Some((key.clone(), self.get_type_impl(key)?))
        })
        .filter(|(_, definition)| allow_shell || !definition.is_shell())
        .map(|(key, _)| key)
    }

    /// Resolve a written signature type, including PostgreSQL array catalog names.
    fn resolve_signature_type(
        &self,
        name: &FullName,
        array: bool,
        allow_shell: bool,
    ) -> Option<TypeReference> {
        resolve_type_reference(self, name, array, allow_shell, true)
    }

    /// Resolve an installed table using the relation search path.
    fn get_table(&self, name: &TableName) -> Option<&Table> {
        expand_relation_search_path(self, name.full_name(), |key| self.get_table_impl(key))
    }

    /// Resolve a table to the qualified catalog key that matched the search path.
    /// A stored declaration can itself have an unqualified name.
    fn resolve_table_name(&self, name: &TableName) -> Option<TableName> {
        expand_relation_search_path(self, name.full_name(), |key| {
            self.get_table_impl(key)?;
            Some(TableName::from(key.clone()))
        })
    }

    /// Resolve a relation key in search-path order across both tables and views.
    fn resolve_relation_name(&self, name: &FullName) -> Option<FullName> {
        expand_relation_search_path(self, name, |key| relation_name_at(self, key))
    }

    /// get `CREATE VIEW` statement by view name
    fn get_view(&self, key: &ViewName) -> Option<&View> {
        expand_relation_search_path(self, key.full_name(), |key| self.get_view_impl(key))
    }

    /// get `CREATE SEQUENCE` statement by sequence name
    fn get_sequence(&self, seq_name: &FullName) -> Option<&Sequence> {
        expand_relation_search_path(self, seq_name, |key| self.get_sequence_impl(key))
    }

    /// get `CREATE FUNCTION` statement by function name
    fn get_function_by_name(&self, name: &FullName) -> Option<FunctionOverloadCollection> {
        expand_search_path_inst(self, name, |key| self.get_function_impl(key))
    }

    /// Compare type references against this catalog's nominal identities.
    #[doc(hidden)]
    fn same_catalog_type(&self, left: &TypeReference, right: &TypeReference) -> bool {
        if left.binding_failed() || right.binding_failed() {
            return false;
        }
        if left == right {
            return true;
        }
        let key = |reference: &TypeReference| match reference {
            TypeReference::Bound(reference) => Some((reference.id(), reference.is_array())),
            _ => Some((
                self.type_id_impl(reference.full_name()?)?,
                reference.is_array()?,
            )),
        };
        key(left).is_some_and(|identity| key(right) == Some(identity))
    }

    /// Compare two exact signatures, including missing argument positions.
    #[doc(hidden)]
    fn same_catalog_signature(
        &self,
        left: &[Option<TypeReference>],
        right: &[Option<TypeReference>],
    ) -> bool {
        left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .all(|(left, right)| match (left, right) {
                    (Some(left), Some(right)) => self.same_catalog_type(left, right),
                    (None, None) => true,
                    _ => false,
                })
    }

    /// Find the first visible overload with the exact input types.
    fn find_exact_function(
        &self,
        name: &FullName,
        arguments: &[Option<TypeReference>],
    ) -> Option<ExactFunction> {
        expand_search_path_inst(self, name, |key| {
            // Lookup must stop at an exact procedure even when expression
            // function lookup omits procedures from its overload collection.
            if self
                .ownership_definitions(ObjectKind::PROCEDURE, key)
                .iter()
                .any(|definition| {
                    definition
                        .identity()
                        .arguments()
                        .is_some_and(|declared| self.same_catalog_signature(declared, arguments))
                })
            {
                return Some(None);
            }
            self.get_function_impl(key)?
                .exact_function(key, |declared| {
                    self.same_catalog_signature(declared, arguments)
                })
                .map(Some)
        })
        .flatten()
    }

    /// get resolved function name
    fn resolve_function_name_with_search_path(&self, fun_name: &FullName) -> FullName {
        if fun_name.schema().is_some() {
            return fun_name.clone();
        }

        expand_search_path_inst(self, fun_name, |key| {
            self.get_function_impl(key).map(|_| key.clone())
        })
        .unwrap_or_else(|| fun_name.clone())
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

    /// Canonicalize a concrete reference through the search path; preserve owned definitions.
    fn canonicalize_type_ref(&self, type_ref: &TypeReference) -> Option<TypeReference> {
        if type_ref.is_dynamic() || matches!(type_ref, TypeReference::Bound(_)) {
            return Some(type_ref.clone());
        }
        let name = type_ref.full_name()?;
        let array = type_ref.is_array().unwrap_or(false);
        resolve_type_reference(self, name, array, false, false)
    }
}

fn resolve_type_reference(
    context: &(impl BaseParseContext + ?Sized),
    name: &FullName,
    array: bool,
    allow_shell: bool,
    require_array_type: bool,
) -> Option<TypeReference> {
    expand_type_search_path(context, name, |key| {
        if let Some(reference) = context.array_type_by_catalog_name(key) {
            return Some(if array { None } else { Some(reference) });
        }
        let definition = context.get_type_impl(key)?;
        let valid = if array && require_array_type {
            definition.has_postgres_array_type()
        } else {
            allow_shell || !definition.is_shell()
        };
        // An unusable type still shadows later schemas.
        Some(if valid {
            Some(TypeReference::concrete_type_ref(key, array))
        } else {
            None
        })
    })
    .flatten()
}

#[cfg(test)]
mod base_parse_context_tests {
    use crate::{
        sem::{OperatorKind, PgBuiltInType},
        test_helpers::record,
    };

    use crate::{
        context::{BaseParseContext, ParseContext},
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
