#[cfg(test)]
use crate::context::EventTriggerCatalog;
use crate::context::{DeletedCatalogBinding, EventTriggerBinding, FrozenCatalogAccess};
use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    catalog_objects::{EventTrigger, EventTriggerId},
    context::{
        ExtensionInfoRead, OwnershipInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, EventTriggerAction, EventTriggerChange, EventTriggerDefinition,
        ExtensionMembershipChange, OwnershipIdentity,
    },
};

impl crate::context::EventTriggerInfoRead for SchemaCatalog {
    #[cfg(test)]
    fn test_event_triggers(&self, _access: FrozenCatalogAccess) -> Option<&EventTriggerCatalog> {
        Some(&self.event_triggers)
    }

    fn frozen_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<&EventTriggerBinding> {
        self.event_triggers.frozen_event_trigger_binding(key)
    }

    fn frozen_deleted_event_trigger_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, EventTriggerBinding>> {
        self.event_triggers
            .frozen_deleted_event_trigger_binding(key)
    }

    fn frozen_event_trigger_key(
        &self,
        _access: FrozenCatalogAccess,
        id: EventTriggerId,
    ) -> Option<&String> {
        self.event_triggers.frozen_event_trigger_key(id)
    }

    fn event_trigger(&self, name: &str) -> Option<&EventTrigger> {
        self.event_triggers.get(name)
    }
    fn event_trigger_id(&self, name: &str) -> Option<EventTriggerId> {
        self.event_triggers.id(name)
    }
    fn event_trigger_by_id(&self, id: EventTriggerId) -> Option<(&str, &EventTrigger)> {
        self.event_triggers.by_id(id)
    }
}

impl crate::context::EventTriggerInfoWrite for SchemaFileContext {
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition) {
        let trigger = EventTrigger::from_definition(definition, self);
        let name = definition.name();
        let id = self.inner.catalog.event_triggers.register(name, &trigger);
        self.register_callback(id, &trigger);
        self.record_named_extension_member(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name(name),
        );
    }
    fn apply_event_trigger_change(
        &mut self,
        change: &EventTriggerChange,
    ) -> Result<(), AnalysisError> {
        let old = change.name();
        let id = self
            .inner
            .catalog
            .event_triggers
            .id(old)
            .expect("resolved event trigger");
        self.inner.catalog.event_triggers.apply_change(change)?;
        let EventTriggerAction::Rename(name) = change.action() else {
            return Ok(());
        };
        // Routine dependency keys are still name-based (#1721). Preserve the
        // existing callback refresh until routine identities are migrated.
        self.clear_dependencies(&DependencyIdentity::EventTrigger(id));
        let trigger = self
            .inner
            .catalog
            .event_triggers
            .get(name)
            .expect("renamed event trigger")
            .clone();
        self.register_callback(id, &trigger);
        let new = FullName::from_local_name(name);
        self.inner.catalog.rename_extension_member(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name(old),
            &new,
        );
        let member = OwnershipIdentity::named(ObjectKind::EVENT_TRIGGER, &new);
        if let Some(extension) = self.recorded_extension_membership(&member) {
            let mut change = ExtensionMembershipChange::created(
                extension,
                &member,
                self.inner.catalog.source.as_ref(),
            );
            if let Some(id) = self.extension_membership_id(&member) {
                change.bind_extension(id);
            }
            self.update_extension_dependencies(&change);
        }
        Ok(())
    }
    fn remove_event_trigger(&mut self, change: &EventTriggerChange) -> Result<(), AnalysisError> {
        if let Some(plan) = change.removals() {
            plan.apply(self, change.removal_source())?;
        }
        Ok(())
    }
}

pub(crate) fn event_trigger_removal(id: EventTriggerId) -> DependencyRegistration {
    DependentEventTrigger::registration(id, DependencyKind::Normal)
}

impl SchemaFileContext {
    fn register_callback(&mut self, id: EventTriggerId, definition: &EventTrigger) {
        let routine = self
            .routine_identity_by_id(definition.function())
            .expect("resolved event trigger routine");
        self.register_dependency(
            DependencyIdentity::Routine(Arc::new(routine)),
            event_trigger_removal(id),
        );
    }
}

#[derive(Debug)]
pub(super) struct DependentEventTrigger(EventTriggerId);

impl DependentEventTrigger {
    pub(super) fn registration(id: EventTriggerId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::EventTrigger(id),
            kind,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for DependentEventTrigger {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, _)) = context.inner.catalog.event_triggers.by_id(self.0) else {
            return Ok(());
        };
        let name = name.to_owned();
        let member =
            OwnershipIdentity::named(ObjectKind::EVENT_TRIGGER, &FullName::from_local_name(&name));
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .event_triggers
            .remove(&name, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_event_trigger_removal {
    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{
            EventTriggerInfoRead, ExtensionInfoRead, MutSourcePathWithSpan, OwnershipInfoRead,
            ParseContext, RoleInfoWrite,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        sem::{
            DropDependencyBehavior, EventTriggerEvent, OwnershipIdentity, SemAst,
            SourcePathWithSpan,
        },
        test_helpers,
        test_helpers::{apply, apply_ownership_sql, schema_creation_child as child},
    };

    #[test]
    fn renamed_trigger_keeps_callback_dependency_after_name_reuse() -> testresult::TestResult {
        let (builtin, _) = test_helpers::event_trigger_catalog("18");
        let parent = apply(child(builtin.freeze()),
            "CREATE FUNCTION public.actual() RETURNS pg_catalog.event_trigger LANGUAGE sql AS 'SELECT NULL';
             CREATE EVENT TRIGGER original ON sql_drop EXECUTE FUNCTION public.actual();")?.freeze();
        let id = parent.event_trigger_id("original").unwrap();
        let moved = apply(
            child(parent.clone()),
            "ALTER EVENT TRIGGER original RENAME TO renamed;
             CREATE EVENT TRIGGER original ON sql_drop EXECUTE FUNCTION public.callback();",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(moved.event_trigger_id("renamed"), Some(id));
        assert_ne!(moved.event_trigger_id("original"), Some(id));
        let removed = apply(moved, "DROP FUNCTION public.actual() CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.event_trigger("renamed").is_none());
        assert!(removed.event_trigger("original").is_some());
        assert_eq!(parent.event_trigger_id("original"), Some(id));
        Ok(())
    }

    #[test]
    fn owning_script_can_drop_its_member_with_default_restrict() -> testresult::TestResult {
        let (builtin, callback) = test_helpers::event_trigger_catalog("18");
        let mut script = apply(child(builtin.freeze()), "CREATE EXTENSION ext")?;
        script.enter_extension_script("ext", None);
        let script = apply(
            script,
            "CREATE EVENT TRIGGER audit ON sql_drop EXECUTE FUNCTION public.callback()",
        )?;
        let member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("audit"),
        );
        assert_eq!(script.extension_membership(&member), Some("ext"));
        let result = apply_ownership_sql(script, "DROP EVENT TRIGGER audit")?;
        let SemAst::EventTriggerChange(change) = result.ast() else {
            panic!("expected event trigger change")
        };
        assert_eq!(change.behavior(), Some(DropDependencyBehavior::restrict()));
        assert!(change.removals().is_some());
        let after = result.context();
        assert!(after.problems().is_empty(), "{:?}", after.problems());
        assert!(after.event_trigger("audit").is_none());
        assert!(after.extension_membership(&member).is_none());
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback));
        assert!(after.direct_dependents(&routine).is_empty());
        assert!(
            after
                .direct_dependents(&test_helpers::extension_identity(after, "ext"))
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn inherited_event_trigger_changes_preserve_binding_and_isolate_snapshots()
    -> testresult::TestResult {
        use crate::sem::{EventTriggerMode, Role};
        let (mut builtin, callback) = test_helpers::event_trigger_catalog("18");
        builtin.insert_role(&Role::from("alice"));
        let parent = apply(
            child(builtin.freeze()),
            "
            CREATE EXTENSION ext;
            CREATE EVENT TRIGGER audit ON sql_drop EXECUTE FUNCTION public.callback();
            ALTER EXTENSION ext ADD EVENT TRIGGER audit;
            ALTER EVENT TRIGGER audit OWNER TO alice;
        ",
        )?
        .freeze();
        let initial = parent.event_trigger("audit").unwrap();
        assert_eq!(initial.mode(), EventTriggerMode::Origin);
        assert_eq!(initial.owner().unwrap().name(), Some("alice"));
        let mut layer = child(parent.clone());
        for (command, mode) in [
            ("DISABLE", EventTriggerMode::Disabled),
            ("ENABLE REPLICA", EventTriggerMode::Replica),
            ("ENABLE", EventTriggerMode::Origin),
            ("ENABLE ALWAYS", EventTriggerMode::Always),
        ] {
            layer = apply(layer, &format!("ALTER EVENT TRIGGER audit {command}"))?;
            let current = layer.event_trigger("audit").unwrap();
            assert_eq!(current.mode(), mode);
            assert_eq!(current.owner(), initial.owner());
        }
        let renamed = apply(
            layer,
            r#"
            ALTER EVENT TRIGGER audit OWNER TO CURRENT_USER;
            ALTER EVENT TRIGGER audit RENAME TO "New";
            CREATE EVENT TRIGGER audit ON sql_drop EXECUTE FUNCTION public.callback();
        "#,
        )?;
        assert!(renamed.problems().is_empty(), "{:?}", renamed.problems());
        let snapshot = renamed.freeze();
        let current = snapshot.event_trigger("New").unwrap();
        assert_eq!(
            snapshot.routine_identity_by_id(current.function()),
            Some(callback.clone())
        );
        assert_eq!(current.mode(), EventTriggerMode::Always);
        assert!(current.owner().unwrap().is_session_dependent());
        let id = parent.event_triggers().unwrap().binding_id("audit");
        assert_eq!(snapshot.event_triggers().unwrap().binding_id("New"), id);
        // The retained binding follows the selected routine when its name changes.
        let routine_renamed = apply(
            child(snapshot.clone()),
            r#"CREATE FUNCTION public.actual() RETURNS pg_catalog.event_trigger LANGUAGE sql AS 'SELECT NULL';
               CREATE EVENT TRIGGER actual_trigger ON sql_drop EXECUTE FUNCTION public.actual();
               ALTER FUNCTION public.actual() RENAME TO moved;
               ALTER EVENT TRIGGER actual_trigger RENAME TO moved_trigger;"#,
        )?;
        assert!(
            routine_renamed.problems().is_empty(),
            "{:?}",
            routine_renamed.problems()
        );
        let moved = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &FullName::with_schema("public", "moved"),
            &[],
        );
        let trigger = routine_renamed.event_trigger("moved_trigger").unwrap();
        assert_eq!(
            routine_renamed.routine_identity_by_id(trigger.function()),
            Some(moved.clone())
        );
        assert!(
            routine_renamed
                .dependency_targets(&DependencyIdentity::EventTrigger(
                    routine_renamed.event_trigger_id("moved_trigger").unwrap()
                ))
                .contains(&DependencyIdentity::Routine(std::sync::Arc::new(moved)))
        );
        assert_eq!(
            snapshot.routine_identity_by_id(current.function()),
            Some(callback.clone())
        );
        let rejected = apply(
            child(snapshot.clone()),
            r#"ALTER EVENT TRIGGER "New" OWNER TO unknown_role"#,
        )?;
        assert_eq!(rejected.catalog().event_triggers.binding_id("New"), id);
        assert_eq!(rejected.event_trigger("New"), Some(current));
        let rejected = apply(rejected, r#"ALTER EVENT TRIGGER "New" RENAME TO audit"#)?;
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback));
        let result =
            apply_ownership_sql(rejected, r#"DROP EVENT TRIGGER IF EXISTS "New" CASCADE"#)?;
        let SemAst::EventTriggerChange(change) = result.ast() else {
            panic!("expected event trigger change")
        };
        assert_eq!(change.behavior(), Some(DropDependencyBehavior::cascade()));
        assert!(change.removals().is_none());
        assert!(change.target_resolved());
        assert!(!change.is_applicable());
        assert!(change.problem().is_some());
        let mut rejected = result.into_context();
        assert_eq!(rejected.problems().len(), 3, "{:?}", rejected.problems());
        assert_eq!(rejected.event_trigger("New"), Some(current));
        let drop_sql = "DROP EXTENSION ext";
        let source =
            SourcePathWithSpan::new("drop-extension.sql", &StringSpan::new(31, drop_sql.len()));
        rejected.set_source_path_with_span(&source);
        let removed = child(apply(rejected, drop_sql)?.freeze());
        assert!(removed.event_trigger("New").is_none());
        assert!(removed.event_trigger("audit").unwrap().owner().is_none());
        let detached = apply(
            child(snapshot.clone()),
            r#"
            ALTER EXTENSION ext DROP EVENT TRIGGER "New";
            DROP EVENT TRIGGER "New" RESTRICT;
            DROP EVENT TRIGGER IF EXISTS "New";
        "#,
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert!(detached.event_trigger("New").is_none());
        removed
            .catalog()
            .event_triggers
            .assert_removed_at("New", id, &source);
        assert_eq!(detached.direct_dependents(&routine).len(), 1);
        assert_eq!(removed.direct_dependents(&routine).len(), 1);
        assert_eq!(parent.event_trigger("audit"), Some(initial));
        assert!(parent.event_trigger("New").is_none());
        Ok(())
    }

    #[test]
    fn rejected_rename_preserves_both_bindings_and_edges() -> testresult::TestResult {
        let (builtin, callback) = test_helpers::event_trigger_catalog("18");
        let snapshot = apply(
            child(builtin.freeze()),
            "CREATE EXTENSION ext;
             CREATE EVENT TRIGGER original ON sql_drop EXECUTE FUNCTION public.callback();
             ALTER EXTENSION ext ADD EVENT TRIGGER original;
             CREATE EVENT TRIGGER audit ON ddl_command_end EXECUTE FUNCTION public.callback();",
        )?
        .freeze();
        let rejected = apply(
            child(snapshot.clone()),
            "ALTER EVENT TRIGGER original RENAME TO audit",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        for key in ["original", "audit"] {
            let name = FullName::from_local_name(key);
            let kind = ObjectKind::EVENT_TRIGGER;
            let member = OwnershipIdentity::named(kind, &name);
            let trigger = DependencyIdentity::EventTrigger(snapshot.event_trigger_id(key).unwrap());
            assert_eq!(
                rejected.catalog().event_triggers.binding_id(key),
                snapshot.event_triggers().unwrap().binding_id(key)
            );
            assert_eq!(rejected.event_trigger(key), snapshot.event_trigger(key));
            assert_eq!(
                rejected.ownership_definitions(kind, &name),
                snapshot.ownership_definitions(kind, &name)
            );
            assert_eq!(
                rejected.extension_membership(&member),
                snapshot.extension_membership(&member)
            );
            assert_eq!(
                rejected.direct_dependencies(&trigger),
                snapshot.direct_dependencies(&trigger)
            );
        }
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback));
        let extension = test_helpers::extension_identity(&snapshot, "ext");
        for source in [&routine, &extension] {
            assert_eq!(
                rejected.direct_dependents(source),
                snapshot.direct_dependents(source)
            );
        }
        Ok(())
    }

    #[test]
    fn inherited_trigger_cascades_through_extension_and_detachment_preserves_its_routine_edge()
    -> testresult::TestResult {
        let (mut builtin, callback) = test_helpers::event_trigger_catalog("18");
        test_helpers::register_nextval(&mut builtin);

        let mut script = apply(child(builtin.freeze()), "
            CREATE EXTENSION ext;
            CREATE TABLE public.items (id serial);
            ALTER EXTENSION ext ADD SEQUENCE public.items_id_seq;
            CREATE EVENT TRIGGER \"Explicit Trigger\" ON ddl_command_end WHEN TAG IN ('cReAtE tAbLe', 'CREATE TABLE') EXECUTE FUNCTION public.callback();
            ALTER EXTENSION ext ADD EVENT TRIGGER \"Explicit Trigger\";
        ")?;
        script.enter_extension_script("ext", None);
        let script = apply(
            script,
            "
            CREATE EVENT TRIGGER installed_trigger ON sql_drop EXECUTE FUNCTION public.callback();
        ",
        )?;
        assert!(script.problems().is_empty(), "{:?}", script.problems());
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback.clone()));
        let owner = test_helpers::extension_identity(&script, "ext");
        let rejected_member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("rejected_trigger"),
        );
        let installed_definition = script.event_trigger("installed_trigger").unwrap().clone();
        let function_edges = script.direct_dependents(&routine);
        let extension_edges = script.direct_dependents(&owner);

        let parent = apply(script, "
            CREATE EVENT TRIGGER rejected_trigger ON table_rewrite WHEN TAG IN ('CREATE TABLE') EXECUTE FUNCTION public.callback();
        ")?;
        assert_eq!(parent.problems().len(), 1, "{:?}", parent.problems());
        assert!(parent.event_trigger("rejected_trigger").is_none());
        assert!(
            parent
                .extension_membership_history(&rejected_member)
                .is_empty()
        );
        assert!(parent.event_trigger_id("rejected_trigger").is_none());
        assert_eq!(
            parent.event_trigger("installed_trigger"),
            Some(&installed_definition)
        );
        assert_eq!(parent.direct_dependents(&routine), function_edges);
        assert_eq!(parent.direct_dependents(&owner), extension_edges);
        let parent = parent.freeze();
        let definition = parent.event_trigger("Explicit Trigger").unwrap().clone();
        assert_eq!(definition.event(), EventTriggerEvent::DdlCommandEnd);
        assert_eq!(definition.tags().unwrap(), ["cReAtE tAbLe", "CREATE TABLE"]);
        assert_eq!(
            parent.routine_identity_by_id(definition.function()),
            Some(callback.clone())
        );
        let trigger =
            DependencyIdentity::EventTrigger(parent.event_trigger_id("Explicit Trigger").unwrap());
        let member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("Explicit Trigger"),
        );
        let installed = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("installed_trigger"),
        );
        assert_eq!(parent.extension_membership(&installed), Some("ext"));
        assert!(parent.dependency_targets(&trigger).contains(&routine));
        assert!(parent.dependency_targets(&trigger).contains(&owner));
        assert_eq!(parent.direct_dependents(&routine).len(), 2);

        let rejected = apply(
            child(parent.clone()),
            r#"
            CREATE EXTENSION other;
            ALTER EXTENSION ext ADD EVENT TRIGGER "Explicit Trigger";
            ALTER EXTENSION other DROP EVENT TRIGGER "Explicit Trigger";
        "#,
        )?;
        assert_eq!(rejected.problems().len(), 2, "{:?}", rejected.problems());
        assert_eq!(rejected.extension_membership(&member), Some("ext"));
        assert_eq!(
            rejected.dependency_targets(&trigger),
            parent.dependency_targets(&trigger)
        );

        let direct = apply(
            child(parent.clone()),
            "ALTER EXTENSION ext DROP SEQUENCE public.items_id_seq; DROP EXTENSION ext;",
        )?;
        assert!(direct.problems().is_empty(), "{:?}", direct.problems());
        assert!(direct.event_trigger("Explicit Trigger").is_none());
        assert!(direct.event_trigger("installed_trigger").is_none());
        assert!(direct.direct_dependents(&routine).is_empty());

        let cascade = apply(child(parent.clone()), "DROP TABLE public.items CASCADE")?;
        assert!(cascade.problems().is_empty(), "{:?}", cascade.problems());
        assert!(cascade.event_trigger("Explicit Trigger").is_none());
        assert!(cascade.event_trigger("installed_trigger").is_none());
        assert_eq!(cascade.extension_membership(&member), None);
        assert!(cascade.dependency_targets(&trigger).is_empty());
        assert!(cascade.direct_dependents(&routine).is_empty());
        assert_eq!(parent.extension_membership(&member), Some("ext"));
        assert_eq!(parent.event_trigger("Explicit Trigger"), Some(&definition));

        let detached = apply(
            child(parent.clone()),
            "ALTER EXTENSION ext DROP EVENT TRIGGER \"Explicit Trigger\"; ALTER EXTENSION ext DROP SEQUENCE public.items_id_seq; DROP EXTENSION ext;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(
            detached.event_trigger("Explicit Trigger"),
            Some(&definition)
        );
        assert_eq!(
            detached.dependency_targets(&trigger),
            std::slice::from_ref(&routine)
        );
        assert_eq!(detached.extension_membership(&member), None);
        assert_eq!(parent.extension_membership(&member), Some("ext"));
        assert_eq!(parent.event_trigger("Explicit Trigger"), Some(&definition));
        assert!(detached.event_trigger("installed_trigger").is_none());

        let recreated = apply(
            child(cascade.freeze()),
            "CREATE EVENT TRIGGER \"Explicit Trigger\" ON sql_drop EXECUTE FUNCTION public.callback()",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert_eq!(recreated.extension_membership(&member), None);
        let replacement = DependencyIdentity::EventTrigger(
            recreated.event_trigger_id("Explicit Trigger").unwrap(),
        );
        assert_ne!(replacement, trigger);
        assert!(recreated.dependency_targets(&trigger).is_empty());
        assert_eq!(
            recreated.dependency_targets(&replacement),
            std::slice::from_ref(&routine)
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case("15", "login", "")]
    #[case("16", "login", "")]
    #[case("15", "ddl_command_end", "WHEN TAG IN ('REINDEX')")]
    #[case("16", "sql_drop", "WHEN TAG IN ('LOGIN')")]
    fn rejected_version_specific_declaration_leaves_catalog_unchanged(
        #[case] version: &str,
        #[case] event: &str,
        #[case] filter: &str,
    ) -> testresult::TestResult {
        let (builtin, callback) = test_helpers::event_trigger_catalog(version);
        let original = apply(
            child(builtin.freeze()),
            "CREATE EXTENSION ext;
             CREATE EVENT TRIGGER kept ON ddl_command_end EXECUTE FUNCTION public.callback();
             ALTER EXTENSION ext ADD EVENT TRIGGER kept;",
        )?;
        assert!(original.problems().is_empty(), "{:?}", original.problems());
        let parent = original.freeze();
        let rejected = apply(
            child(parent.clone()),
            &format!(
                "CREATE EVENT TRIGGER rejected ON {event} {filter} EXECUTE FUNCTION public.callback();"
            ),
        )?;
        assert_eq!(rejected.problems().len(), 1, "{:?}", rejected.problems());
        assert_eq!(rejected.problems()[0].code(), "trigger_invalid_definition");
        let member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("rejected"),
        );
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback));
        let owner = test_helpers::extension_identity(&parent, "ext");
        let kept = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("kept"),
        );
        assert!(rejected.event_trigger("rejected").is_none());
        assert!(rejected.extension_membership_history(&member).is_empty());
        assert!(rejected.event_trigger_id("rejected").is_none());
        assert_eq!(
            rejected.direct_dependents(&routine),
            parent.direct_dependents(&routine)
        );
        assert_eq!(
            rejected.direct_dependents(&owner),
            parent.direct_dependents(&owner)
        );
        assert_eq!(rejected.event_trigger("kept"), parent.event_trigger("kept"));
        assert_eq!(rejected.extension_membership(&kept), Some("ext"));

        let continued = apply(
            rejected,
            "CREATE EVENT TRIGGER rejected ON ddl_command_end EXECUTE FUNCTION public.callback();",
        )?;
        assert!(continued.event_trigger("rejected").is_some());
        Ok(())
    }
}
