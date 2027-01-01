#[cfg(test)]
use crate::context::CastDeclarationLayer;
use crate::{
    catalog_objects::{
        AccessMethod, EventTrigger, ForeignDataWrapper, Index, Language, Rule, Schema, Sequence,
        Table, Tablespace, TextSearchDictionary, Trigger, Type,
    },
    context::{
        BaseContext, BaseParseContext, CatalogLayerAccess, FrozenPendingSqliteForeignKeys, TypeId,
        schema_file_context::PendingSqliteForeignKeys,
    },
    names::FullName,
    sem::{OwnedObjectDefinition, OwnershipIdentity, SequenceId, TableId, TypeReference},
};
use std::sync::Arc;

/// An owned, immutable schema context that can be shared across threads.
///
/// Cloning a handle shares the same catalog without copying its contents. Each
/// clone keeps the catalog alive independently of the original handle. Reads
/// borrow from the handle, so returned references cannot outlive that handle.
///
/// Convert an initialized [`BaseContext`] by value to freeze its builtin catalog.
/// A frozen context exposes only [`BaseParseContext`] reads; it cannot be thawed
/// or used to extract or mutably access the underlying catalog.
///
/// Retained args and metadata describe how this catalog was built. They are
/// historical evidence, not initialization inputs for a new analysis context.
///
/// # Examples
///
/// Given a builder over an explicitly selected base, freeze it, read from the
/// completed catalog, and share that catalog with the next layer:
///
/// ```
/// use std::path::Path;
/// use ::sql_fun_sqlast::context::{BaseParseContext, FrozenBaseContext, ParseContext, SchemaFileContext};
///
/// fn next_layer(builder: SchemaFileContext, args: &::sql_fun_core::SqlFunArgs, metadata: &::sql_fun_core::SqlFunMetadata) {
///     let frozen = builder.freeze();
///     let _metadata = frozen.catalog().metadata();
///     let shared = frozen.clone();
///     let _next = SchemaFileContext::new(Path::new("schema.sql"), &shared, args, metadata);
/// }
///
/// fn assert_shareable<T: Clone + std::fmt::Debug + Send + Sync>() {}
/// assert_shareable::<FrozenBaseContext>();
/// ```
///
/// Frozen handles expose no parsing mutators, even when owned uniquely:
///
/// ```compile_fail
/// use ::sql_fun_sqlast::context::{FrozenBaseContext, ParseContext};
///
/// fn mutate_frozen(mut frozen: FrozenBaseContext) {
///     frozen.set_search_path(&[]);
/// }
/// ```
///
/// Their inner storage is private and cannot be extracted:
///
/// ```compile_fail
/// use ::sql_fun_sqlast::context::FrozenBaseContext;
///
/// fn extract_storage(frozen: FrozenBaseContext) {
///     let _inner = frozen.0;
/// }
/// ```
/// Metadata and arguments are immutable evidence of the parameters used to
/// analyze the retained schema objects. Consumers must preserve this evidence.
#[derive(Clone, Debug)]
pub struct FrozenBaseContext(Arc<dyn BaseParseContext + Send + Sync>);

impl FrozenBaseContext {
    pub(super) fn exact_ownership(
        &self,
        identity: &OwnershipIdentity,
    ) -> Option<&OwnedObjectDefinition> {
        self.0.ownership_binding(CatalogLayerAccess(()), identity)
    }

    /// Visit live local access methods for external object listing.
    ///
    /// This scans the access-method slots in the local layer. Internal
    /// analysis should use keyed lookup or dependency edges.
    pub fn visit_local_access_methods(&self, _visit: &mut dyn FnMut(&AccessMethod)) {
        #[cfg(test)]
        panic!("This is an external-facing API. Internal use is prohibited.");
        #[cfg(not(test))]
        self.0
            .visit_local_access_method_bindings(CatalogLayerAccess(()), _visit);
    }

    /// Visit live local dictionaries for external object listing.
    ///
    /// This scans every dictionary slot in the local layer. Internal analysis
    /// should use keyed lookup or dependency edges.
    pub fn visit_local_text_search_dictionaries(
        &self,
        _visit: &mut dyn FnMut(&TextSearchDictionary),
    ) {
        #[cfg(test)]
        panic!("This is an external-facing API. Internal use is prohibited.");
        #[cfg(not(test))]
        self.0
            .visit_local_dictionary_bindings(CatalogLayerAccess(()), _visit);
    }

    /// Visit the effective PostgreSQL tablespace inventory for server object listing.
    ///
    /// Analysis should use keyed lookup and tablespace dependencies.
    pub fn visit_effective_tablespaces(&self, _visit: &mut dyn FnMut(&Tablespace)) {
        #[cfg(test)]
        panic!("This is an external-facing API. Internal use is prohibited.");
        #[cfg(not(test))]
        self.0.visit_tablespaces(_visit);
    }

    pub(super) fn pending_sqlite_foreign_keys(
        &self,
        name: &FullName,
    ) -> Option<&PendingSqliteForeignKeys> {
        self.0
            .pending_foreign_key_entries(CatalogLayerAccess(()), name)
            .map(FrozenPendingSqliteForeignKeys::keys)
    }

    pub(super) fn type_entry(&self, name: &FullName) -> Option<&Type> {
        self.0.type_catalog_entry(CatalogLayerAccess(()), name)
    }

    /// Project a type reference to its nominal name in this frozen catalog.
    pub fn type_reference_name<'a>(&'a self, reference: &'a TypeReference) -> Option<&'a FullName> {
        reference.name_in_catalog(self)
    }

    #[cfg(test)]
    pub(crate) fn cast_declaration_layer(&self) -> CastDeclarationLayer<'_> {
        CastDeclarationLayer::new(self)
    }

    // Freezing ends analysis and seals its results together with the parameter
    // evidence used to interpret them. This constructor must remain crate-private:
    // exposing it would let external consumers wrap an analysis result with
    // substituted metadata or arguments, breaking that sealed evidence.
    pub(crate) fn new<T>(context: T) -> Self
    where
        T: BaseParseContext + Send + Sync + 'static,
    {
        Self(Arc::new(context))
    }

    pub(crate) fn from_shared(context: Arc<dyn BaseParseContext + Send + Sync>) -> Self {
        Self(context)
    }

    /// Borrow the retained catalog through its shared read interface.
    pub fn catalog(&self) -> &(dyn BaseParseContext + Send + Sync) {
        self.0.as_ref()
    }
}

impl From<BaseContext> for FrozenBaseContext {
    fn from(context: BaseContext) -> Self {
        Self::new(context)
    }
}

#[cfg(test)]
mod test_frozen_root {
    use crate::{
        context::{
            BaseParseContext, FrozenBaseContext, GetSourcePathWithSpanOpt, SearchPathRead,
            TypeInfoRead,
        },
        names::FullName,
        test_helpers::heavy,
    };

    #[test]
    fn clone_retains_selected_metadata_and_builtin_reads() -> testresult::TestResult {
        fn assert_shareable<T: Clone + Send + Sync>() {}
        assert_shareable::<FrozenBaseContext>();

        let frozen = heavy::selected_root()?;
        let clone = frozen.clone();
        drop(frozen);

        assert_eq!(clone.catalog().metadata().name(), "analytics");
        assert_eq!(
            clone.catalog().metadata().connector().as_deref(),
            Some("selected-connector")
        );
        assert_eq!(clone.get_search_path()[0].as_str(), "analytics");
        assert_eq!(
            clone.get_default_schema().expect("default schema").as_str(),
            "analytics"
        );
        assert!(
            clone
                .get_type(&FullName::with_schema("pg_catalog", "int4"))
                .is_some()
        );
        assert!(clone.get_source_file_path().is_none());
        assert!(clone.get_source_path_with_span().is_none());
        Ok(())
    }
}

macro_rules! forward_catalog_reads {
    ($context:ty, $catalog:ident, $active_extension:expr $(, $project_metadata:ident)? $(; $activation:ident)?) => {
        impl crate::context::SchemaInfoRead for $context {
            fn sqlite_database(&self, name: &str) -> Option<crate::names::SchemaName> {
                self.$catalog().sqlite_database(name)
            }

            fn visit_schema_keys(&self, visit: &mut dyn FnMut(&crate::names::FullName, Option<&str>)) {
                self.$catalog().visit_schema_keys(visit);
            }

            fn schema_members(&self, schema: &str) -> Vec<crate::context::SchemaMember<'_>> {
                self.$catalog().schema_members(schema)
            }
        }
        impl crate::context::ObjectInfoRead for $context {

            #[cfg(not(test))]
            fn local_named_objects(
                &self,
                visit: &mut dyn FnMut(
                    crate::context::NamedCatalogKind<'_>,
                    &crate::names::FullName,
                ),
            ) {
                self.$catalog().local_named_objects(visit);
            }

            #[cfg(test)]
            fn local_named_objects(&self, _visit: &mut dyn FnMut(crate::context::NamedCatalogKind<'_>, &crate::names::FullName)) {
                panic!("This API is for external use only");
            }

            fn sqlite_relation_identity(&self, name: &FullName) -> Option<FullName> {
                self.$catalog().sqlite_relation_identity(name)
            }

            fn object_kind(&self, name: &crate::names::FullName) -> Option<crate::sem::Kind> {
                self.$catalog().object_kind(name)
            }
        }
        impl crate::context::ExtensionInfoRead for $context {

            fn extension_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::ExtensionBinding> {
                self.$catalog().extension_binding(access, key)
            }


            fn extension_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::ExtensionId) -> Option<&String> {
                self.$catalog().extension_key(access, id)
            }


            fn active_extension_id(&self) -> Option<crate::context::ExtensionId> {
                ($active_extension)(self)
            }

            fn extension_exists(&self, name: &str) -> bool {
                self.$catalog().extension_exists(name)
            }

            fn extension_definition(
                &self,
                name: &str,
            ) -> Option<crate::context::ExtensionDefinition<'_>> {
                self.$catalog().extension_definition(name)
            }

            fn extension_definition_by_id(&self, id: crate::context::ExtensionId) -> Option<crate::context::ExtensionDefinition<'_>> {
                self.$catalog().extension_definition_by_id(id)
            }

            fn extension_name_by_id(&self, id: crate::context::ExtensionId) -> Option<&str> {
                self.$catalog().extension_name_by_id(id)
            }

            fn extension_schema(&self, name: &str) -> Option<&str> {
                self.$catalog().extension_schema(name)
            }

            fn extension_membership_history(
                &self,
                member: &crate::sem::OwnershipIdentity,
            ) -> &[crate::sem::ExtensionMembershipChange] {
                self.$catalog().extension_membership_history(member)
            }
        }

        impl crate::context::RoleInfoRead for $context {
            fn registered_role_by_name(&self, name: &str) -> Option<&crate::catalog_objects::Role> {
                self.$catalog().registered_role_by_name(name)
            }
            fn role_by_name(&self, name: &str) -> Option<&crate::catalog_objects::Role> {
                self.$catalog().role_by_name(name)
            }
        }
        impl crate::context::OwnershipInfoRead for $context {
            fn ownership_binding(&self, access: crate::context::CatalogLayerAccess, identity: &crate::sem::OwnershipIdentity) -> Option<&crate::sem::OwnedObjectDefinition> {
                self.$catalog().ownership_binding(access, identity)
            }

            fn routine_identity_by_id(&self, id: crate::context::RoutineId) -> Option<crate::sem::OwnershipIdentity> {
                self.$catalog().routine_identity_by_id(id)
            }

            fn large_object_privilege_declarations(
                &self,
                oid: u32,
            ) -> &[crate::sem::ObjectPrivilegeDeclaration] {
                self.$catalog().large_object_privilege_declarations(oid,
                )
            }

            fn schema_is_system_required(&self, name: &str) -> bool {
                self.$catalog().schema_is_system_required(name)
            }
            fn schema_comment(&self, name: &str) -> Option<&str> {
                self.$catalog().schema_comment(name)
            }
            fn schema_definition(&self, name: &str) -> Option<&Schema> {
                self.$catalog().schema_definition(name)
            }

            fn ownership_definitions(
                &self,
                kind: crate::ast::ObjectKind,
                name: &crate::names::FullName,
            ) -> Vec<crate::sem::OwnedObjectDefinition> {
                self.$catalog().ownership_definitions(kind,
                    name,
                )
            }
            fn exact_routine_definition(
                &self,
                identity: &crate::sem::OwnershipIdentity,
            ) -> Option<crate::catalog_objects::Function> {
                self.$catalog().exact_routine_definition(identity)
            }

            fn routine_definitions(
                &self,
                name: &crate::names::FullName,
            ) -> Vec<crate::catalog_objects::Function> {
                self.$catalog().routine_definitions(name)
            }
        }
        impl crate::context::CastInfoRead for $context {
            fn cast_catalog_layer(&self) -> crate::context::CastCatalogLayer<'_> {
                self.$catalog().cast_catalog_layer()
            }

            fn local_declared_cast(
                &self,
                source: &crate::sem::TypeReference,
                target: &crate::sem::TypeReference,
            ) -> Option<&crate::catalog_objects::Cast> {
                self.$catalog().local_declared_cast(source, target)
            }

            fn local_cast_is_removed(
                &self,
                source: &crate::sem::TypeReference,
                target: &crate::sem::TypeReference,
            ) -> bool {
                self.$catalog().local_cast_is_removed(source, target)
            }

            fn local_cast_sources(&self) -> Vec<crate::sem::TypeReference> {
                self.$catalog().local_cast_sources()
            }

            fn local_cast_targets(&self, source: &crate::sem::TypeReference) -> Vec<crate::sem::TypeReference> {
                self.$catalog().local_cast_targets(source)
            }
        }

        impl crate::context::FunctionInfoRead for $context {
            fn lookup_sampling_method(&self, name: &crate::names::FullName) -> crate::sem::SamplingMethodLookup {
                self.$catalog().lookup_sampling_method(name)
            }


            fn routine_binding(&self, access: crate::context::CatalogLayerAccess, key: &crate::context::RoutineKey) -> Option<&crate::context::RoutineEntry> {
                self.$catalog().routine_binding(access, key)
            }


            fn routine_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::RoutineId) -> Option<&crate::context::RoutineKey> {
                self.$catalog().routine_key(access, id)
            }

            fn has_routine_binding(&self, access: crate::context::CatalogLayerAccess, key: &crate::context::RoutineKey) -> bool {
                self.$catalog().has_routine_binding(access, key)
            }

            fn routine_candidates(&self, access: crate::context::CatalogLayerAccess, name: &crate::names::FullName) -> Option<crate::context::RoutineCandidates<'_>> {
                self.$catalog().routine_candidates(access, name)
            }


            fn local_routines(
                &self,
                visit: &mut dyn FnMut(&crate::names::FullName, &crate::catalog_objects::Function),
            ) {
                self.$catalog().local_routines(visit);
            }

            fn is_aggregate_impl(&self, name: &crate::names::FullName) -> bool {
                self.$catalog().is_aggregate_impl(name)
            }
            fn function_returns_set(
                &self,
                name: &crate::names::FullName,
                overload: &crate::sem::OverloadVariant,
            ) -> bool {
                self.$catalog().function_returns_set(name,
                    overload,
                )
            }
            fn function_preserves_view_rows(
                &self,
                name: &crate::names::FullName,
                overload: &crate::sem::OverloadVariant,
            ) -> bool {
                self.$catalog().function_preserves_view_rows(name,
                    overload,
                )
            }

            fn get_function_impl(
                &self,
                name: &crate::names::FullName,
            ) -> Option<crate::sem::FunctionOverloadCollection> {
                self.$catalog().get_function_impl(name)
            }
        }

        impl crate::context::ConflictInfoRead for $context {
            fn collation_id(&self, name: &crate::names::FullName) -> Option<crate::catalog_objects::CollationId> {
                self.$catalog().collation_id(name)
            }
            fn collation_by_id(&self, id: crate::catalog_objects::CollationId) -> Option<&crate::catalog_objects::Collation> {
                self.$catalog().collation_by_id(id)
            }
            fn database_collation(&self) -> Option<&crate::sem::DatabaseCollation> {
                self.$catalog().database_collation()
            }
            fn collation_definition(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::Collation> {
                self.$catalog().collation_definition(name)
            }
            fn operator_class_definition(
                &self,
                name: &crate::names::FullName,
                method: &str,
            ) -> Option<&crate::catalog_objects::OperatorClass> {
                self.$catalog().operator_class_definition(name, method)
            }
            fn lookup_sqlite_collation(
                &self,
                name: &crate::names::FullName,
            ) -> crate::sem::CatalogNameLookup {
                self.$catalog().lookup_sqlite_collation(name)
            }
            fn lookup_collation(
                &self,
                name: &crate::names::FullName,
            ) -> crate::sem::CatalogNameLookup {
                self.$catalog().lookup_collation(name)
            }
            fn lookup_operator_class(
                &self,
                name: &crate::names::FullName,
                method: &str,
            ) -> crate::sem::CatalogNameLookup {
                self.$catalog().lookup_operator_class(name,
                    method,
                )
            }
            fn infer_conflict_arbiters(
                &self,
                table: &crate::names::TableName,
                conflict: &crate::sem::InsertConflict,
            ) -> Result<crate::sem::ConflictArbiterInference, crate::sem::AnalysisError> {
                self.$catalog().infer_conflict_arbiters(table,
                    conflict,
                )
            }
        }

        impl crate::context::IndexInfoRead for $context {
            fn sqlite_maintenance_index(&self, name: &crate::names::FullName) -> Option<crate::names::FullName> {
                self.$catalog().sqlite_maintenance_index(name)
            }

            fn index_uses_collation(&self, collation: &crate::names::FullName) -> bool {
                self.$catalog().index_uses_collation(collation)
            }

            fn index_has_custom_method(&self, name: &crate::names::FullName) -> bool {
                self.$catalog().index_has_custom_method(name)
            }

            fn index_is_backing_btree(&self, name: &crate::names::FullName) -> bool {
                self.$catalog().index_is_backing_btree(name)
            }

            fn indexes_for_view(
                &self,
                view: $crate::sem::ViewId,
            ) -> Vec<&Index> {
                self.$catalog().indexes_for_view(view)
            }

            fn indexes_for_table_id(
                &self,
                id: crate::sem::TableId,
            ) -> Vec<&Index> {
                self.$catalog().indexes_for_table_id(id)
            }

            fn indexes_for_relation(
                &self,
                relation: &crate::names::FullName,
            ) -> Vec<&Index> {
                self.$catalog().indexes_for_relation(relation)
            }
            fn index_name_by_id(&self, id: crate::sem::IndexId) -> Option<&crate::names::FullName> {
                self.$catalog().index_name_by_id(id)
            }
            fn get_index_by_id(&self, id: crate::sem::IndexId) -> Option<&Index> {
                self.$catalog().get_index_by_id(id)
            }
            fn get_index_impl(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&Index> {
                self.$catalog().get_index_impl(name)
            }
        }

        impl crate::context::OperatorInfoRead for $context {

            fn operator_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::OperatorRecord> {
                self.$catalog().operator_binding(access, key)
            }


            fn operator_key(&self, access: crate::context::CatalogLayerAccess, id: crate::sem::OperatorId) -> Option<&String> {
                self.$catalog().operator_key(access, id)
            }

            fn operator_shells(&self, access: crate::context::CatalogLayerAccess, name: &crate::names::OperatorName) -> &[crate::sem::OperatorIdentity] {
                self.$catalog().operator_shells(access, name)
            }


            fn local_operators(&self, visit: &mut crate::context::OperatorSignatureVisitor<'_>) {
                self.$catalog().local_operators(visit);
            }

            fn operator_id(&self, identity: &crate::sem::OperatorIdentity) -> Option<crate::sem::OperatorId> {
                self.$catalog().operator_id(identity)
            }

            fn operator_by_id(&self, id: crate::sem::OperatorId) -> Option<crate::sem::OperatorIdentity> {
                self.$catalog().operator_by_id(id)
            }

            fn operator_id_is_system_required(&self, id: crate::sem::OperatorId) -> bool {
                self.$catalog().operator_id_is_system_required(id)
            }
            fn operator_is_system_required(&self, identity: &crate::sem::OperatorIdentity) -> bool {
                self.$catalog().operator_is_system_required(identity)
            }

            fn operator_links(
                &self,
                identity: &$crate::sem::OperatorIdentity,
            ) -> Option<&$crate::sem::OperatorLinks> {
                self.$catalog().operator_links(identity)
            }

            fn operator_result_is_not_null(
                &self,
                name: &crate::names::OperatorName,
            ) -> Option<bool> {
                self.$catalog().operator_result_is_not_null(name)
            }

            fn get_operator_op(
                &self,
                name: &crate::names::OperatorName,
                kind: crate::sem::OperatorKind,
            ) -> Option<&crate::catalog_objects::Operator> {
                self.$catalog().get_operator_op(name,
                    kind,
                )
            }
        }

        impl crate::context::SequenceInfoRead for $context {
            fn get_sequence_by_id(&self, id: SequenceId) -> Option<(&FullName, &Sequence)> {
                self.$catalog().get_sequence_by_id(id)
            }


            fn sequences_owned_by_table(
                &self,
                id: crate::sem::TableId,
            ) -> Vec<Sequence> {
                self.$catalog().sequences_owned_by_table(id)
            }

            fn sequences_owned_by(
                &self,
                table: &crate::names::TableName,
            ) -> Vec<Sequence> {
                self.$catalog().sequences_owned_by(table)
            }

            fn get_sequence_impl(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&Sequence> {
                self.$catalog().get_sequence_impl(name)
            }
        }

        impl crate::context::TableInfoRead for $context {

            fn pending_foreign_key_entries(&self, access: crate::context::CatalogLayerAccess, name: &crate::names::FullName) -> Option<$crate::context::FrozenPendingSqliteForeignKeys<'_>> {
                self.$catalog().pending_foreign_key_entries(access, name)
            }

            fn inheritance_children(&self, parent: &crate::context::dependency::DependencyIdentity) -> &[crate::context::dependency::DependencyIdentity] {
                self.$catalog().inheritance_children(parent)
            }

    /// Direct partitions in the effective catalog.
            fn partition_children(&self, parent: &crate::context::dependency::DependencyIdentity) -> &[crate::context::dependency::DependencyIdentity] {
                self.$catalog().partition_children(parent)
            }

            fn constraint_bindings(&self, key: &crate::names::FullName) -> Option<&std::collections::HashSet<crate::sem::TableId>> {
                self.$catalog().constraint_bindings(key)
            }

            fn get_table_by_id(
                &self,
                id: TableId,
            ) -> Option<(&FullName, &Table)> {
                self.$catalog().get_table_by_id(id)
            }

            fn get_table_impl(
                &self,
                name: &FullName,
            ) -> Option<&Table> {
                self.$catalog().get_table_impl(name)
            }
        }

        impl crate::context::ViewInsertInfoRead for $context {
            fn view_insert_support(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::sem::ViewInsertSupport> {
                self.$catalog().view_insert_support(name)
            }
        }

        impl crate::context::ViewDeleteInfoRead for $context {
            fn view_delete_support(
                &self,
                name: &crate::names::FullName,
            ) -> crate::sem::ViewDeleteSupport {
                self.$catalog().view_delete_support(name)
            }
        }
        impl crate::context::ViewUpdateInfoRead for $context {
            fn view_update_support(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::sem::ViewUpdateSupport> {
                self.$catalog().view_update_support(name)
            }
        }

        impl crate::context::ViewMergeInfoRead for $context {
            fn view_merge_support(
                &self,
                name: &crate::names::FullName,
            ) -> crate::sem::ViewMergeSupport {
                self.$catalog().view_merge_support(name)
            }
        }

        impl crate::context::ViewInfoRead for $context {
            fn view_dependents(
                &self,
                name: &$crate::names::FullName,
            ) -> $crate::context::ViewDependents {
                self.$catalog().view_dependents(name)
            }

            #[cfg(test)]
            fn deleted_view(
                &self,
                name: &$crate::names::FullName,
            ) -> Option<(&$crate::catalog_objects::View, &$crate::sem::ViewDropCause)> {
                self.$catalog().deleted_view(name)
            }

            fn get_view_by_id(
                &self,
                id: $crate::sem::ViewId,
            ) -> Option<(&$crate::names::FullName, &$crate::catalog_objects::View)> {
                self.$catalog().get_view_by_id(id)
            }

            fn get_view_impl(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::View> {
                self.$catalog().get_view_impl(name)
            }
        }

        impl crate::context::SearchPathRead for $context {


            fn get_search_path(&self) -> &[crate::names::SchemaName] {
                self.$catalog().get_search_path()
            }

            fn get_default_schema(&self) -> Option<crate::names::SchemaName> {
                self.$catalog().get_default_schema()
            }
        }

        impl crate::context::GetSourcePathWithSpanOpt for $context {
            fn get_source_path_with_span(&self) -> Option<&crate::sem::SourcePathWithSpan> {
                self.$catalog().get_source_path_with_span()
            }
        }

        impl crate::context::RuleInfoRead for $context {

            fn rule_binding_entry(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<Option<&crate::context::RuleBinding>> {
                self.$catalog().rule_binding_entry(access, key)
            }


            fn rule_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::RuleId) -> Option<&String> {
                self.$catalog().rule_key(access, id)
            }


            fn rule(
                &self,
                identity: &$crate::sem::RuleIdentity,
            ) -> Option<&Rule> {
                self.$catalog().rule(identity)
            }
        }

        impl crate::context::ForeignTableInfoRead for $context {
            fn foreign_table(
                &self,
                key: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::ForeignTable> {
                self.$catalog().foreign_table(key)
            }
            fn foreign_table_binding(
                &self,
                id: crate::sem::ForeignTableId,
            ) -> Option<crate::context::ForeignTableBinding<'_>> {
                self.$catalog().foreign_table_binding(id)
            }
        }
        impl crate::context::ForeignServerInfoRead for $context {
            fn server_binding_by_key(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::ForeignServerBinding> {
                self.$catalog().server_binding_by_key(access, key)
            }


            fn server_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::ForeignServerId) -> Option<&String> {
                self.$catalog().server_key(access, id)
            }


            fn has_user_mapping(&self, key: &crate::sem::UserMappingIdentity) -> bool {
                self.$catalog().has_user_mapping(key)
            }
            fn foreign_server_by_id(
                &self,
                id: crate::context::ForeignServerId,
            ) -> Option<&crate::context::ForeignServerBinding> {
                self.$catalog().foreign_server_by_id(id)
            }
            fn foreign_server(&self, name: &str) -> Option<&crate::context::ForeignServerBinding> {
                self.$catalog().foreign_server(name)
            }
        }

        impl crate::context::EventTriggerInfoRead for $context {

            fn event_trigger_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::EventTriggerBinding> {
                self.$catalog().event_trigger_binding(access, key)
            }


            fn event_trigger_key(&self, access: crate::context::CatalogLayerAccess, id: crate::catalog_objects::EventTriggerId) -> Option<&String> {
                self.$catalog().event_trigger_key(access, id)
            }


            fn event_trigger_id(&self, name: &str) -> Option<crate::catalog_objects::EventTriggerId> {
                self.$catalog().event_trigger_id(name)
            }

            fn event_trigger_by_id(&self, id: crate::catalog_objects::EventTriggerId) -> Option<(&str, &EventTrigger)> {
                self.$catalog().event_trigger_by_id(id)
            }
            fn event_trigger(&self, name: &str) -> Option<&EventTrigger> {
                self.$catalog().event_trigger(name)
            }
        }

        impl crate::context::ForeignDataWrapperInfoRead for $context {
            fn wrapper_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::ForeignDataWrapperBinding> {
                self.$catalog().wrapper_binding(access, key)
            }


            fn wrapper_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::ForeignDataWrapperId) -> Option<&String> {
                self.$catalog().wrapper_key(access, id)
            }


            fn foreign_data_wrapper_id(
                &self,
                name: &str,
            ) -> Option<crate::context::ForeignDataWrapperId> {
                self.$catalog().foreign_data_wrapper_id(name)
            }
            fn foreign_data_wrapper_by_id(
                &self,
                id: crate::context::ForeignDataWrapperId,
            ) -> Option<&ForeignDataWrapper> {
                self.$catalog().foreign_data_wrapper_by_id(id)
            }
            fn foreign_data_wrapper(
                &self,
                name: &str,
            ) -> Option<&ForeignDataWrapper> {
                self.$catalog().foreign_data_wrapper(name)
            }
        }

        impl crate::context::OperatorFamilyInfoRead for $context {

            fn operator_family_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::OperatorFamilyBinding> {
                self.$catalog().operator_family_binding(access, key)
            }


            fn operator_family_key(&self, access: crate::context::CatalogLayerAccess, id: crate::sem::OperatorFamilyId) -> Option<&String> {
                self.$catalog().operator_family_key(access, id)
            }


            fn operator_registrations(
                &self,
                operator: &crate::sem::OperatorIdentity,
            ) -> Vec<crate::context::OperatorRegistration<'_>> {
                self.$catalog().operator_registrations(operator)
            }

            fn master_operator_class(
                &self,
                name: &crate::names::FullName,
                method: &str,
            ) -> Option<&crate::catalog_objects::OperatorClass> {
                self.$catalog().master_operator_class(name, method)
            }

            fn operator_class_id(&self, name: &crate::names::FullName, method: &str) -> Option<crate::sem::OperatorClassId> {
                self.$catalog().operator_class_id(name, method)
            }

            fn operator_class_by_id(&self, id: crate::sem::OperatorClassId) -> Option<&crate::catalog_objects::OperatorClass> {
                self.$catalog().operator_class_by_id(id)
            }

            fn operator_class_defaults(
                &self,
                method: &str,
                input: &crate::sem::TypeReference,
            ) -> Vec<&crate::catalog_objects::OperatorClass> {
                self.$catalog().operator_class_defaults(method, input)
            }

            fn operator_family_classes(
                &self,
                key: &crate::sem::OperatorFamilyKey,
            ) -> Vec<&crate::catalog_objects::OperatorClass> {
                self.$catalog().operator_family_classes(key)
            }

            fn operator_class_for_family_type(
                &self,
                key: &crate::sem::OperatorFamilyKey,
                typ: &crate::sem::TypeReference,
            ) -> Option<&crate::catalog_objects::OperatorClass> {
                self.$catalog().operator_class_for_family_type(key, typ)
            }

            fn has_default_operator_class(
                &self,
                method: &str,
                typ: &crate::sem::TypeReference,
            ) -> bool {
                self.$catalog().has_default_operator_class(method, typ)
            }

            fn operator_family(
                &self,
                key: &crate::sem::OperatorFamilyKey,
            ) -> Option<&crate::catalog_objects::OperatorFamily> {
                self.$catalog().operator_family(key)
            }

            fn operator_family_id(&self, key: &crate::sem::OperatorFamilyKey) -> Option<crate::sem::OperatorFamilyId> {
                self.$catalog().operator_family_id(key)
            }

            fn operator_family_by_id(&self, id: crate::sem::OperatorFamilyId) -> Option<&crate::catalog_objects::OperatorFamily> {
                self.$catalog().operator_family_by_id(id)
            }
        }

        impl crate::context::AccessMethodInfoRead for $context {

            fn visit_local_access_method_bindings(&self, access: crate::context::CatalogLayerAccess, visit: &mut dyn FnMut(&crate::catalog_objects::AccessMethod)) {
                self.$catalog().visit_local_access_method_bindings(access, visit);
            }

            fn access_method_can_exclude(&self, name: &str) -> Option<bool> {
                self.$catalog().access_method_can_exclude(name)
            }

            fn access_method(&self, name: &str) -> Option<&crate::catalog_objects::AccessMethod> {
                self.$catalog().access_method(name)
            }
        }
        impl crate::context::ConversionInfoRead for $context {




            fn conversion(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::Conversion> {
                self.$catalog().conversion(name)
            }

            fn conversion_by_id(
                &self,
                id: crate::sem::ConversionId,
            ) -> Option<&crate::catalog_objects::Conversion> {
                self.$catalog().conversion_by_id(id)
            }

            fn default_conversion(
                &self,
                key: &crate::sem::DefaultConversionKey,
            ) -> Option<&crate::names::FullName> {
                self.$catalog().default_conversion(key)
            }
        }

        impl crate::context::TextSearchTemplateInfoRead for $context {
            fn text_search_template(
                &self,
                name: &$crate::names::FullName,
            ) -> Option<&$crate::catalog_objects::TextSearchTemplate> {
                self.$catalog().text_search_template(name)
            }

            fn text_search_template_by_id(
                &self,
                id: $crate::sem::TextSearchTemplateId,
            ) -> Option<&$crate::catalog_objects::TextSearchTemplate> {
                self.$catalog().text_search_template_by_id(id)
            }

        }

        impl crate::context::TextSearchParserInfoRead for $context {
            fn text_search_parser(
                &self,
                name: &$crate::names::FullName,
            ) -> Option<&$crate::catalog_objects::TextSearchParser> {
                self.$catalog().text_search_parser(name)
            }

            fn text_search_parser_by_id(
                &self,
                id: $crate::sem::TextSearchParserId,
            ) -> Option<&$crate::catalog_objects::TextSearchParser> {
                self.$catalog().text_search_parser_by_id(id)
            }

        }

        impl crate::context::TextSearchConfigurationInfoRead for $context {




            fn text_search_configuration_binding(
                &self,
                id: crate::sem::TextSearchConfigurationId,
            ) -> Option<(&FullName, &crate::catalog_objects::TextSearchConfiguration)> {
                self.$catalog().text_search_configuration_binding(id)
            }

            fn text_search_configuration(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::TextSearchConfiguration> {
                self.$catalog().text_search_configuration(name)
            }
        }
        impl crate::context::TextSearchDictionaryInfoRead for $context {
            fn visit_local_dictionary_bindings(&self, access: crate::context::CatalogLayerAccess, visit: &mut dyn FnMut(&crate::catalog_objects::TextSearchDictionary)) {
                self.$catalog().visit_local_dictionary_bindings(access, visit);
            }





            fn text_search_dictionary_by_id(&self, id: crate::sem::TextSearchDictionaryId) -> Option<&crate::catalog_objects::TextSearchDictionary> {
                self.$catalog().text_search_dictionary_by_id(id)
            }

            fn text_search_dictionary(
                &self,
                name: &crate::names::FullName,
            ) -> Option<&crate::catalog_objects::TextSearchDictionary> {
                self.$catalog().text_search_dictionary(name)
            }
        }

        impl crate::context::TriggerInfoRead for $context {
            $(
                fn activation_trigger_members(
                    &self,
                    relation: &crate::names::FullName,
                    scope: crate::context::TriggerInventoryScope,
                ) -> Result<Vec<crate::context::TriggerInventoryMember>, crate::sem::AnalysisError> {
                    self.$activation(relation, scope)
                }
            )?


            fn trigger_binding_entry(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<Option<&crate::context::TriggerBinding>> {
                self.$catalog().trigger_binding_entry(access, key)
            }


            fn trigger_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::TriggerId) -> Option<&String> {
                self.$catalog().trigger_key(access, id)
            }


            fn relation_activation_triggers(
                &self,
                relation: &FullName,
                scope: $crate::context::TriggerInventoryScope,
            ) -> Result<Vec<$crate::context::TriggerInventoryMember>, $crate::sem::AnalysisError> {
                self.$catalog()
                    .relation_activation_triggers(relation, scope)
            }

            fn internal_trigger_mode(&self, identity: &$crate::context::InternalTriggerIdentity) -> $crate::sem::ActivationMode {
                self.$catalog().internal_trigger_mode(identity)
            }

            fn named_activation_trigger(
                &self,
                identity: &$crate::sem::TriggerIdentity,
            ) -> Option<$crate::sem::TriggerIdentity> {
                self.$catalog().named_activation_trigger(identity)
            }

            fn partition_trigger_clones(
                &self,
                identity: &$crate::sem::TriggerIdentity,
            ) -> Vec<$crate::sem::TriggerIdentity> {
                self.$catalog().partition_trigger_clones(identity)
            }

            fn trigger(
                &self,
                identity: &crate::sem::TriggerIdentity,
            ) -> Option<&Trigger> {
                self.$catalog().trigger(identity)
            }
        }

        impl crate::context::TransformationInfoRead for $context {

            fn transform_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::TransformBinding> {
                self.$catalog().transform_binding(access, key)
            }


            fn transform_key(&self, access: crate::context::CatalogLayerAccess, id: crate::context::TransformId) -> Option<&String> {
                self.$catalog().transform_key(access, id)
            }


            fn transformation(
                &self,
                identity: &crate::sem::TransformIdentity,
            ) -> Option<&crate::catalog_objects::Transform> {
                self.$catalog().transformation(identity)
            }
        }

        impl crate::context::TablespaceInfoRead for $context {
            fn visit_tablespaces(&self, visit: &mut dyn FnMut(&crate::catalog_objects::Tablespace)) {
                self.$catalog().visit_tablespaces(visit);
            }

            fn tablespace(&self, name: &str) -> Option<&crate::catalog_objects::Tablespace> {
                self.$catalog().tablespace(name)
            }

            fn tablespace_by_id(
                &self,
                id: crate::catalog_objects::TablespaceId,
            ) -> Option<&crate::catalog_objects::Tablespace> {
                self.$catalog().tablespace_by_id(id)
            }

        }

        impl crate::context::CollationInfoRead for $context {
            fn sqlite_registered_collation(&self, name: &crate::names::FullName) -> Option<crate::names::FullName> {
                self.$catalog().sqlite_registered_collation(name)
            }

            fn turso_locale_collation(&self, name: &crate::names::FullName) -> Option<crate::names::FullName> {
                self.$catalog().turso_locale_collation(name)
            }

            fn resolve_sqlite_collation(&self, name: &crate::names::FullName) -> Option<crate::names::FullName> {
                self.$catalog().resolve_sqlite_collation(name)
            }


            fn collation_binding(&self, access: crate::context::CatalogLayerAccess, key: &crate::names::FullName) -> Option<&crate::context::CollationBinding> {
                self.$catalog().collation_binding(access, key)
            }


            fn collation_key(&self, access: crate::context::CatalogLayerAccess, id: crate::catalog_objects::CollationId) -> Option<&crate::names::FullName> {
                self.$catalog().collation_key(access, id)
            }

}

        impl crate::context::OperatorClassInfoRead for $context {
            fn operator_class_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::context::OperatorClassBinding> {
                self.$catalog().operator_class_binding(access, key)
            }


            fn operator_class_key(&self, access: crate::context::CatalogLayerAccess, id: crate::sem::OperatorClassId) -> Option<&String> {
                self.$catalog().operator_class_key(access, id)
            }

}

        impl crate::context::UserMappingInfoRead for $context {

            fn user_mapping_binding(&self, access: crate::context::CatalogLayerAccess, key: &String) -> Option<&crate::catalog_objects::UserMapping> {
                self.$catalog().user_mapping_binding(access, key)
            }


            fn user_mapping_key(&self, access: crate::context::CatalogLayerAccess, id: u64) -> Option<&String> {
                self.$catalog().user_mapping_key(access, id)
            }

}

        impl crate::context::LargeObjectInfoRead for $context {

            fn large_object_binding(&self, access: crate::context::CatalogLayerAccess, key: &u32) -> Option<&crate::catalog_objects::LargeObject> {
                self.$catalog().large_object_binding(access, key)
            }

            fn large_object_key(&self, access: crate::context::CatalogLayerAccess, id: u32) -> Option<&u32> {
                self.$catalog().large_object_key(access, id)
            }

}

        impl crate::context::LanguageInfoRead for $context {
            fn language_definition(&self, name: &crate::names::FullName) -> Option<&Language> {
                self.$catalog().language_definition(name)
            }

            fn language_binding(
                &self,
                access: crate::context::CatalogLayerAccess,
                name: &crate::names::FullName,
            ) -> Option<&crate::context::LanguageBinding> {
                self.$catalog().language_binding(access, name)
            }


            fn language_binding_key(
                &self,
                access: crate::context::CatalogLayerAccess,
                id: u64,
            ) -> Option<&crate::names::FullName> {
                self.$catalog().language_binding_key(access, id)
            }
        }

        impl crate::context::dependency::DependencyInfoRead for $context {
            fn dependency_targets(
                &self,
                dependent: &crate::context::dependency::DependencyIdentity,
            ) -> &[crate::context::dependency::DependencyIdentity] {
                self.$catalog().dependency_targets(dependent)
            }

            fn registered_dependents(
                &self,
                target: &crate::context::dependency::DependencyIdentity,
            ) -> &[crate::context::dependency::DependencyRegistration] {
                self.$catalog().registered_dependents(target)
            }
        }

        impl crate::context::CatalogMetadataRead for $context {
            fn metadata(&self) -> &::sql_fun_core::SqlFunMetadata {
                $(if let Some(metadata) = self.$project_metadata() {
                    return metadata;
                })?
                self.$catalog().metadata()
            }
        }

        impl crate::context::BaseParseContext for $context {




            fn get_args(&self) -> &::sql_fun_core::SqlFunArgs {
                self.$catalog().get_args()
            }

            fn get_source_file_path(&self) -> Option<&std::path::Path> {
                self.$catalog().get_source_file_path()
            }
        }
    };
}

#[cfg(test)]
pub(crate) use forward_catalog_reads;

forward_catalog_reads!(FrozenBaseContext, catalog, |_: &FrozenBaseContext| None);
forward_catalog_reads!(
    crate::context::SchemaFileContext,
    catalog,
    |context: &crate::context::SchemaFileContext| context.active_script_extension_id(),
    project_metadata; analyze_activation_trigger_members
);
forward_catalog_reads!(
    crate::ParsedSchemaDump,
    base_context,
    |_: &crate::ParsedSchemaDump| None
);

impl crate::context::TypeInfoRead for FrozenBaseContext {
    fn type_catalog_entry(&self, access: CatalogLayerAccess, name: &FullName) -> Option<&Type> {
        self.0.type_catalog_entry(access, name)
    }

    fn type_id_impl(&self, name: &FullName) -> Option<TypeId> {
        self.catalog().type_id_impl(name)
    }

    fn type_declaration_impl(&self, id: TypeId) -> Option<(&FullName, &Type)> {
        self.catalog().type_declaration_impl(id)
    }

    fn generated_array_name_impl(&self, element: TypeId) -> Option<&FullName> {
        self.catalog().generated_array_name_impl(element)
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        self.catalog().local_type_references()
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.catalog().type_references()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.catalog().builtin_type_ordered(name)
    }

    fn get_type_impl(&self, name: &FullName) -> Option<&Type> {
        self.catalog().get_type_impl(name)
    }

    fn array_type_by_catalog_name(&self, key: &FullName) -> Option<TypeReference> {
        self.catalog().array_type_by_catalog_name(key)
    }

    fn builtin_array_catalog_name(&self, element: &FullName) -> Option<FullName> {
        self.catalog().builtin_array_catalog_name(element)
    }

    fn get_array_item_type(&self, name: &TypeReference) -> Option<TypeReference> {
        self.catalog().get_array_item_type(name)
    }
}

#[cfg(test)]
mod test_type_lookup_cost {
    use crate::{
        context::{ParseContext, TypeInfoRead},
        names::FullName,
        test_helpers,
        test_helpers::schema_layer,
    };
    use std::{path::Path, sync::atomic::Ordering};

    #[rstest::rstest]
    #[case::root(0)]
    #[case::one_layer(1)]
    #[case::eight_layers(8)]
    #[case::thirty_two_layers(32)]
    fn qualified_type_miss_reaches_root_once(#[case] layers: usize) {
        let (mut base, probes) = test_helpers::counted_root();
        for _ in 0..layers {
            base = schema_layer(Path::new("layer.sql"), &base).freeze();
        }

        assert!(
            base.get_type(&FullName::with_schema("absent", "missing_type"))
                .is_none()
        );
        assert_eq!(probes.load(Ordering::Relaxed), 1);
    }
}
