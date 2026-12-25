use crate::{
    ast::{Dialect, ObjectKind},
    context::{
        EventTriggerInfoRead, FrozenCatalog, GetSourcePathWithSpanOpt, OwnershipInfoRead,
        RoleInfoRead, SequenceInfoRead, TableInfoRead, TypeInfoRead, ViewInfoRead,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{
        AlterOwner, AlterSequence, AnalysisError, CreateFunction, CreateSchema,
        ObjectPrivilegeChange, ObjectPrivilegeDeclaration, OwnedObjectDefinition,
        OwnerSpecification, OwnershipIdentity, OwnershipIdentityLegacy, Role,
        RoleMembershipDeclaration, TypeDefinition, ownership::model_definitions,
    },
};

impl RoleInfoRead for SchemaCatalog {
    fn role_by_name(&self, name: &str) -> Option<&Role> {
        if let Some(role) = self.registered_role_by_name(name) {
            Some(role)
        } else {
            self.configured_roles.role(name).map(|role| {
                if role.membership_declarations().is_empty() {
                    self.base.role_by_name(name).unwrap_or(role)
                } else {
                    role
                }
            })
        }
    }
    fn registered_role_by_name(&self, name: &str) -> Option<&Role> {
        if let Some(role) = self.ownership.role(name) {
            Some(role)
        } else {
            self.base.registered_role_by_name(name)
        }
    }
}

#[cfg(test)]
mod test_roles_are_retained_in_the_selected_catalog {
    use crate::{
        context::{ParseContext, RoleInfoRead},
        sem::Role,
        test_helpers::ownership::ownership_context,
    };

    #[test]
    fn roles_are_retained_in_the_selected_catalog() {
        let context = ownership_context();
        assert_eq!(context.role_by_name("alice").map(Role::name), Some("alice"));
        assert!(context.role_by_name("ALICE").is_none());
        let frozen = context.freeze();
        assert_eq!(frozen.role_by_name("alice").map(Role::name), Some("alice"));
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct LargeObjectDeclarations {
    privileges: Vec<ObjectPrivilegeDeclaration>,
}

impl OwnershipInfoRead for SchemaCatalog {
    fn large_object_privilege_declarations(&self, oid: u32) -> &[ObjectPrivilegeDeclaration] {
        self.large_objects.get(&oid).map_or_else(
            || self.base.large_object_privilege_declarations(oid),
            |declarations| declarations.privileges.as_slice(),
        )
    }

    fn schema_routine_targets(&self, schema: &str) -> Vec<OwnershipIdentity> {
        let mut targets = self.functions.builtin_targets(schema);
        let builtin_count = targets.len();
        for identity in self.registered_schema_routines(schema) {
            if !targets[..builtin_count].contains(&identity) {
                targets.push(identity.as_ref().clone());
            }
        }
        targets
    }
    fn schema_is_system_required(&self, name: &str) -> bool {
        self.base.schema_is_system_required(name)
    }
    fn schema_comment(&self, name: &str) -> Option<&str> {
        let key = FullName::from_local_name(name)
            .to_sql(Dialect::postgres())
            .ok()?;
        match self.schema_comments.get(&key) {
            Some(text) => text.as_deref(),
            None => self.base.schema_comment(name),
        }
    }

    fn schema_definition(&self, name: &str) -> Option<&CreateSchema> {
        if let Some(definition) = self.schemas.get(name) {
            definition.as_ref()
        } else {
            self.base.schema_definition(name)
        }
    }
    fn routine_definitions(&self, name: &FullName) -> Vec<CreateFunction> {
        self.functions.definitions(name)
    }
    fn exact_routine_definition(&self, identity: &OwnershipIdentity) -> Option<CreateFunction> {
        self.functions.exact(identity)
    }
    fn ownership_definitions(
        &self,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        if (kind == ObjectKind::TABLE && self.get_table_impl(name).is_none())
            || (kind == ObjectKind::TYPE && self.types.masks_type(name))
        {
            return Vec::new();
        }
        if matches!(kind, ObjectKind::VIEW | ObjectKind::MATERIALIZED_VIEW)
            && self.get_view_impl(name).is_none()
        {
            return Vec::new();
        }
        let local_name = name.name().as_str();
        if kind == ObjectKind::FOREIGN_DATA_WRAPPER {
            let Some(id) = self.foreign_data_wrappers.id(local_name) else {
                return Vec::new();
            };
            return self
                .exact_ownership(&OwnershipIdentity::foreign_data_wrapper(id))
                .cloned()
                .into_iter()
                .collect();
        }
        if kind == ObjectKind::FOREIGN_SERVER {
            let Some(server) = self.foreign_servers.get(local_name) else {
                return Vec::new();
            };
            return self
                .exact_ownership(&OwnershipIdentity::foreign_server(server.id()))
                .cloned()
                .into_iter()
                .collect();
        }
        if (kind == ObjectKind::SCHEMA && self.schemas.get(local_name).is_some_and(Option::is_none))
            || (kind == ObjectKind::EVENT_TRIGGER
                && self
                    .event_triggers
                    .get(local_name)
                    .is_some_and(Option::is_none))
        {
            return Vec::new();
        }
        let mut definitions = self.effective_ownership_definitions(kind, name);
        definitions.retain(|definition| {
            !self.ownership.is_removed(definition.identity())
                && !self.functions.masks(definition.identity())
        });
        definitions
    }
}

#[cfg(test)]
mod test_drop_schema_ownership {
    use crate::{
        ast::ObjectKind,
        context::{OwnershipInfoRead, ParseContext},
        names::FullName,
        test_helpers::schema_creation::{apply, child, postgres},
    };

    #[test]
    fn dropped_inherited_schema_cannot_be_reowned() -> testresult::TestResult {
        let parent = postgres("CREATE SCHEMA app AUTHORIZATION alice")?.freeze();
        let name = FullName::from_local_name("app");
        let removed = apply(child(parent.clone()), "DROP SCHEMA app")?;
        assert!(removed.schema_definition("app").is_none());
        assert!(
            removed
                .ownership_definitions(ObjectKind::SCHEMA, &name)
                .is_empty()
        );

        let rejected = apply(removed, "ALTER SCHEMA app OWNER TO bob")?;
        assert_eq!(rejected.problems()[0].code(), "ownership_target_not_found");
        assert!(rejected.schema_definition("app").is_none());
        assert!(
            rejected
                .ownership_definitions(ObjectKind::SCHEMA, &name)
                .is_empty()
        );

        let fresh = apply(rejected, "CREATE SCHEMA app")?;
        let definitions = fresh.ownership_definitions(ObjectKind::SCHEMA, &name);
        assert_eq!(definitions.len(), 1);
        assert!(definitions[0].owner().is_none());
        assert!(fresh.schema_definition("app").unwrap().owner().is_none());
        assert!(
            parent.ownership_definitions(ObjectKind::SCHEMA, &name)[0]
                .owner()
                .is_some()
        );
        Ok(())
    }
}

impl SchemaCatalog {
    fn effective_ownership_definitions(
        &self,
        kind: ObjectKind,
        name: &FullName,
    ) -> Vec<OwnedObjectDefinition> {
        let modeled = model_definitions(self, kind, name);
        let mut definitions = self.ownership.definitions(kind, name);
        if !modeled.is_empty() {
            // Current-layer inventory overrides precede modeled/base snapshots.
            // Mutable DDL is updated directly; immutable definitions retain only
            // an ownership override, which must also survive freezing.
            if definitions.is_empty() {
                if kind == ObjectKind::TYPE
                    && self
                        .get_type_impl(name)
                        .is_some_and(|definition| definition.is_builtin())
                {
                    let inherited = self.base.ownership_definitions(kind, name);
                    if !inherited.is_empty() {
                        return inherited;
                    }
                }
                return modeled;
            }
            for definition in modeled {
                if !OwnedObjectDefinition::contains_identity(&definitions, definition.identity()) {
                    definitions.push(definition);
                }
            }
            return definitions;
        }
        for base in self.base.ownership_definitions(kind, name) {
            if !OwnedObjectDefinition::contains_identity(&definitions, base.identity()) {
                definitions.push(base);
            }
        }
        definitions
    }
}

#[cfg(test)]
mod test_ownership_only_override_wins_over_immutable_base_definition {
    use crate::{
        ast::ObjectKind,
        context::{OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::Role,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };

    #[rstest::rstest]
    #[case::unknown_base_owner(false)]
    #[case::known_base_owner(true)]
    fn ownership_only_override_wins_over_immutable_base_definition(
        #[case] known_base_owner: bool,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        if known_base_owner {
            context = apply_ownership_sql(context, "ALTER TYPE pg_catalog.int4 OWNER TO alice")?
                .into_context();
        }
        let name = FullName::with_schema("pg_catalog", "int4");
        let before = context.ownership_definitions(ObjectKind::TYPE, &name);
        let base = context.freeze();
        let child = schema_layer(std::path::Path::new("child.sql"), &base);
        let result = apply_ownership_sql(child, "ALTER TYPE pg_catalog.int4 OWNER TO bob")?;
        let definitions = result
            .context()
            .ownership_definitions(ObjectKind::TYPE, &name);
        assert_eq!(definitions.len(), 1);
        assert_eq!(
            definitions[0]
                .owner()
                .unwrap()
                .resolved_role()
                .map(Role::name),
            Some("bob")
        );
        assert_eq!(base.ownership_definitions(ObjectKind::TYPE, &name), before);
        let child_base = result.into_context().freeze();
        let grandchild = schema_layer(std::path::Path::new("grandchild.sql"), &child_base);
        assert_eq!(
            grandchild.ownership_definitions(ObjectKind::TYPE, &name),
            definitions
        );
        let changed = apply_ownership_sql(grandchild, "ALTER TYPE pg_catalog.int4 OWNER TO alice")?;
        assert_eq!(
            changed
                .context()
                .ownership_definitions(ObjectKind::TYPE, &name)[0]
                .owner()
                .unwrap()
                .resolved_role()
                .map(Role::name),
            Some("alice")
        );
        assert_eq!(
            child_base.ownership_definitions(ObjectKind::TYPE, &name),
            definitions
        );
        Ok(())
    }
}
impl SchemaFileContext {
    pub(super) fn change_dependent_sequence_owners(
        &mut self,
        relation: &TableName,
        owner: &OwnerSpecification,
    ) {
        for mut sequence in self.sequences_owned_by(relation) {
            sequence.change_owner(owner);
            self.store_owned_sequence_update(&sequence);
        }
    }
}

#[cfg(test)]
mod test_dependent_sequence_owners_follow_table_changes_across_layers {
    use crate::{
        ast::ObjectKind,
        context::{MutSourcePathWithSpan, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::Role,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer, source_span,
        },
    };

    #[test]
    fn dependent_sequence_owners_follow_table_changes_across_layers() -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE public.t (id integer)")?
                .into_context();
        let context =
            apply_ownership_sql(context, "CREATE SEQUENCE public.s OWNED BY public.t.id")?
                .into_context();
        let base = context.freeze();
        let mut context = schema_layer(std::path::Path::new("next.sql"), &base);
        MutSourcePathWithSpan::set_source_path_with_span(&mut context, &source_span());
        let result = apply_ownership_sql(context, "ALTER TABLE public.t OWNER TO bob")?;
        let name = FullName::with_schema("public", "s");
        let definitions = result
            .context()
            .ownership_definitions(ObjectKind::from(38), &name);
        assert_eq!(
            definitions[0]
                .owner()
                .unwrap()
                .resolved_role()
                .map(Role::name),
            Some("bob")
        );
        assert!(
            base.ownership_definitions(ObjectKind::from(38), &name)[0]
                .owner()
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn removed_sequence_dependency_does_not_leave_stale_owner_cascades() -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE public.t (id integer)")?
                .into_context();
        let context =
            apply_ownership_sql(context, "CREATE SEQUENCE public.s OWNED BY public.t.id")?
                .into_context();
        let result = apply_ownership_sql(context, "ALTER SEQUENCE public.s OWNED BY NONE")?;
        let context = result.into_context();
        let result = apply_ownership_sql(context, "ALTER TABLE public.t OWNER TO bob")?;
        let definitions = result
            .context()
            .ownership_definitions(ObjectKind::from(38), &FullName::with_schema("public", "s"));
        assert!(definitions[0].owner().is_none());
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing_role("ALTER TABLE public.t OWNER TO missing")]
    #[case::unrelated_change("ALTER TABLE public.t ALTER COLUMN id SET DEFAULT 1")]
    fn only_a_successful_owner_command_cascades_to_sequences(
        #[case] alteration: &str,
    ) -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE public.t (id integer)")?
                .into_context();
        let context =
            apply_ownership_sql(context, "ALTER TABLE public.t OWNER TO alice")?.into_context();
        let context =
            apply_ownership_sql(context, "CREATE SEQUENCE public.s OWNED BY public.t.id")?
                .into_context();
        let result = apply_ownership_sql(context, alteration)?;
        let definitions = result
            .context()
            .ownership_definitions(ObjectKind::from(38), &FullName::with_schema("public", "s"));
        assert!(definitions[0].owner().is_none());
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn apply_ownership_change(
        mut self,
        alteration: &AlterOwner,
    ) -> Result<Self, AnalysisError> {
        let Some(identity) = alteration.applied_identity() else {
            return Ok(self);
        };
        let owner = alteration.owner();
        match identity {
            OwnershipIdentity::Legacy(key) => self.change_legacy_owner(key, owner)?,
            OwnershipIdentity::ForeignDataWrapper(_) | OwnershipIdentity::ForeignServer(_) => {
                self.change_foreign_owner(identity, owner)
            }
        }
        Ok(self)
    }
    fn change_foreign_owner(&mut self, identity: &OwnershipIdentity, owner: &OwnerSpecification) {
        let mut definition = self.foreign_definition(identity);
        definition.change_owner(owner);
        self.inner.catalog.ownership.insert(&definition);
    }
    fn foreign_definition(&self, identity: &OwnershipIdentity) -> OwnedObjectDefinition {
        self.inner
            .catalog
            .exact_ownership(identity)
            .expect("resolved foreign object has an ownership definition")
            .clone()
    }
    fn change_legacy_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) -> Result<(), AnalysisError> {
        match identity.kind() {
            ObjectKind::EVENT_TRIGGER => self.change_event_trigger_owner(identity, owner),
            ObjectKind::TABLE => self.change_table_owner(identity, owner),
            ObjectKind::SEQUENCE => self.change_sequence_owner(identity, owner)?,
            ObjectKind::MATERIALIZED_VIEW | ObjectKind::VIEW => {
                self.change_view_owner(identity, owner)?
            }
            ObjectKind::DOMAIN | ObjectKind::TYPE => self.change_type_owner(identity, owner),
            ObjectKind::SCHEMA => self.change_schema_owner(identity, owner),
            ObjectKind::FUNCTION | ObjectKind::PROCEDURE => {
                self.change_routine_owner(identity, owner)
            }
            _ => self.retain_owner_override(identity, owner),
        }
        Ok(())
    }
    fn change_event_trigger_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        let name = identity.name().name().as_str();
        if let Some(mut definition) = self.event_trigger(name).cloned() {
            definition.change_owner(owner);
            self.inner
                .catalog
                .event_triggers
                .insert(name.to_owned(), Some(definition));
        } else {
            self.retain_owner_override(identity, owner);
        }
    }

    fn change_table_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        let name = identity.name();
        if let Some(mut definition) = self.get_table_impl(name).cloned() {
            definition.change_owner(owner);
            self.inner.catalog.store_table(name, &definition);
            self.change_dependent_sequence_owners(&TableName::from(name.clone()), owner);
        }
    }

    fn change_sequence_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) -> Result<(), AnalysisError> {
        let name = identity.name();
        let Some(definition) = self.get_sequence_impl(name).cloned() else {
            return Ok(());
        };
        let alteration =
            AlterSequence::change_owner(&definition, owner, self.get_source_path_with_span());
        self.store_altered_sequence(name, definition, &alteration)
    }

    fn change_view_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) -> Result<(), AnalysisError> {
        let name = identity.name();
        if let Some(mut definition) = self.get_view_impl(name).cloned() {
            definition.change_owner(owner);
            self.inner.catalog.store_view(name, &definition)?;
            self.change_dependent_sequence_owners(&TableName::from(name.clone()), owner);
        }
        Ok(())
    }

    fn change_type_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        let name = identity.name();
        let Some(mut definition) = self.get_type_impl(name).cloned() else {
            self.retain_owner_override(identity, owner);
            return;
        };
        let owner_stored = definition.change_owner(owner);
        let source = self.get_source_path_with_span();
        definition.extend_applied_alter_locations(source.map_or(&[], std::slice::from_ref));
        self.inner.catalog.store_type_definition(name, definition);
        if !owner_stored {
            self.retain_owner_override(identity, owner);
        }
    }
}

#[cfg(test)]
mod test_ownership_preserves_shared_type_identity_and_serialization {
    use crate::{
        context::TypeInfoRead,
        names::FullName,
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
    };

    #[rstest::rstest]
    #[case::domain("CREATE DOMAIN public.d AS integer", "DOMAIN", "d")]
    #[case::composite("CREATE TYPE public.d AS (id integer)", "TYPE", "d")]
    #[case::enum_type("CREATE TYPE public.d AS ENUM ('x')", "TYPE", "d")]
    fn ownership_preserves_shared_type_identity_and_serialization(
        #[case] create: &str,
        #[case] kind: &str,
        #[case] name: &str,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(ownership_context(), create)?.into_context();
        let name = FullName::with_schema("public", name);
        let previous = context.get_type_impl(&name).unwrap().clone();
        let serialized = ::serde_json::to_value(&previous)?;
        let result =
            apply_ownership_sql(context, &format!("ALTER {kind} public.d OWNER TO alice"))?;
        let changed = result.context().get_type_impl(&name).unwrap();
        assert_eq!(changed.applied_alter_locations().len(), 1);
        assert!(changed.owner().is_some());
        assert_eq!(changed, &previous);
        assert_eq!(::serde_json::to_value(changed)?, serialized);
        Ok(())
    }
}

impl SchemaFileContext {
    fn change_schema_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        let name = identity.name();
        if let Some(mut definition) = self.schema_definition(name.name().as_str()).cloned() {
            definition.change_owner(owner);
            self.inner
                .catalog
                .schemas
                .insert(name.name().as_str(), Some(definition));
        } else {
            self.retain_owner_override(identity, owner);
        }
    }

    fn change_routine_owner(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        let name = identity.name();
        if let Some(mut definition) =
            self.exact_routine_definition(&OwnershipIdentity::Legacy(identity.clone()))
        {
            definition.change_owner(owner);
            self.inner.catalog.functions.insert(name, &definition);
        } else {
            self.retain_owner_override(identity, owner);
        }
    }
}

#[cfg(test)]
mod test_exact_overload_changes_survive_freezing_without_changing_base_or_siblings {
    use crate::{
        ast::ObjectKind,
        context::{BaseParseContext, OwnershipInfoRead, ParseContext},
        names::FullName,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };

    #[test]
    fn exact_overload_changes_survive_freezing_without_changing_base_or_siblings()
    -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE FUNCTION public.f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let base = context.freeze();
        let next = schema_layer(std::path::Path::new("next.sql"), &base);
        let result = apply_ownership_sql(next, "ALTER FUNCTION public.f(integer) OWNER TO alice")?;
        let name = FullName::with_schema("public", "f");
        let definitions = result
            .context()
            .ownership_definitions(ObjectKind::from(20), &name);
        assert_eq!(definitions.len(), 2);
        assert_eq!(
            crate::test_helpers::ownership::known_owner_count(&definitions),
            1
        );
        assert_eq!(
            crate::test_helpers::ownership::known_owner_count(
                &base.ownership_definitions(ObjectKind::from(20), &name)
            ),
            0
        );
        assert_eq!(
            result.context().get_function_by_name(&name).unwrap().len(),
            2
        );
        let frozen = result.into_context().freeze();
        assert_eq!(
            frozen.ownership_definitions(ObjectKind::from(20), &name),
            definitions
        );
        Ok(())
    }

    #[test]
    fn quoted_function_names_cannot_collide_with_schema_separators() -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION public.\"a.b\"() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        )?
        .into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE FUNCTION \"public.a\".b() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        )?
        .into_context();
        let result = apply_ownership_sql(context, "ALTER FUNCTION public.\"a.b\"() OWNER TO bob")?;
        let changed = result
            .context()
            .routine_definitions(&FullName::with_schema("public", "a.b"));
        let untouched = result
            .context()
            .routine_definitions(&FullName::with_schema("public.a", "b"));
        assert_eq!(changed.len(), 1);
        assert!(changed[0].owner().is_some());
        assert_eq!(untouched.len(), 1);
        assert!(untouched[0].owner().is_none());
        Ok(())
    }
}

impl SchemaFileContext {
    fn retain_owner_override(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        owner: &OwnerSpecification,
    ) {
        self.inner
            .catalog
            .ownership
            .insert(&OwnedObjectDefinition::new(
                &OwnershipIdentity::Legacy(identity.clone()),
                Some(owner),
            ));
    }
}

impl SchemaFileContext {
    pub(super) fn apply_object_privileges(mut self, change: &ObjectPrivilegeChange) -> Self {
        if !change.is_applicable() {
            return self;
        }
        let declaration = change.declaration();
        for &oid in change.large_object_targets() {
            let catalog = &mut *self.inner.catalog;
            let declarations =
                catalog
                    .large_objects
                    .entry(oid)
                    .or_insert_with(|| LargeObjectDeclarations {
                        privileges: catalog
                            .base
                            .large_object_privilege_declarations(oid)
                            .to_vec(),
                    });
            declarations.privileges.push(declaration.clone());
        }
        for identity in change.targets() {
            match identity {
                OwnershipIdentity::Legacy(key) => self.append_legacy_privilege(key, declaration),
                OwnershipIdentity::ForeignDataWrapper(_) | OwnershipIdentity::ForeignServer(_) => {
                    self.append_foreign_privilege(identity, declaration)
                }
            }
        }
        self
    }
    fn append_foreign_privilege(
        &mut self,
        identity: &OwnershipIdentity,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        let mut definition = self.foreign_definition(identity);
        definition.append_privilege(declaration);
        self.inner.catalog.ownership.insert(&definition);
    }
    fn append_legacy_privilege(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        let name = identity.name();
        match identity.kind() {
            ObjectKind::TABLE => self.append_table_privilege(name, declaration),
            ObjectKind::VIEW | ObjectKind::MATERIALIZED_VIEW => {
                self.append_view_privilege(name, declaration)
            }
            ObjectKind::SEQUENCE => self.append_sequence_privilege(name, declaration),
            ObjectKind::FUNCTION | ObjectKind::PROCEDURE => {
                self.append_routine_privilege(identity, declaration)
            }
            ObjectKind::DOMAIN | ObjectKind::TYPE => self.append_type_privilege(name, declaration),
            ObjectKind::SCHEMA => self.append_schema_privilege(name, declaration),
            _ => self.append_registered_object_privilege(identity, declaration),
        }
    }

    fn append_table_privilege(
        &mut self,
        name: &FullName,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        if let Some(mut definition) = self.get_table_impl(name).cloned() {
            definition.append_privilege(declaration);
            self.inner.catalog.store_table(name, &definition);
        }
    }

    fn append_view_privilege(&mut self, name: &FullName, declaration: &ObjectPrivilegeDeclaration) {
        if let Some(mut definition) = self.get_view_impl(name).cloned() {
            definition.append_privilege(declaration);
            self.inner.catalog.insert_view(name, &definition);
        }
    }

    fn append_sequence_privilege(
        &mut self,
        name: &FullName,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        if let Some(mut definition) = self.get_sequence_impl(name).cloned() {
            definition.append_privilege(declaration);
            self.inner.catalog.store_sequence(name, &definition);
        }
    }

    fn append_routine_privilege(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        let name = identity.name();
        if let Some(mut definition) =
            self.exact_routine_definition(&OwnershipIdentity::Legacy(identity.clone()))
        {
            definition.append_privilege(declaration);
            self.inner.catalog.functions.insert(name, &definition);
        }
    }

    fn append_type_privilege(&mut self, name: &FullName, declaration: &ObjectPrivilegeDeclaration) {
        if let Some(mut definition) = self.get_type_impl(name).cloned() {
            if definition.append_privilege(declaration) {
                self.inner.catalog.store_type_definition(name, definition);
            } else if matches!(definition, TypeDefinition::TableRef(..))
                && let Some(mut table) = self.get_table_impl(name).cloned()
            {
                table.append_row_type_privilege(declaration);
                self.inner.catalog.store_table(name, &table);
            }
        }
    }

    fn append_schema_privilege(
        &mut self,
        name: &FullName,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        if let Some(mut definition) = self.schema_definition(name.name().as_str()).cloned() {
            definition.append_privilege(declaration);
            self.inner
                .catalog
                .schemas
                .insert(name.name().as_str(), Some(definition));
        }
    }

    fn append_registered_object_privilege(
        &mut self,
        identity: &OwnershipIdentityLegacy,
        declaration: &ObjectPrivilegeDeclaration,
    ) {
        let key = OwnershipIdentity::Legacy(identity.clone());
        if let Some(mut definition) = self.inner.catalog.exact_ownership(&key).cloned() {
            definition.append_privilege(declaration);
            self.inner.catalog.ownership.insert(&definition);
        }
    }
}

#[cfg(test)]
mod test_privilege_catalog_layers {
    use std::path::Path;

    use crate::{
        ast::StatementNode,
        context::{OwnershipInfoRead, ParseContext, TableInfoRead},
        names::FullName,
        sem::{ObjectPrivilegeChange, PrivilegeOperation, SemAst},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context, ownership_statement},
            schema_layer,
        },
    };

    #[test]
    fn retains_large_object_declarations_by_oid_across_layers() -> testresult::TestResult {
        let granted = apply_ownership_sql(
            ownership_context(),
            "GRANT SELECT ON LARGE OBJECT 4294967295, 7, -1, 0xffffffff, 037777777777 TO alice WITH GRANT OPTION",
        )?;
        let SemAst::ObjectPrivileges(change) = granted.ast() else {
            panic!("expected large-object privileges");
        };
        assert!(change.is_applicable());
        assert_eq!(change.large_object_targets(), &[u32::MAX, 7]);
        let parent = granted.into_context().freeze();

        let child = schema_layer(Path::new("large_objects.sql"), &parent);
        let child = apply_ownership_sql(
            child,
            "REVOKE GRANT OPTION FOR SELECT ON LARGE OBJECT 4294967295 FROM alice CASCADE",
        )?
        .into_context();
        let frozen = child.freeze();
        let original = parent.large_object_privilege_declarations(u32::MAX);
        let history = frozen.large_object_privilege_declarations(u32::MAX);
        assert_eq!(original.len(), 1);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0], original[0]);
        assert_eq!(*history[0].operation(), PrivilegeOperation::Grant(true));
        assert_eq!(
            *history[1].operation(),
            PrivilegeOperation::Revoke(true, true)
        );
        assert_eq!(frozen.large_object_privilege_declarations(7), original);
        Ok(())
    }

    #[test]
    fn rejected_large_object_statement_never_updates_any_target() -> testresult::TestResult {
        let mut context = apply_ownership_sql(
            ownership_context(),
            "GRANT SELECT ON LARGE OBJECT 7 TO alice",
        )?
        .into_context();
        let syntax =
            ownership_statement("REVOKE SELECT ON LARGE OBJECT 7, 8, 4294967296 FROM alice")?;
        let StatementNode::ObjectPrivileges(privileges) = syntax else {
            panic!("expected large-object privileges");
        };
        context.begin_parameter_type_analysis();
        let change = ObjectPrivilegeChange::analyze(&privileges, &mut context)?;
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        assert!(context.problems().is_empty());
        assert_eq!(change.large_object_targets(), &[7, 8]);
        assert!(!change.is_applicable());
        let context = context.apply_object_privileges(&change);
        assert_eq!(context.large_object_privilege_declarations(7).len(), 1);
        assert!(context.large_object_privilege_declarations(8).is_empty());
        Ok(())
    }

    #[test]
    fn appends_revocations_without_mutating_ancestors_or_applying_rejected_statements()
    -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TABLE public.t (id integer)")?
                .into_context();
        let context = apply_ownership_sql(context, "GRANT SELECT (id) ON public.t TO alice")?
            .into_context()
            .freeze();
        let child = schema_layer(Path::new("privileges.sql"), &context);
        let child = apply_ownership_sql(child, "REVOKE SELECT ON public.t FROM alice CASCADE")?
            .into_context();
        let rejected =
            apply_ownership_sql(child, "GRANT SELECT ON public.t, public.missing TO alice")?;
        assert_eq!(rejected.context().problems().len(), 1);
        let name = FullName::with_schema("public", "t");
        let SemAst::ObjectPrivileges(change) = rejected.ast() else {
            panic!("rejected privileges must retain a semantic statement");
        };
        assert!(!change.is_applicable());
        assert_eq!(
            change.targets()[0]
                .legacy_name()
                .expect("name-based identity"),
            &name
        );
        assert_eq!(change.declaration().privileges()[0].name(), "select");
        assert!(matches!(
            change.problems(),
            [::sql_fun_core::analysis_problem::PrivilegeProblem::MissingRelation(_)]
        ));
        let original = context
            .get_table_impl(&name)
            .unwrap()
            .privilege_declarations();
        let frozen = rejected.into_context().freeze();
        let history = frozen
            .get_table_impl(&name)
            .unwrap()
            .privilege_declarations();
        assert_eq!(history.len(), 2);
        assert_eq!(original.len(), 1);
        assert_eq!(history[0], original[0]);
        assert_eq!(
            *history[1].operation(),
            PrivilegeOperation::Revoke(false, true)
        );
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn apply_role_membership(mut self, declaration: &RoleMembershipDeclaration) -> Self {
        if !declaration.is_applicable() {
            return self;
        }
        for name in declaration.roles() {
            if let Some(mut role) = self.role_by_name(name).cloned() {
                role.append_membership(declaration);
                if self.registered_role_by_name(name).is_some() {
                    self.inner.catalog.ownership.insert_role(&role);
                } else {
                    self.inner.catalog.configured_roles.insert(role);
                }
            }
        }
        self
    }
}

#[cfg(test)]
mod test_privilege_definitions_across_layers {
    use std::path::Path;

    use crate::{
        context::{ParseContext, RoleInfoRead, TypeInfoRead},
        names::FullName,
        sem::SemAst,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };

    #[test]
    fn rejected_membership_retains_roles_and_leaves_history_empty() -> testresult::TestResult {
        let result = apply_ownership_sql(ownership_context(), "GRANT alice TO bob, missing")?;
        let SemAst::RoleMembership(declaration) = result.ast() else {
            panic!("rejected membership must retain a semantic statement");
        };
        assert!(!declaration.is_applicable());
        assert_eq!(declaration.roles(), ["alice"]);
        assert_eq!(declaration.members().len(), 2);
        assert!(
            matches!(declaration.problems(), [::sql_fun_core::analysis_problem::PrivilegeProblem::MissingRole(name)] if name == "missing")
        );
        assert!(
            result
                .context()
                .role_by_name("alice")
                .unwrap()
                .membership_declarations()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn retains_role_membership_and_builtin_type_facts_in_child_layers() -> testresult::TestResult {
        let base = ownership_context().freeze();
        let name = FullName::with_schema("pg_catalog", "int4");
        let child = schema_layer(Path::new("privileges.sql"), &base);
        let child = apply_ownership_sql(child, "GRANT USAGE ON TYPE pg_catalog.int4 TO PUBLIC")?
            .into_context();
        let child = apply_ownership_sql(child, "GRANT alice TO bob WITH ADMIN OPTION")?
            .into_context()
            .freeze();
        let previous = base.get_type_impl(&name).unwrap();
        let updated = child.get_type_impl(&name).unwrap();
        assert_eq!(previous, updated);
        assert_eq!(updated.privilege_declarations().len(), 1);
        assert!(previous.privilege_declarations().is_empty());
        assert!(
            base.role_by_name("alice")
                .unwrap()
                .membership_declarations()
                .is_empty()
        );
        assert_eq!(
            child
                .role_by_name("alice")
                .unwrap()
                .membership_declarations()
                .len(),
            1
        );
        Ok(())
    }
}
