//! Catalog visibility and dependency removal for foreign-data wrappers and servers.

use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, CreateForeignDataWrapper, ExtensionMembershipChange,
        ForeignServerDefinition, OwnershipIdentity,
    },
};

impl crate::context::ForeignServerInfoRead for SchemaCatalog {
    fn foreign_server(&self, name: &str) -> Option<&ForeignServerDefinition> {
        if let Some(definition) = self.foreign_servers.get(name) {
            definition.as_ref()
        } else {
            self.base.foreign_server(name)
        }
    }
}

impl crate::context::ForeignServerInfoWrite for SchemaFileContext {
    fn register_foreign_server(&mut self, definition: &ForeignServerDefinition) {
        self.inner
            .catalog
            .foreign_servers
            .insert(definition.name().to_owned(), Some(definition.clone()));
        self.register_dependency(
            DependencyIdentity::foreign_data_wrapper(definition.wrapper()),
            DependentForeignData::server(definition.name()).registration(DependencyKind::Normal),
        );
        self.record_named_extension_member(
            ObjectKind::FOREIGN_SERVER,
            &FullName::from_local_name(definition.name()),
        );
    }
}

impl crate::context::ForeignDataWrapperInfoRead for SchemaCatalog {
    fn foreign_data_wrapper(&self, name: &str) -> Option<&CreateForeignDataWrapper> {
        if let Some(definition) = self.foreign_data_wrappers.get(name) {
            definition.as_ref()
        } else {
            self.base.foreign_data_wrapper(name)
        }
    }
}

impl crate::context::ForeignDataWrapperInfoWrite for SchemaFileContext {
    fn register_foreign_data_wrapper(mut self, definition: &CreateForeignDataWrapper) -> Self {
        self.inner
            .catalog
            .foreign_data_wrappers
            .insert(definition.name().to_owned(), Some(definition.clone()));
        self.record_named_extension_member(
            ObjectKind::FOREIGN_DATA_WRAPPER,
            &FullName::from_local_name(definition.name()),
        );
        self
    }
}

#[derive(Debug)]
pub(super) enum DependentForeignData {
    Wrapper(String),
    Server(String),
}

impl DependentForeignData {
    fn server(name: &str) -> Self {
        Self::Server(name.to_owned())
    }

    pub(super) fn extension_registration(
        context: &SchemaFileContext,
        member: &OwnershipIdentity,
    ) -> Option<DependencyRegistration> {
        let name = member.name().name().as_str();
        let action = match member.kind() {
            ObjectKind::FOREIGN_DATA_WRAPPER => {
                Self::Wrapper(context.foreign_data_wrapper(name)?.name().to_owned())
            }
            ObjectKind::FOREIGN_SERVER => Self::server(context.foreign_server(name)?.name()),
            _ => return None,
        };
        Some(action.registration(DependencyKind::ExtensionMember))
    }

    fn registration(self, kind: DependencyKind) -> DependencyRegistration {
        let identity = match &self {
            Self::Wrapper(name) => DependencyIdentity::foreign_data_wrapper(name),
            Self::Server(name) => DependencyIdentity::foreign_server(name),
        };
        DependencyRegistration::new(identity, kind, Arc::new(self))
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
        let (kind, name) = match self {
            Self::Wrapper(name) => (ObjectKind::FOREIGN_DATA_WRAPPER, name),
            Self::Server(name) => (ObjectKind::FOREIGN_SERVER, name),
        };
        let member = OwnershipIdentity::named(kind, &FullName::from_local_name(name));
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        let catalog = &mut context.inner.catalog;
        match self {
            Self::Wrapper(name) => {
                catalog.foreign_data_wrappers.insert(name.clone(), None);
            }
            Self::Server(name) => {
                catalog.foreign_servers.insert(name.clone(), None);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_foreign_data_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ExtensionInfoRead, ForeignDataWrapperInfoRead, ForeignServerInfoRead,
            OwnershipInfoRead, ParseContext, dependency::DependencyIdentity,
        },
        names::FullName,
        sem::OwnershipIdentity,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_creation::child,
            statements::schema_postgres,
        },
    };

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
        let wrapper = DependencyIdentity::foreign_data_wrapper("Exact.Name");
        let server = DependencyIdentity::foreign_server("Exact.Name");
        let name = FullName::from_local_name("Exact.Name");
        let wrapper_member = OwnershipIdentity::named(ObjectKind::FOREIGN_DATA_WRAPPER, &name);
        let server_member = OwnershipIdentity::named(ObjectKind::FOREIGN_SERVER, &name);
        let parent = parent.freeze();

        let restricted =
            apply_ownership_sql(child(parent.clone()), "DROP EXTENSION wrappers RESTRICT")?
                .into_context();
        assert_eq!(
            restricted.problems().len(),
            1,
            "{:?}",
            restricted.problems()
        );
        assert!(restricted.extension_exists("wrappers"));
        assert!(restricted.extension_exists("servers"));
        assert!(restricted.foreign_data_wrapper("Exact.Name").is_some());
        assert!(restricted.foreign_server("Exact.Name").is_some());
        assert_eq!(
            restricted.extension_membership(&wrapper_member),
            Some("wrappers")
        );
        assert_eq!(
            restricted.extension_membership(&server_member),
            Some("servers")
        );
        assert!(
            restricted
                .direct_dependents(&wrapper)
                .iter()
                .any(|edge| edge.dependent() == &server)
        );

        let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", child(parent.clone()))?;
        assert!(!removed.extension_exists("wrappers"));
        assert!(!removed.extension_exists("servers"));
        assert!(removed.foreign_server("Exact.Name").is_none());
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
        assert!(removed.direct_dependents(&wrapper).is_empty());
        assert!(removed.direct_dependents(&server).is_empty());
        assert!(parent.foreign_server("Exact.Name").is_some());
        assert_eq!(parent.extension_membership(&server_member), Some("servers"));

        let recreated = schema_postgres(
            r#"
            CREATE FOREIGN DATA WRAPPER "Exact.Name";
            CREATE SERVER "Exact.Name" FOREIGN DATA WRAPPER "exact.name";
        "#,
            child(removed.freeze()),
        )?;
        assert_eq!(
            recreated.foreign_server("Exact.Name").unwrap().wrapper(),
            "exact.name"
        );
        assert_eq!(recreated.extension_membership(&wrapper_member), None);
        assert_eq!(recreated.extension_membership(&server_member), None);
        assert!(recreated.direct_dependents(&wrapper).is_empty());
        assert!(recreated.direct_dependents(&server).is_empty());
        let mut names = Vec::new();
        recreated.local_named_objects(&mut |_, name| names.push(name.clone()));
        assert_eq!(names.iter().filter(|listed| *listed == &name).count(), 2);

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
            duplicate.foreign_server("Exact.Name").unwrap().wrapper(),
            "exact.name"
        );
        assert!(duplicate.direct_dependents(&wrapper).is_empty());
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
        let wrapper = DependencyIdentity::foreign_data_wrapper("wrapper");
        let server = DependencyIdentity::foreign_server("server");

        let detached_wrapper = schema_postgres(
            "
            ALTER EXTENSION wrappers DROP FOREIGN DATA WRAPPER wrapper;
            DROP EXTENSION wrappers;
        ",
            child(parent.clone()),
        )?;
        assert!(detached_wrapper.foreign_data_wrapper("wrapper").is_some());
        assert!(
            detached_wrapper
                .direct_dependents(&wrapper)
                .iter()
                .any(|edge| edge.dependent() == &server)
        );

        let detached_server =
            schema_postgres("ALTER EXTENSION servers DROP SERVER server", child(parent))?;
        assert!(
            detached_server
                .direct_dependents(&wrapper)
                .iter()
                .any(|edge| edge.dependent() == &server)
        );
        let removed = schema_postgres("DROP EXTENSION wrappers CASCADE", detached_server)?;
        assert!(removed.extension_exists("servers"));
        assert!(removed.foreign_server("server").is_none());
        Ok(())
    }
}
