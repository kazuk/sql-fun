//! Catalog visibility and dependency removal for foreign-data wrappers and servers.

use crate::context::{
    DeletedCatalogBinding, ForeignDataWrapperBinding, FrozenCatalogAccess, OwnershipInfoWrite,
};
use std::sync::Arc;

use crate::{
    catalog_objects::{ForeignDataWrapper, ForeignServer},
    context::{
        ExtensionInfoRead, ForeignDataWrapperId, ForeignServerBinding, ForeignServerId,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    sem::{
        AnalysisError, CreateForeignDataWrapper, DropForeignDataWrapper, ExtensionMembershipChange,
        ForeignServerDefinition, OwnershipIdentity, UserMappingIdentity,
    },
};

impl CatalogDependent for UserMappingIdentity {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }
    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context
            .inner
            .catalog
            .user_mappings
            .remove(self, source.source_span());
        Ok(())
    }
}

impl crate::context::ForeignServerInfoRead for SchemaCatalog {
    fn frozen_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignServerBinding> {
        self.foreign_servers.frozen_server_binding(key)
    }

    fn frozen_deleted_server_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignServerBinding>> {
        self.foreign_servers.frozen_deleted_server_binding(key)
    }

    fn frozen_server_key(
        &self,
        _access: FrozenCatalogAccess,
        id: ForeignServerId,
    ) -> Option<&String> {
        self.foreign_servers.frozen_server_key(id)
    }

    fn has_user_mapping(&self, key: &UserMappingIdentity) -> bool {
        self.user_mappings.contains(key)
    }
    fn foreign_server_by_id(&self, id: ForeignServerId) -> Option<&ForeignServerBinding> {
        self.foreign_servers.by_id(id)
    }
    fn foreign_server(&self, name: &str) -> Option<&ForeignServerBinding> {
        self.foreign_servers.get(name)
    }
}

impl crate::context::ForeignServerInfoWrite for SchemaFileContext {
    fn register_user_mapping(&mut self, key: &UserMappingIdentity) {
        self.inner.catalog.user_mappings.insert(key);
        self.register_dependency(
            DependencyIdentity::foreign_server(key.server()),
            DependencyRegistration::new(
                DependencyIdentity::user_mapping(key),
                DependencyKind::Normal,
                Arc::new(key.clone()),
            ),
        );
    }
    fn remove_user_mapping(&mut self, key: &UserMappingIdentity) {
        let catalog: &mut SchemaCatalog = &mut self.inner.catalog;
        catalog.user_mappings.remove(key, catalog.source.as_ref());
        self.clear_dependencies(&DependencyIdentity::user_mapping(key));
    }
    fn register_foreign_server(&mut self, definition: &ForeignServerDefinition) {
        let installed = ForeignServer::from_foreign_server_definition(definition, self);
        let wrapper_id = installed.wrapper_id();
        let id = self.inner.catalog.foreign_servers.insert(installed);
        self.register_dependency(
            DependencyIdentity::foreign_data_wrapper(wrapper_id),
            DependentForeignData::Server(id).registration(DependencyKind::Normal),
        );
        let owned = id.ownership();
        self.insert_owned_object(&owned);
        self.record_extension_member(owned.identity());
    }
}

impl crate::context::ForeignDataWrapperInfoRead for SchemaCatalog {
    fn frozen_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&ForeignDataWrapperBinding> {
        self.foreign_data_wrappers.frozen_wrapper_binding(key)
    }

    fn frozen_deleted_wrapper_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, ForeignDataWrapperBinding>> {
        self.foreign_data_wrappers
            .frozen_deleted_wrapper_binding(key)
    }

    fn frozen_wrapper_key(
        &self,
        _access: FrozenCatalogAccess,
        id: ForeignDataWrapperId,
    ) -> Option<&String> {
        self.foreign_data_wrappers.frozen_wrapper_key(id)
    }

    fn foreign_data_wrapper_id(&self, name: &str) -> Option<ForeignDataWrapperId> {
        self.foreign_data_wrappers.id(name)
    }
    fn foreign_data_wrapper_by_id(&self, id: ForeignDataWrapperId) -> Option<&ForeignDataWrapper> {
        self.foreign_data_wrappers.by_id(id)
    }
    fn foreign_data_wrapper(&self, name: &str) -> Option<&ForeignDataWrapper> {
        self.foreign_data_wrappers.get(name)
    }
}

impl crate::context::ForeignDataWrapperInfoWrite for SchemaFileContext {
    fn apply_drop_foreign_data_wrapper(
        mut self,
        statement: &DropForeignDataWrapper,
    ) -> Result<Self, AnalysisError> {
        if let Some(removals) = statement.removals() {
            removals.apply(
                &mut self,
                DependencyRemovalSource::from_wrapper_drop(statement.source()),
            )?;
        }
        Ok(self)
    }
    fn register_foreign_data_wrapper(mut self, definition: &CreateForeignDataWrapper) -> Self {
        let installed = ForeignDataWrapper::from_create_foreign_data_wrapper(definition, &self);
        let id = self.inner.catalog.foreign_data_wrappers.insert(installed);
        let wrapper = || DependentForeignData::Wrapper(id).registration(DependencyKind::Normal);
        if let Some(handler) = definition.handler() {
            self.register_dependency(DependencyIdentity::opaque(handler), wrapper());
        }
        if let Some(validator) = definition.validator() {
            self.register_dependency(DependencyIdentity::opaque(validator), wrapper());
        }
        let owned = id.ownership();
        self.insert_owned_object(&owned);
        self.record_extension_member(owned.identity());
        self
    }
}

#[derive(Debug)]
pub(crate) enum DependentForeignData {
    Wrapper(ForeignDataWrapperId),
    Server(ForeignServerId),
}

impl DependentForeignData {
    pub(crate) fn drop_registration(id: ForeignDataWrapperId) -> DependencyRegistration {
        Self::Wrapper(id).registration(DependencyKind::Normal)
    }

    pub(super) fn wrapper_member(id: ForeignDataWrapperId) -> DependencyRegistration {
        Self::Wrapper(id).registration(DependencyKind::ExtensionMember)
    }

    pub(super) fn server_member(id: ForeignServerId) -> DependencyRegistration {
        Self::Server(id).registration(DependencyKind::ExtensionMember)
    }

    fn registration(self, kind: DependencyKind) -> DependencyRegistration {
        let identity = match &self {
            Self::Wrapper(id) => DependencyIdentity::foreign_data_wrapper(*id),
            Self::Server(id) => DependencyIdentity::foreign_server(*id),
        };
        DependencyRegistration::new(identity, kind, Arc::new(self))
    }
}

impl SchemaFileContext {
    fn remove_wrapper(&mut self, id: ForeignDataWrapperId, source: DependencyRemovalSource<'_>) {
        let member = OwnershipIdentity::foreign_data_wrapper(id);
        if let Some(extension) = self.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        self.inner
            .catalog
            .foreign_data_wrappers
            .remove(id, source.source_span());
    }

    fn remove_server(&mut self, id: ForeignServerId, source: DependencyRemovalSource<'_>) {
        let member = OwnershipIdentity::foreign_server(id);
        if let Some(extension) = self.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        self.inner
            .catalog
            .foreign_servers
            .remove(id, source.source_span());
    }
}

impl CatalogDependent for DependentForeignData {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Wrapper(id) => context.remove_wrapper(*id, source),
            Self::Server(id) => context.remove_server(*id, source),
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_foreign_data_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, ExtensionInfoWrite, ForeignDataWrapperInfoRead,
            ForeignServerInfoRead, OwnershipInfoRead, ParseContext, SearchPathWrite,
            dependency::{DependencyEdge, DependencyIdentity, DependencyInfoRead, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{OwnershipIdentity, TypeReference},
        test_helpers,
        test_helpers::{
            apply_ownership_sql, ownership_context, schema_creation_child as child, schema_postgres,
        },
    };

    fn assert_removed_from_graph(
        context: &impl BaseParseContext,
        identities: &[DependencyIdentity],
    ) {
        for identity in identities {
            assert!(
                context.direct_dependents(identity).is_empty(),
                "{identity:?}"
            );
            assert!(
                context.dependency_targets(identity).is_empty(),
                "{identity:?}"
            );
        }
    }

    fn assert_normal_dependency(
        context: &impl BaseParseContext,
        wrapper: &DependencyIdentity,
        server: &DependencyIdentity,
    ) {
        let incoming = context.direct_dependents(wrapper);
        let outgoing = context.direct_dependencies(server);
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming, outgoing);
        assert_eq!(incoming[0].target(), wrapper);
        assert_eq!(incoming[0].dependent(), server);
        assert_eq!(incoming[0].kind(), DependencyKind::Normal);
        assert_eq!(
            context.dependency_targets(server),
            std::slice::from_ref(wrapper)
        );
    }

    fn assert_visible_foreign_objects(
        catalog: &impl BaseParseContext,
        wrappers: &[&str],
        servers: &[&str],
    ) {
        for name in wrappers {
            assert!(catalog.foreign_data_wrapper(name).is_some());
        }
        for name in servers {
            assert!(catalog.foreign_server(name).is_some());
        }
    }

    #[test]
    fn wrapper_callbacks_have_opaque_removal_semantics() -> testresult::TestResult {
        let mut base = test_helpers::catalog();
        base.setup_type(TypeReference::from_master_type_name("oid"));
        let mut catalog = schema_postgres(
            r#"CREATE FUNCTION public.check_options(text[], oid) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
            CREATE FUNCTION public.check_options(text) RETURNS text LANGUAGE SQL AS 'SELECT $1';
            CREATE FOREIGN DATA WRAPPER w HANDLER public."Missing.handler" VALIDATOR check_options;
            CREATE EXTENSION validators;
            ALTER EXTENSION validators ADD FUNCTION public.check_options(text[], oid);
            CREATE SERVER srv FOREIGN DATA WRAPPER w;
            CREATE FOREIGN DATA WRAPPER bare;
            CREATE FOREIGN DATA WRAPPER absent NO HANDLER NO VALIDATOR;"#,
            child(base.freeze()),
        )?;
        let wrapper =
            DependencyIdentity::foreign_data_wrapper(catalog.foreign_data_wrapper_id("w").unwrap());
        let handler = DependencyIdentity::opaque(&["public".into(), "Missing.handler".into()]);
        let targets = catalog.dependency_targets(&wrapper);
        assert_eq!(targets.len(), 2);
        assert!(targets.contains(&handler));
        let validator = DependencyIdentity::opaque(&["check_options".into()]);
        assert!(targets.contains(&validator));
        for name in ["bare", "absent"] {
            assert!(
                catalog
                    .dependency_targets(&DependencyIdentity::foreign_data_wrapper(
                        catalog.foreign_data_wrapper_id(name).unwrap()
                    ))
                    .is_empty()
            );
        }
        catalog.set_search_path(&[SchemaName::from("pg_catalog")]);
        let parent = catalog.freeze();
        for behavior in ["RESTRICT", "CASCADE"] {
            let removed = schema_postgres(
                &format!(
                    "DROP EXTENSION validators {behavior}; DROP FUNCTION public.check_options(text) RESTRICT;"
                ),
                child(parent.clone()),
            )?;
            assert!(removed.foreign_data_wrapper("w").is_some());
            assert!(removed.foreign_server("srv").is_some());
            assert!(
                removed
                    .direct_dependents(&handler)
                    .iter()
                    .any(|edge| edge.dependent() == &wrapper)
            );
            assert!(
                removed
                    .direct_dependents(&validator)
                    .iter()
                    .any(|edge| edge.dependent() == &wrapper)
            );
        }
        assert!(parent.foreign_data_wrapper("w").is_some());
        Ok(())
    }

    #[test]
    fn inherited_callbacks_do_not_promote_function_removal() -> testresult::TestResult {
        let mut base = test_helpers::catalog();
        base.setup_type(TypeReference::from_master_type_name("oid"));
        let parent = schema_postgres(
            "CREATE EXTENSION wrappers;
             CREATE EXTENSION validators;
             CREATE FUNCTION public.h() RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             CREATE FUNCTION public.v(text[], oid) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             ALTER EXTENSION validators ADD FUNCTION public.v(text[], oid);
             CREATE FOREIGN DATA WRAPPER w HANDLER public.h VALIDATOR public.v;
             ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER w;
             CREATE SERVER srv FOREIGN DATA WRAPPER w;",
            child(base.freeze()),
        )?
        .freeze();
        for behavior in ["RESTRICT", "CASCADE"] {
            for sql in [
                format!("DROP FUNCTION public.h() {behavior}"),
                format!(
                    "ALTER EXTENSION validators DROP FUNCTION public.v(text[], oid); DROP FUNCTION public.v(text[], oid) {behavior}"
                ),
                format!("DROP EXTENSION validators {behavior}"),
            ] {
                let kept = schema_postgres(&sql, child(parent.clone()))?;
                assert!(kept.extension_exists("wrappers"));
                assert!(kept.foreign_data_wrapper("w").is_some());
                assert!(kept.foreign_server("srv").is_some());
            }
        }
        assert!(parent.foreign_server("srv").is_some());
        Ok(())
    }

    #[test]
    fn cross_extension_removal_masks_frozen_definitions_and_dependencies() -> testresult::TestResult
    {
        let mut script = schema_postgres(
            r#"
            CREATE EXTENSION wrappers;
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER "Exact.Name";
            CREATE FOREIGN DATA WRAPPER "exact.name";
            ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER "Exact.Name";
        "#,
            ownership_context(),
        )?;
        script.enter_extension_script("wrappers", None);
        let mut script = schema_postgres("CREATE FOREIGN DATA WRAPPER installed_wrapper", script)?;
        script.enter_extension_script("servers", None);
        let parent = schema_postgres(
            r#"CREATE SERVER "Exact.Name" FOREIGN DATA WRAPPER "Exact.Name""#,
            script,
        )?;
        let wrapper = DependencyIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("Exact.Name").unwrap(),
        );
        let old_id = parent.foreign_server("Exact.Name").unwrap().id();
        let server = DependencyIdentity::foreign_server(old_id);
        let name = FullName::from_local_name("Exact.Name");
        let wrapper_member = OwnershipIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("Exact.Name").unwrap(),
        );
        let server_member = OwnershipIdentity::foreign_server(old_id);
        let parent = parent.freeze();

        let other_wrapper = DependencyIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("exact.name").unwrap(),
        );
        let installed = DependencyIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("installed_wrapper").unwrap(),
        );
        let wrappers = test_helpers::extension_identity(&parent, "wrappers");
        let servers = test_helpers::extension_identity(&parent, "servers");
        let removed_identities = [
            wrapper.clone(),
            server.clone(),
            installed,
            wrappers,
            servers,
        ];
        let installed_member = OwnershipIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("installed_wrapper").unwrap(),
        );
        let members = [&wrapper_member, &server_member, &installed_member];
        let snapshots = removed_identities.each_ref().map(|id| {
            (
                parent.direct_dependents(id),
                parent.direct_dependencies(id),
                parent.dependency_targets(id).to_vec(),
            )
        });
        let membership =
            members.map(|member| parent.extension_membership(member).map(str::to_owned));
        assert_eq!(
            membership.each_ref().map(|owner| owner.as_deref()),
            [Some("wrappers"), Some("servers"), Some("wrappers")]
        );
        let definitions = ["Exact.Name", "exact.name", "installed_wrapper"]
            .map(|name| std::ptr::from_ref(parent.foreign_data_wrapper(name).unwrap()));
        let server_definition = std::ptr::from_ref(parent.foreign_server("Exact.Name").unwrap());
        let assert_original_state = |catalog: &dyn BaseParseContext| {
            for (name, definition) in ["Exact.Name", "exact.name", "installed_wrapper"]
                .into_iter()
                .zip(definitions)
            {
                assert_eq!(
                    catalog.foreign_data_wrapper(name).map(std::ptr::from_ref),
                    Some(definition)
                );
            }
            assert_eq!(
                catalog.foreign_server("Exact.Name").map(std::ptr::from_ref),
                Some(server_definition)
            );
            assert!(catalog.extension_exists("wrappers"));
            assert!(catalog.extension_exists("servers"));
            assert_eq!(
                members.map(|member| catalog.extension_membership(member).map(str::to_owned)),
                membership
            );
            for (identity, (dependents, dependencies, targets)) in
                removed_identities.iter().zip(&snapshots)
            {
                assert_eq!(
                    &catalog.direct_dependents(identity),
                    dependents,
                    "{identity:?}"
                );
                assert_eq!(
                    &catalog.direct_dependencies(identity),
                    dependencies,
                    "{identity:?}"
                );
                assert_eq!(
                    catalog.dependency_targets(identity),
                    targets,
                    "{identity:?}"
                );
            }
        };

        let restricted =
            apply_ownership_sql(child(parent.clone()), "DROP EXTENSION wrappers RESTRICT")?
                .into_context();
        assert_eq!(
            restricted.problems().len(),
            1,
            "{:?}",
            restricted.problems()
        );
        assert_original_state(&restricted);

        let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", child(parent.clone()))?;
        assert!(!removed.extension_exists("wrappers"));
        assert!(!removed.extension_exists("servers"));
        assert!(removed.foreign_server("Exact.Name").is_none());
        assert!(removed.foreign_server_by_id(old_id).is_none());
        assert!(removed.foreign_data_wrapper("Exact.Name").is_none());
        assert!(removed.foreign_data_wrapper("exact.name").is_some());
        assert!(removed.foreign_data_wrapper("installed_wrapper").is_none());
        assert!(
            removed
                .ownership_definitions(ObjectKind::FOREIGN_SERVER, &name)
                .is_empty()
        );
        assert!(
            removed
                .ownership_definitions(ObjectKind::FOREIGN_DATA_WRAPPER, &name)
                .is_empty()
        );
        assert_eq!(removed.extension_membership(&wrapper_member), None);
        assert_eq!(removed.extension_membership(&server_member), None);
        assert_eq!(removed.extension_membership(&installed_member), None);
        assert_removed_from_graph(&removed, &removed_identities);
        assert_visible_foreign_objects(&removed, &["exact.name"], &[]);

        assert_original_state(&parent);
        let removed = removed.freeze();
        let mut recreated = schema_postgres(
            r#"
            CREATE FOREIGN DATA WRAPPER "Exact.Name";
            CREATE SERVER "Exact.Name" FOREIGN DATA WRAPPER "exact.name";
        "#,
            child(removed.clone()),
        )?;
        assert_eq!(
            recreated
                .foreign_server("Exact.Name")
                .unwrap()
                .definition()
                .wrapper_id(),
            recreated.foreign_data_wrapper_id("exact.name").unwrap()
        );
        let original_add = parent
            .extension_membership_history(&wrapper_member)
            .last()
            .unwrap();
        assert_eq!(original_add.member(), Some(&wrapper_member));
        let replacement = OwnershipIdentity::foreign_data_wrapper(
            recreated.foreign_data_wrapper_id("Exact.Name").unwrap(),
        );
        assert_ne!(replacement, wrapper_member);
        let history = recreated.extension_membership_history(&wrapper_member);
        assert_eq!(history.len(), 2);
        assert!(history[0].is_add());
        assert!(!history[1].is_add());
        assert_eq!(history[1].member(), Some(&wrapper_member));
        let definitions = recreated.ownership_definitions(ObjectKind::FOREIGN_DATA_WRAPPER, &name);
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].identity(), &replacement);
        recreated.apply_extension_membership(original_add);
        assert!(
            recreated
                .extension_membership_history(&replacement)
                .is_empty()
        );
        assert_eq!(recreated.extension_membership(&wrapper_member), None);
        assert_eq!(recreated.extension_membership(&server_member), None);
        assert_removed_from_graph(&recreated, &removed_identities);
        assert!(recreated.foreign_server_by_id(old_id).is_none());
        let history = recreated.extension_membership_history(&server_member);
        assert_eq!(history.len(), 2);
        assert!(history[0].is_add());
        assert!(!history[1].is_add());
        let new_id = recreated.foreign_server("Exact.Name").unwrap().id();
        assert_ne!(old_id, new_id);
        let new_member = OwnershipIdentity::foreign_server(new_id);
        assert_eq!(server_member.catalog_name(&parent).as_ref(), Some(&name));
        assert!(server_member.catalog_name(&recreated).is_none());
        assert_eq!(new_member.catalog_name(&recreated).as_ref(), Some(&name));
        let owners = recreated.ownership_definitions(ObjectKind::FOREIGN_SERVER, &name);
        assert_eq!(owners.len(), 1);
        assert_eq!(owners[0].identity(), &new_member);
        recreated.apply_extension_membership(
            parent
                .extension_membership_history(&server_member)
                .last()
                .unwrap(),
        );
        assert!(
            recreated
                .extension_membership_history(&new_member)
                .is_empty()
        );
        let server = DependencyIdentity::foreign_server(new_id);
        assert_normal_dependency(&recreated, &other_wrapper, &server);
        assert!(recreated.direct_dependents(&server).is_empty());
        assert_visible_foreign_objects(&recreated, &["Exact.Name", "exact.name"], &["Exact.Name"]);
        assert_original_state(&parent);

        let duplicate =
            apply_ownership_sql(recreated, r#"CREATE FOREIGN DATA WRAPPER "Exact.Name""#)?
                .into_context();
        let duplicate = apply_ownership_sql(
            duplicate,
            r#"CREATE SERVER "Exact.Name" FOREIGN DATA WRAPPER "Exact.Name""#,
        )?
        .into_context();
        assert_eq!(duplicate.problems().len(), 2, "{:?}", duplicate.problems());
        assert_eq!(
            duplicate
                .foreign_server("Exact.Name")
                .unwrap()
                .definition()
                .wrapper_id(),
            duplicate.foreign_data_wrapper_id("exact.name").unwrap()
        );
        assert!(duplicate.direct_dependents(&wrapper).is_empty());
        Ok(())
    }

    #[test]
    fn dropping_server_owner_removes_inherited_server_and_preserves_wrapper()
    -> testresult::TestResult {
        let parent = schema_postgres(
            "
            CREATE EXTENSION wrappers;
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER wrapper;
            ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER server FOREIGN DATA WRAPPER wrapper;
            ALTER EXTENSION servers ADD SERVER server;
        ",
            ownership_context(),
        )?
        .freeze();
        let wrapper = DependencyIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("wrapper").unwrap(),
        );
        let server =
            DependencyIdentity::foreign_server(parent.foreign_server("server").unwrap().id());
        let owner = test_helpers::extension_identity(&parent, "servers");
        let member =
            OwnershipIdentity::foreign_server(parent.foreign_server("server").unwrap().id());

        for sql in [
            "DROP EXTENSION servers RESTRICT",
            "DROP EXTENSION servers CASCADE",
        ] {
            let removed = schema_postgres(sql, child(parent.clone()))?;
            assert!(!removed.extension_exists("servers"));
            assert!(removed.extension_exists("wrappers"));
            assert!(removed.foreign_server("server").is_none());
            assert_eq!(removed.extension_membership(&member), None);
            assert_removed_from_graph(&removed, &[server.clone(), owner.clone()]);
            assert!(removed.direct_dependencies(&server).is_empty());
            assert!(removed.direct_dependencies(&owner).is_empty());
            assert!(
                removed
                    .direct_dependents(&wrapper)
                    .iter()
                    .all(|edge| { edge.dependent() != &server })
            );
            assert_visible_foreign_objects(&removed, &["wrapper"], &[]);

            let recreated = schema_postgres(
                "CREATE FOREIGN DATA WRAPPER replacement;
                 CREATE SERVER server FOREIGN DATA WRAPPER replacement",
                removed,
            )?;
            assert_eq!(
                recreated
                    .foreign_server("server")
                    .unwrap()
                    .definition()
                    .wrapper_id(),
                recreated.foreign_data_wrapper_id("replacement").unwrap()
            );
            assert_eq!(recreated.extension_membership(&member), None);
            assert!(recreated.direct_dependents(&server).is_empty());
            assert_normal_dependency(
                &recreated,
                &DependencyIdentity::foreign_data_wrapper(
                    recreated.foreign_data_wrapper_id("replacement").unwrap(),
                ),
                &DependencyIdentity::foreign_server(
                    recreated.foreign_server("server").unwrap().id(),
                ),
            );
            assert_visible_foreign_objects(&recreated, &["replacement", "wrapper"], &["server"]);
            assert_eq!(
                parent
                    .foreign_server("server")
                    .unwrap()
                    .definition()
                    .wrapper_id(),
                parent.foreign_data_wrapper_id("wrapper").unwrap()
            );
            assert_eq!(parent.extension_membership(&member), Some("servers"));
        }

        let detached = schema_postgres(
            "ALTER EXTENSION servers DROP SERVER server;
             DROP EXTENSION servers RESTRICT",
            child(parent.clone()),
        )?;
        assert!(!detached.extension_exists("servers"));
        assert_eq!(detached.extension_membership(&member), None);
        assert!(detached.direct_dependents(&server).is_empty());
        assert_removed_from_graph(&detached, std::slice::from_ref(&owner));
        assert!(detached.direct_dependencies(&owner).is_empty());
        let dependencies = detached.direct_dependencies(&server);
        assert_eq!(dependencies.len(), 1);
        assert_eq!(dependencies[0].kind(), DependencyKind::Normal);
        assert_eq!(dependencies[0].target(), &wrapper);
        assert!(
            detached
                .direct_dependents(&wrapper)
                .contains(&dependencies[0])
        );
        assert_visible_foreign_objects(&detached, &["wrapper"], &["server"]);
        Ok(())
    }

    #[test]
    fn membership_detachment_keeps_the_server_dependency() -> testresult::TestResult {
        let parent = schema_postgres(
            "
            CREATE EXTENSION wrappers;
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER server FOREIGN DATA WRAPPER wrapper;
            ALTER EXTENSION wrappers ADD FOREIGN DATA WRAPPER wrapper;
            ALTER EXTENSION servers ADD SERVER server;
        ",
            ownership_context(),
        )?;
        let parent = parent.freeze();
        let wrapper = DependencyIdentity::foreign_data_wrapper(
            parent.foreign_data_wrapper_id("wrapper").unwrap(),
        );
        let server =
            DependencyIdentity::foreign_server(parent.foreign_server("server").unwrap().id());

        let wrappers = test_helpers::extension_identity(&parent, "wrappers");
        let servers = test_helpers::extension_identity(&parent, "servers");
        for (sql, member, extension, expected_membership) in [
            (
                "ALTER EXTENSION wrappers DROP FOREIGN DATA WRAPPER wrapper",
                &wrapper,
                &wrappers,
                (None, Some("servers")),
            ),
            (
                "ALTER EXTENSION servers DROP SERVER server",
                &server,
                &servers,
                (Some("wrappers"), None),
            ),
        ] {
            let detached = schema_postgres(sql, child(parent.clone()))?;
            for id in [&wrapper, &server, &wrappers, &servers] {
                let retained = |edge: &DependencyEdge| {
                    !((edge.target() == extension
                        && edge.dependent() == member
                        && edge.kind() == DependencyKind::ExtensionMember)
                        || (edge.target() == member
                            && edge.dependent() == extension
                            && edge.kind() == DependencyKind::ExtensionOwner))
                };
                let dependents: Vec<_> = parent
                    .direct_dependents(id)
                    .into_iter()
                    .filter(retained)
                    .collect();
                let dependencies: Vec<_> = parent
                    .direct_dependencies(id)
                    .into_iter()
                    .filter(retained)
                    .collect();
                assert_eq!(detached.direct_dependents(id), dependents, "{id:?}");
                assert_eq!(detached.direct_dependencies(id), dependencies, "{id:?}");
                assert_eq!(
                    detached.dependency_targets(id),
                    dependencies
                        .iter()
                        .map(|edge| edge.target().clone())
                        .collect::<Vec<_>>(),
                    "{id:?}"
                );
            }
            let wrapper_member = OwnershipIdentity::foreign_data_wrapper(
                parent.foreign_data_wrapper_id("wrapper").unwrap(),
            );
            let server_member =
                OwnershipIdentity::foreign_server(parent.foreign_server("server").unwrap().id());
            assert_eq!(
                (
                    detached.extension_membership(&wrapper_member),
                    detached.extension_membership(&server_member)
                ),
                expected_membership
            );
            assert!(
                detached
                    .direct_dependencies(&server)
                    .iter()
                    .any(|edge| edge.target() == &wrapper && edge.kind() == DependencyKind::Normal)
            );
            assert!(
                detached.direct_dependents(&wrapper).iter().any(
                    |edge| edge.dependent() == &server && edge.kind() == DependencyKind::Normal
                )
            );
            assert!(detached.foreign_data_wrapper("wrapper").is_some());
            assert!(detached.foreign_server("server").is_some());
            let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", detached)?;
            assert!(removed.extension_exists("servers"));
            assert_eq!(
                removed.foreign_server("server").is_some(),
                member == &wrapper
            );
        }
        Ok(())
    }
}
