use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        ExtensionInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{AnalysisError, EventTriggerDefinition, ExtensionMembershipChange, OwnershipIdentity},
};

impl crate::context::EventTriggerInfoRead for SchemaCatalog {
    fn event_trigger(&self, name: &str) -> Option<&EventTriggerDefinition> {
        match self.event_triggers.get(name) {
            Some(definition) => definition.as_ref(),
            None => self.base.event_trigger(name),
        }
    }
}

impl crate::context::EventTriggerInfoWrite for SchemaFileContext {
    fn register_event_trigger(&mut self, definition: &EventTriggerDefinition) {
        let name = definition.name();
        self.inner
            .catalog
            .event_triggers
            .insert(name.to_owned(), Some(definition.clone()));
        self.register_dependency(
            DependencyIdentity::Routine(Arc::new(definition.function().clone())),
            DependentEventTrigger::registration(name, DependencyKind::Normal),
        );
        self.record_named_extension_member(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name(name),
        );
    }
}

#[derive(Debug)]
pub(super) struct DependentEventTrigger(String);

impl DependentEventTrigger {
    pub(super) fn registration(name: &str, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::EventTrigger(name.to_owned()),
            kind,
            Arc::new(Self(name.to_owned())),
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
        let member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name(&self.0),
        );
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .event_triggers
            .insert(self.0.clone(), None);
        Ok(())
    }
}

#[cfg(test)]
mod test_event_trigger_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, EventTriggerInfoRead, ExtensionInfoRead, ParseContext,
            dependency::DependencyIdentity,
        },
        names::FullName,
        sem::{EventTriggerEvent, OwnershipIdentity},
        test_helpers::{
            event_trigger,
            schema_creation::{apply, child},
            serial,
        },
    };

    #[test]
    fn inherited_trigger_cascades_through_extension_and_detachment_preserves_its_routine_edge()
    -> testresult::TestResult {
        let (mut builtin, callback) = event_trigger::catalog("18");
        serial::register_nextval(&mut builtin);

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
        let owner = DependencyIdentity::Extension("ext".into());
        let rejected_member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("rejected_trigger"),
        );
        let rejected_trigger = DependencyIdentity::EventTrigger("rejected_trigger".into());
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
        assert!(parent.direct_dependencies(&rejected_trigger).is_empty());
        assert!(parent.direct_dependents(&rejected_trigger).is_empty());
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
        assert_eq!(definition.function(), &callback);
        let trigger = DependencyIdentity::EventTrigger("Explicit Trigger".into());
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
        assert_eq!(
            recreated.dependency_targets(&trigger),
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
        let (builtin, callback) = event_trigger::catalog(version);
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
        let trigger = DependencyIdentity::EventTrigger("rejected".into());
        let member = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("rejected"),
        );
        let routine = DependencyIdentity::Routine(std::sync::Arc::new(callback));
        let owner = DependencyIdentity::Extension("ext".into());
        let kept = OwnershipIdentity::named(
            ObjectKind::EVENT_TRIGGER,
            &FullName::from_local_name("kept"),
        );
        assert!(rejected.event_trigger("rejected").is_none());
        assert!(rejected.extension_membership_history(&member).is_empty());
        assert!(rejected.direct_dependencies(&trigger).is_empty());
        assert!(rejected.direct_dependents(&trigger).is_empty());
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
