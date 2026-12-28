//! Keep event trigger storage identity independent of name-based SQL ownership.
use crate::{
    catalog_objects::EventTrigger,
    context::{
        FrozenBaseContext,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError,
        },
    },
    sem::{
        AnalysisError, EventTriggerAction, EventTriggerChange, OwnerSpecification,
        SourcePathWithSpan,
    },
};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
struct EventTriggerBinding {
    id: EventTriggerId,
    definition: EventTrigger,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(in crate::context) struct EventTriggerId(u64);

impl EventTriggerId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("event trigger identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Definition<String> for EventTriggerBinding {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.event_triggers()?.0.get(key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.event_triggers()?.0.deleted(key)
    }
}

impl IdentifiedDefinition<String> for EventTriggerBinding {
    type Id = EventTriggerId;
    fn identity(&self) -> Self::Id {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: Self::Id) -> Option<&String> {
        Some(base.event_triggers()?.0.by_id(id)?.0)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EventTriggerCatalog(LayeredCatalogMap<String, EventTriggerBinding>);

impl EventTriggerCatalog {
    pub(crate) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }
    pub(crate) fn get(&self, name: &str) -> Option<&EventTrigger> {
        Some(&self.0.get(&name.to_owned())?.definition)
    }

    pub(crate) fn register(&mut self, name: &str, definition: &EventTrigger) {
        self.0.insert(
            &name.to_owned(),
            EventTriggerBinding {
                id: EventTriggerId::allocate(),
                definition: definition.clone(),
            },
        );
    }

    pub(crate) fn apply_change(
        &mut self,
        change: &EventTriggerChange,
    ) -> Result<(), AnalysisError> {
        let old = change.name().to_owned();
        let mut binding = self.0.get(&old).cloned().ok_or(RekeyError::MissingSource)?;
        let new = match change.action() {
            EventTriggerAction::Mode(mode) => {
                binding.definition.change_mode(*mode);
                old.clone()
            }
            EventTriggerAction::Rename(name) => {
                self.0.rekey(&old, name)?;
                name.clone()
            }
            EventTriggerAction::Drop(_) => unreachable!("drop uses the removal plan"),
        };
        self.0.insert(&new, binding);
        Ok(())
    }

    pub(crate) fn change_owner(&mut self, name: &str, owner: &OwnerSpecification) -> bool {
        let key = name.to_owned();
        let Some(mut binding) = self.0.get(&key).cloned() else {
            return false;
        };
        binding.definition.change_owner(owner);
        self.0.insert(&key, binding);
        true
    }

    pub(in crate::context) fn is_locally_masked(&self, name: &str) -> bool {
        self.0.is_locally_masked(&name.to_owned())
    }

    pub(crate) fn remove(&mut self, name: &str, source: Option<&SourcePathWithSpan>) {
        let key = name.to_owned();
        if let Some(binding) = self.0.get(&key) {
            self.0.remove(&key, binding.clone(), source.cloned());
        }
    }
}

#[cfg(test)]
impl EventTriggerCatalog {
    pub(in crate::context) fn binding_id(&self, name: &str) -> EventTriggerId {
        let id = self.0.get(&name.to_owned()).unwrap().id;
        let (key, _) = self.0.by_id(id).unwrap();
        assert_eq!(key, name);
        id
    }

    pub(in crate::context) fn assert_removed_at(
        &self,
        name: &str,
        id: EventTriggerId,
        expected: &SourcePathWithSpan,
    ) {
        assert!(self.0.by_id(id).is_none());
        let (binding, source) = self.0.deleted(&name.to_owned()).unwrap();
        assert_eq!(binding.id, id);
        let source = source.as_ref().unwrap();
        assert_eq!(source.source_path(), expected.source_path());
        assert_eq!(source.span(), expected.span());
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{
            EventTriggerInfoWrite, FrozenCatalog, MutSourcePathWithSpan, OwnershipInfoRead,
            ParseContext,
        },
        names::FullName,
        sem::{OwnedObjectDefinition, OwnershipIdentity, SemAst, SourcePathWithSpan},
        test_helpers::{
            apply, apply_ownership_sql, event_trigger_catalog, schema_creation_child as child,
        },
    };

    #[test]
    fn frozen_test_bindings_survive_alter_and_mask_old_ownership() -> testresult::TestResult {
        let (mut base, _) = event_trigger_catalog("18");
        let kind = ObjectKind::EVENT_TRIGGER;
        let name = FullName::from_local_name("audit");
        let identity = OwnershipIdentity::named(kind, &name);
        let ownership = OwnedObjectDefinition::new(&identity, None);
        base.insert_owned_object(&ownership);
        let inventory = child(base.clone().freeze()).freeze();
        assert_eq!(inventory.ownership_definitions(kind, &name), [ownership]);

        let create = "CREATE EVENT TRIGGER audit ON sql_drop EXECUTE FUNCTION public.callback()";
        let seed = apply_ownership_sql(child(inventory), create)?;
        let SemAst::CreateEventTrigger(statement) = seed.ast() else {
            panic!("expected CREATE EVENT TRIGGER")
        };
        base.register_event_trigger(statement.applicability().as_ref().unwrap());
        let id = base.event_triggers().unwrap().binding_id("audit");
        let parent = base.freeze();
        let altered = apply(child(parent.clone()), "ALTER EVENT TRIGGER audit DISABLE")?;
        assert_eq!(altered.catalog().event_triggers.binding_id("audit"), id);
        let moved = apply(altered, "ALTER EVENT TRIGGER audit RENAME TO renamed")?.freeze();
        let catalog = moved.event_triggers().unwrap();
        assert_eq!(catalog.binding_id("renamed"), id);
        assert!(catalog.0.deleted(&"audit".to_owned()).is_none());
        assert!(
            child(moved.clone())
                .ownership_definitions(kind, &name)
                .is_empty()
        );
        let reused = apply(
            child(moved),
            &format!("{create}; ALTER EVENT TRIGGER audit OWNER TO CURRENT_USER"),
        )?
        .freeze();
        assert_ne!(reused.event_triggers().unwrap().binding_id("audit"), id);
        let owners = reused.ownership_definitions(kind, &name);
        assert_eq!(owners.len(), 1);
        assert!(owners[0].owner().unwrap().is_session_dependent());

        let drop_sql = "DROP EVENT TRIGGER audit";
        let source =
            SourcePathWithSpan::new("drop-trigger.sql", &StringSpan::new(17, drop_sql.len()));
        let mut layer = child(parent.clone());
        layer.set_source_path_with_span(&source);
        let dropped = apply(layer, drop_sql)?.freeze();
        let next = child(dropped);
        assert!(next.ownership_definitions(kind, &name).is_empty());
        next.catalog()
            .event_triggers
            .assert_removed_at("audit", id, &source);
        let recreated = apply(next, create)?;
        assert_ne!(recreated.catalog().event_triggers.binding_id("audit"), id);
        assert_eq!(parent.event_triggers().unwrap().binding_id("audit"), id);
        Ok(())
    }
}
