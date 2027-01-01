//! Store user mappings by compound server and principal key.
use crate::{
    catalog_objects::UserMapping,
    context::{
        DeletedCatalogBinding, FrozenBaseContext, FrozenCatalogAccess, UserMappingInfoRead,
        schema_file_context::layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap},
    },
    sem::{PrivilegeRole, SourcePathWithSpan, UserMappingIdentity},
};

impl Definition<String> for UserMapping {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        UserMappingInfoRead::frozen_user_mapping_binding(base, FrozenCatalogAccess(()), key)
    }

    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        UserMappingInfoRead::frozen_deleted_user_mapping_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<String> for UserMapping {
    type Id = u64;
    fn identity(&self) -> Self::Id {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        UserMappingInfoRead::frozen_user_mapping_key(base, FrozenCatalogAccess(()), id)
    }
}

// Role equality uses only its name. Lengths count bytes so quoted names can
// contain arbitrary separators without changing the component boundaries.
fn mapping_key(server: u64, principal: &PrivilegeRole) -> String {
    match principal {
        PrivilegeRole::Public => format!("{server}:public"),
        PrivilegeRole::Role(owner) => {
            if let Some(keyword) = owner.session_keyword() {
                return format!("{server}:session:{keyword}");
            }
            let name = owner.name().expect("named role");
            let prefix = format!("{server}:named:{}:{name}", name.len());
            match owner.resolved_role() {
                Some(role) => format!("{prefix}:resolved:{}:{}", role.name().len(), role.name()),
                None => prefix,
            }
        }
    }
}

#[cfg(test)]
mod test_mapping_key {
    use crate::{
        context::schema_file_context::layered_map::user_mapping::mapping_key,
        sem::{OwnerSpecification, PrivilegeRole, Role},
    };
    #[test]
    fn compound_keys_preserve_principal_equality() {
        let mut principals = vec![
            PrivilegeRole::Public,
            PrivilegeRole::Role(OwnerSpecification::current_user()),
            PrivilegeRole::Role(OwnerSpecification::current_role()),
            PrivilegeRole::Role(OwnerSpecification::session_user()),
        ];
        for name in [
            "public",
            "CURRENT_USER",
            "CURRENT_ROLE",
            "SESSION_USER",
            "a:resolved:1:b",
            "役:割",
        ] {
            principals.push(PrivilegeRole::Role(OwnerSpecification::named(name)));
            principals.push(PrivilegeRole::Role(OwnerSpecification::role(&Role::from(
                name,
            ))));
        }
        for left in &principals {
            for right in &principals {
                assert_eq!(mapping_key(1, left) == mapping_key(1, right), left == right);
                assert_ne!(mapping_key(1, left), mapping_key(2, right));
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MappingCatalog(LayeredCatalogMap<String, UserMapping>);

impl MappingCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(crate) fn contains(&self, key: &UserMappingIdentity) -> bool {
        self.0
            .get(&mapping_key(key.server().raw(), key.principal()))
            .is_some()
    }

    pub(crate) fn insert(&mut self, key: &UserMappingIdentity) {
        self.0.insert(
            &mapping_key(key.server().raw(), key.principal()),
            UserMapping::new(),
        );
    }

    pub(crate) fn remove(
        &mut self,
        key: &UserMappingIdentity,
        source: Option<&SourcePathWithSpan>,
    ) {
        let key = mapping_key(key.server().raw(), key.principal());
        self.0.remove(&key, source.cloned());
    }
}

#[cfg(test)]
mod test_mapping_catalog {
    use crate::{
        context::{
            BaseParseContext, ForeignServerInfoRead, ParseContext,
            dependency::{DependencyIdentity, DependencyInfoRead},
            schema_file_context::layered_map::user_mapping::mapping_key,
        },
        sem::SemAst,
        test_helpers::{
            apply_located_ownership_sql, apply_ownership_sql, ownership_context,
            schema_creation_child as child, schema_postgres,
        },
    };

    #[rstest::rstest]
    fn same_pair_recreation(#[values(false, true)] inherited: bool) -> testresult::TestResult {
        let context = schema_postgres(
            "
            CREATE EXTENSION servers;
            CREATE FOREIGN DATA WRAPPER w;
            CREATE SERVER s FOREIGN DATA WRAPPER w;
            ALTER EXTENSION servers ADD SERVER s;
        ",
            ownership_context(),
        )?;
        let create = "CREATE USER MAPPING FOR PUBLIC SERVER s";
        let (ast, context) = apply_ownership_sql(context, create)?.into_parts();
        let SemAst::UserMapping(change) = ast else {
            panic!("expected mapping")
        };
        let key = change.identity().unwrap();
        let encoded = mapping_key(key.server().raw(), key.principal());
        let server = DependencyIdentity::foreign_server(key.server());
        let mapping = DependencyIdentity::user_mapping(key);
        let catalog = &context.catalog().user_mappings.0;
        let old = catalog.get(&encoded).unwrap().id();
        let mapping_edges = |catalog: &dyn BaseParseContext| {
            catalog
                .direct_dependents(&server)
                .into_iter()
                .filter(|edge| edge.dependent() == &mapping)
                .count()
        };
        assert_eq!(mapping_edges(&context), 1);
        let (layer, parent) = if inherited {
            let parent = context.freeze();
            (child(parent.clone()), Some(parent))
        } else {
            (context, None)
        };
        let skipped = schema_postgres(
            "CREATE USER MAPPING IF NOT EXISTS FOR PUBLIC SERVER s",
            layer,
        )?;
        assert!(skipped.catalog().user_mappings.0.by_id(old).is_some());
        assert_eq!(mapping_edges(&skipped), 1);
        let drop_sql = "DROP USER MAPPING FOR PUBLIC SERVER s";
        let removed =
            apply_located_ownership_sql(skipped, &format!("-- drop\n{drop_sql};"), drop_sql)?;
        assert!(!removed.has_user_mapping(key));
        assert_eq!(mapping_edges(&removed), 0);
        assert!(removed.dependency_targets(&mapping).is_empty());
        let next = if inherited {
            child(removed.freeze())
        } else {
            removed
        };
        let (deleted, source) = next.catalog().user_mappings.0.deleted(&encoded).unwrap();
        assert_eq!(deleted.id(), old);
        assert_eq!(source.as_ref().unwrap().span().offset(), "-- drop\n".len());
        let recreated = schema_postgres(create, next)?;
        let catalog = &recreated.catalog().user_mappings.0;
        assert_ne!(catalog.get(&encoded).unwrap().id(), old);
        assert!(catalog.by_id(old).is_none());
        assert_eq!(mapping_edges(&recreated), 1);
        assert_eq!(
            recreated.dependency_targets(&mapping),
            std::slice::from_ref(&server)
        );
        if let Some(parent) = parent {
            assert!(parent.mappings().unwrap().0.by_id(old).is_some());
            assert_eq!(mapping_edges(&parent), 1);
            assert_eq!(
                parent.dependency_targets(&mapping),
                std::slice::from_ref(&server)
            );
        }
        let cascade = "DROP EXTENSION servers CASCADE";
        let dropped =
            apply_located_ownership_sql(recreated, &format!("-- cascade\n{cascade};"), cascade)?;
        let (_, source) = dropped.catalog().user_mappings.0.deleted(&encoded).unwrap();
        assert_eq!(
            source.as_ref().unwrap().span().offset(),
            "-- cascade\n".len()
        );
        Ok(())
    }
}

impl MappingCatalog {
    pub(crate) fn frozen_user_mapping_binding(&self, key: &String) -> Option<&UserMapping> {
        self.0.get(key)
    }

    pub(crate) fn frozen_deleted_user_mapping_binding(
        &self,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, UserMapping>> {
        self.0.deleted(key)
    }

    pub(crate) fn frozen_user_mapping_key(&self, id: u64) -> Option<&String> {
        self.0.by_id(id).map(|(key, _)| key)
    }
}
