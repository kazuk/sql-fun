//! Storage and overload selection for declared routines.
use crate::{
    catalog_objects::Function,
    context::{
        FrozenBaseContext, FrozenCatalogAccess, FunctionInfoRead, OwnershipInfoRead, RoutineId,
        dependency::DependencyRemovalSource,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, Slot,
        },
    },
    names::FullName,
    sem::{AnalysisError, OwnershipIdentity, RemovalCause, SourcePathWithSpan, TypeReference},
};
use std::{collections::HashMap, fmt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutineKey(OwnershipIdentity);
impl RoutineKey {
    fn is_declared_signature(identity: &OwnershipIdentity) -> bool {
        identity
            .arguments()
            .is_some_and(|args| !args.iter().flatten().any(TypeReference::is_dynamic))
    }
}
impl fmt::Display for RoutineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // FullName has an injective canonical spelling. Frame it independently
        // of signature punctuation, including literal brackets in type names.
        let name = self.0.routine_name().to_string();
        write!(f, "{}:{}:{name}", self.0.kind().code(), name.len())?;
        let Some(args) = self.0.arguments() else {
            return Ok(());
        };
        write!(f, "({})", args.len())?;
        for arg in args {
            match arg {
                None => f.write_str("N")?,
                Some(TypeReference::Bound(t)) => {
                    write!(f, "B{}:{};", t.id().catalog_number(), t.is_array())?
                }
                Some(TypeReference::Unresolved(t) | TypeReference::Failed(t)) => {
                    let tag = if matches!(arg, Some(TypeReference::Failed(_))) {
                        'F'
                    } else {
                        'U'
                    };
                    let name = t.full_name().to_string();
                    write!(f, "{tag}{}:{}:{name}", t.is_array(), name.len())?;
                }
                Some(TypeReference::Dynamic(_)) => {
                    unreachable!("anonymous records are not declared routine arguments")
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_routine_key {
    use crate::{
        ast::ObjectKind,
        context::schema_file_context::layered_map::routine_catalog::RoutineKey,
        names::FullName,
        sem::{OwnershipIdentity, TypeReference},
    };
    #[test]
    fn separates_quoted_components_and_array_qualifiers() {
        let name = FullName::with_schema("a.b", "f\"(1):型");
        let other = FullName::with_schema("a", "b.f\"(1):型");
        let value = TypeReference::from_full_name(FullName::with_schema("a", "t,[]"));
        let array = TypeReference::from_full_name(FullName::with_schema("a", "t,")).array_type();
        let key = |name: &FullName, args: &[Option<TypeReference>]| {
            RoutineKey(OwnershipIdentity::with_arguments(
                ObjectKind::FUNCTION,
                name,
                args,
            ))
            .to_string()
        };
        assert_ne!(key(&name, &[]), key(&other, &[]));
        assert_ne!(
            key(&name, &[Some(value.clone())]),
            key(&name, &[Some(array.clone())])
        );
        assert_ne!(
            key(&name, &[Some(value.clone()), Some(array.clone())]),
            key(&name, &[Some(array), Some(value)])
        );
    }
}

#[derive(Clone, Debug)]
pub struct RoutineEntry {
    id: RoutineId,
    definition: Function,
}
#[derive(Clone)]
pub struct RoutineDeletion {
    cause: RemovalCause,
    source: Option<SourcePathWithSpan>,
}
impl fmt::Debug for RoutineDeletion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RoutineDeletion")
            .field("cause", &self.cause)
            .field("source", &self.source)
            .finish()
    }
}
impl Definition<RoutineKey> for RoutineEntry {
    type Deletion = RoutineDeletion;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &RoutineKey) -> Option<&'a Self> {
        FunctionInfoRead::frozen_routine_binding(base, FrozenCatalogAccess(()), key)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &RoutineKey,
    ) -> Option<(&'a Self, &'a RoutineDeletion)> {
        FunctionInfoRead::frozen_deleted_routine_binding(base, FrozenCatalogAccess(()), key)
    }
}

impl IdentifiedDefinition<RoutineKey> for RoutineEntry {
    type Id = RoutineId;
    fn identity(&self) -> RoutineId {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: RoutineId) -> Option<&RoutineKey> {
        FunctionInfoRead::frozen_routine_key(base, FrozenCatalogAccess(()), id)
    }
}

#[derive(Clone, Debug)]
pub struct RoutineCandidates<'a> {
    ids: &'a [RoutineId],
    base: &'a FrozenBaseContext,
}

#[derive(Clone, Debug, Default)]
pub struct RoutineCatalog {
    map: LayeredCatalogMap<RoutineKey, RoutineEntry>,
    candidates: HashMap<FullName, Vec<RoutineId>>,
}
impl RoutineCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            map: LayeredCatalogMap::new(base),
            candidates: HashMap::new(),
        }
    }
    const fn base(&self) -> &FrozenBaseContext {
        self.map.base.as_ref().expect("schema routine layer")
    }
    fn add(&mut self, key: &RoutineKey, id: RoutineId) {
        let ids = self
            .candidates
            .entry(key.0.routine_name().clone())
            .or_default();
        ids.retain(|candidate| *candidate != id);
        ids.push(id);
    }
    fn retire(&mut self, key: &RoutineKey, id: RoutineId) {
        if let Some(ids) = self.candidates.get_mut(key.0.routine_name()) {
            ids.retain(|candidate| *candidate != id);
            if ids.is_empty() {
                self.candidates.remove(key.0.routine_name());
            }
        }
    }
    pub(in crate::context) fn insert(&mut self, name: &FullName, definition: &Function) {
        for definition in definition.split_definitions() {
            let key = RoutineKey(definition.ownership_identity(name));
            let id = self.insertion_id(&key, &definition);
            self.map.insert(&key, RoutineEntry { id, definition });
            self.add(&key, id);
        }
    }
    fn insertion_id(&self, key: &RoutineKey, definition: &Function) -> RoutineId {
        if let Some(entry) = self.map.get(key) {
            return entry.identity();
        }
        if !self.has_binding(key) {
            if let Some(overload) = definition.overloads().get_at(0)
                && let Some(id) = overload.routine_id()
            {
                return id;
            }
            if let Some(builtin) = self.base().exact_routine_definition(&key.0)
                && let Some(overload) = builtin.overloads().get_at(0)
                && let Some(id) = overload.routine_id()
            {
                return id;
            }
        }
        RoutineId::allocate()
    }

    pub(in crate::context) fn move_binding(
        &mut self,
        from: &OwnershipIdentity,
        to: &OwnershipIdentity,
    ) -> Result<(), AnalysisError> {
        let old = RoutineKey(from.clone());
        let new = RoutineKey(to.clone());
        self.materialize(&old);
        self.map.rekey(&old, &new)?;
        let id = self.map.get(&new).expect("rekeyed routine").id;
        self.retire(&old, id);
        self.add(&new, id);
        Ok(())
    }
    // Builtin providers lend definitions by name only. Promote a selected
    // declaration on first mutation, without copying its sibling overloads.
    fn materialize(&mut self, key: &RoutineKey) {
        if self.map.get(key).is_none()
            && let Some(definition) = self.exact(&key.0)
        {
            self.insert(key.0.routine_name(), &definition);
        }
    }
    pub(in crate::context) fn remove(
        &mut self,
        identity: &OwnershipIdentity,
        source: DependencyRemovalSource<'_>,
    ) {
        let key = RoutineKey(identity.clone());
        self.materialize(&key);
        let Some(entry) = self.map.get(&key) else {
            return;
        };
        let id = entry.id;
        let deletion = RoutineDeletion {
            cause: source.removal_cause(),
            source: source.source_span().cloned(),
        };
        self.map.remove(&key, deletion);
        self.retire(&key, id);
    }
    pub(in crate::context) fn registered_definition(
        &self,
        identity: &OwnershipIdentity,
    ) -> Option<&Function> {
        self.map
            .get(&RoutineKey(identity.clone()))
            .map(|entry| &entry.definition)
    }

    pub(in crate::context) fn exact(&self, identity: &OwnershipIdentity) -> Option<Function> {
        if !RoutineKey::is_declared_signature(identity) {
            return None;
        }
        let key = RoutineKey(identity.clone());
        self.map.get_with(
            &key,
            |entry| entry.definition.clone(),
            |base, key| base.exact_routine_definition(&key.0),
        )
    }
    pub(in crate::context) fn masks(&self, identity: &OwnershipIdentity) -> bool {
        RoutineKey::is_declared_signature(identity)
            && matches!(
                self.map
                    .slots
                    .get(&RoutineKey(identity.clone()).to_string()),
                Some(Slot::Masked | Slot::Dropped(..))
            )
    }
    pub(in crate::context) fn identity_by_id(&self, id: RoutineId) -> Option<OwnershipIdentity> {
        if let Some((key, _)) = self.map.by_id(id) {
            return Some(key.0.clone());
        }
        let identity = self.base().routine_identity_by_id(id)?;
        let key = RoutineKey(identity.clone());
        if self.has_binding(&key) {
            None
        } else {
            Some(identity)
        }
    }

    pub(in crate::context) fn definitions(&self, name: &FullName) -> Vec<Function> {
        let mut result = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut layer = self.frozen_candidates(name);
        loop {
            for &id in layer.ids {
                if seen.insert(id)
                    && let Some((key, entry)) = self.map.by_id(id)
                    && key.0.routine_name() == name
                {
                    result.push(entry.definition.clone().with_routine_id(id));
                }
            }
            let base = layer.base;
            if let Some(parent) =
                FunctionInfoRead::frozen_routine_candidates(base, FrozenCatalogAccess(()), name)
            {
                layer = parent;
            } else {
                for definition in base.routine_definitions(name) {
                    let key = RoutineKey(definition.ownership_identity(name));
                    if !self.has_binding(&key) {
                        result.push(definition);
                    }
                }
                return result;
            }
        }
    }

    pub(crate) fn frozen_candidates(&self, name: &FullName) -> RoutineCandidates<'_> {
        RoutineCandidates {
            ids: self.candidates.get(name).map_or(&[], Vec::as_slice),
            base: self.base(),
        }
    }

    pub(in crate::context) fn has_binding(&self, key: &RoutineKey) -> bool {
        self.map.slots.get(&key.to_string()).is_some()
            || FunctionInfoRead::has_frozen_routine_binding(
                self.base(),
                FrozenCatalogAccess(()),
                key,
            )
    }

    pub(crate) fn frozen_routine_binding(&self, key: &RoutineKey) -> Option<&RoutineEntry> {
        self.map.get(key)
    }

    pub(crate) fn frozen_deleted_routine_binding(
        &self,
        key: &RoutineKey,
    ) -> Option<(&RoutineEntry, &RoutineDeletion)> {
        self.map.deleted(key)
    }

    pub(crate) fn frozen_routine_key(&self, id: RoutineId) -> Option<&RoutineKey> {
        self.map.by_id(id).map(|(key, _)| key)
    }

    pub(in crate::context) fn visit_definitions(
        &self,
        visit: &mut dyn FnMut(&FullName, &Function),
    ) {
        for (id, key) in &self.map.keys {
            if let Some((_, entry)) = self.map.by_id(*id) {
                visit(key.0.routine_name(), &entry.definition);
            }
        }
    }
    pub(in crate::context) fn contains_declaration(&self, identity: &OwnershipIdentity) -> bool {
        self.map.get(&RoutineKey(identity.clone())).is_some()
    }
    #[cfg(test)]
    pub(in crate::context) fn deleted(
        &self,
        identity: &OwnershipIdentity,
    ) -> Option<(&Function, &RemovalCause, Option<&SourcePathWithSpan>)> {
        let (entry, deletion) = self.map.deleted(&RoutineKey(identity.clone()))?;
        Some((&entry.definition, &deletion.cause, deletion.source.as_ref()))
    }
}

#[cfg(test)]
mod test_routine_catalog {
    use crate::{
        ast::ObjectKind,
        context::{
            OwnershipInfoRead, ParseContext, SchemaInfoRead, SchemaMember, TypeInfoRead,
            schema_file_context::layered_map::routine_catalog::RoutineKey,
        },
        names::FullName,
        sem::{OwnershipIdentity, RemovalCause, TypeReference},
        test_helpers::{
            apply, apply_located_ownership_sql, postgres, schema_creation_child as child,
        },
    };

    #[test]
    fn signature_follows_bound_type_across_renames() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA src;
            CREATE TYPE src.mood AS ENUM ('ok');
            CREATE FUNCTION public.f(src.mood) RETURNS integer LANGUAGE sql AS 'SELECT 1';
            CREATE FUNCTION public.f(text) RETURNS integer LANGUAGE sql AS 'SELECT 2';",
        )?
        .freeze();
        let name = FullName::with_schema("public", "f");
        let ty = parent
            .type_id_impl(&FullName::with_schema("src", "mood"))
            .unwrap();
        let identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &name,
            &[Some(TypeReference::bound(ty, false))],
        );
        let key = RoutineKey(identity.clone());
        let id = parent.routines().unwrap().map.get(&key).unwrap().id;
        let renamed = apply(
            child(parent.clone()),
            "ALTER TYPE src.mood RENAME TO feeling; ALTER SCHEMA src RENAME TO dst;",
        )?;
        assert_eq!(
            renamed.type_id_impl(&FullName::with_schema("dst", "feeling")),
            Some(ty)
        );
        assert!(renamed.exact_routine_definition(&identity).is_some());
        let replaced = apply(
            renamed,
            "CREATE OR REPLACE FUNCTION public.f(dst.feeling) RETURNS integer LANGUAGE sql AS 'SELECT 3';",
        )?;
        assert!(replaced.problems().is_empty(), "{:?}", replaced.problems());
        assert_eq!(replaced.catalog().functions.map.by_id(id).unwrap().0, &key);
        let definitions = replaced.routine_definitions(&name);
        assert_eq!(definitions.len(), 2);
        assert_eq!(definitions[0].ownership_identity(&name), identity);
        assert_eq!(
            definitions[1].ownership_identity(&name),
            parent.routine_definitions(&name)[1].ownership_identity(&name)
        );
        let dropped = apply(replaced, "DROP FUNCTION public.f(dst.feeling);")?;
        assert!(dropped.catalog().functions.map.by_id(id).is_none());
        assert_eq!(dropped.routine_definitions(&name).len(), 1);
        assert_eq!(parent.routine_definitions(&name).len(), 2);
        Ok(())
    }

    #[test]
    fn moved_binding_masks_inherited_deletion_and_retires_old_id() -> testresult::TestResult {
        let parent = postgres(
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1';
        CREATE PROCEDURE public.q() LANGUAGE sql AS 'SELECT 2';",
        )?
        .freeze();
        let p = RoutineKey(OwnershipIdentity::with_arguments(
            ObjectKind::PROCEDURE,
            &FullName::with_schema("public", "p"),
            &[],
        ));
        let q = RoutineKey(p.0.with_name(&FullName::with_schema("public", "q")));
        let map = &parent.routines().unwrap().map;
        let retired = map.get(&p).unwrap().id;
        let active = map.get(&q).unwrap().id;
        let statement = "DROP PROCEDURE public.p()";
        let removed = apply_located_ownership_sql(
            child(parent.clone()),
            &format!("-- drop\n{statement};"),
            statement,
        )?
        .freeze();
        let inherited = child(removed.clone());
        let (entry, deletion) = inherited.catalog().functions.map.deleted(&p).unwrap();
        assert_eq!(entry.id, retired);
        assert!(matches!(deletion.cause, RemovalCause::Procedure));
        let location = deletion.source.as_ref().unwrap();
        assert_eq!(location.source_path(), std::path::Path::new("creation.sql"));
        assert_eq!(location.span().offset(), "-- drop\n".len());
        assert_eq!(location.span().len(), statement.len());
        let moved = apply(
            inherited,
            "ALTER PROCEDURE public.q() RENAME TO p; ALTER PROCEDURE public.p() RENAME TO r;",
        )?;
        let map = &moved.catalog().functions.map;
        assert!(map.deleted(&p).is_none());
        assert!(map.by_id(retired).is_none());
        assert_eq!(
            map.by_id(active).unwrap().0.0.routine_name(),
            &FullName::with_schema("public", "r")
        );
        let recreated = apply(
            moved,
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 3';",
        )?;
        let map = &recreated.catalog().functions.map;
        assert!(map.by_id(retired).is_none());
        assert_ne!(map.get(&p).unwrap().id, retired);
        assert!(map.deleted(&p).is_none());
        assert!(removed.routines().unwrap().map.deleted(&p).is_some());
        assert_eq!(parent.routines().unwrap().map.get(&p).unwrap().id, retired);
        Ok(())
    }

    #[test]
    fn schema_move_preserves_live_overloads_and_extension_removal() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA src;
            CREATE EXTENSION ext;
            CREATE FUNCTION src.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1';
            CREATE FUNCTION src.f(text) RETURNS integer LANGUAGE sql AS 'SELECT 2';
            CREATE FUNCTION src.f() RETURNS integer LANGUAGE sql AS 'SELECT 3';
            CREATE PROCEDURE src.p() LANGUAGE sql AS 'SELECT 1';
            ALTER EXTENSION ext ADD PROCEDURE src.p();
            CREATE FUNCTION public.f() RETURNS integer LANGUAGE sql AS 'SELECT 4';",
        )?
        .freeze();
        let edited = apply(
            child(parent.clone()),
            "CREATE OR REPLACE FUNCTION src.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 5';
            DROP FUNCTION src.f(text), src.f();
            CREATE FUNCTION src.f(text) RETURNS integer LANGUAGE sql AS 'SELECT 6';",
        )?;
        assert!(edited.problems().is_empty(), "{:?}", edited.problems());
        let targets = edited
            .schema_members("src")
            .into_iter()
            .filter_map(|member| match member {
                SchemaMember::Routine(identity, _) => Some(identity.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(targets.len(), 3);
        let original = &edited.catalog().functions.map;
        let ids = targets
            .iter()
            .map(|identity| original.get(&RoutineKey(identity.clone())).unwrap().id)
            .collect::<Vec<_>>();
        let moved = apply(edited, "ALTER SCHEMA src RENAME TO dst;")?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert!(moved.schema_members("src").is_empty());
        assert_eq!(moved.schema_members("dst").len(), 3);
        for (identity, id) in targets.iter().zip(ids) {
            let name = FullName::with_schema("dst", identity.routine_name().name().as_str());
            let key = RoutineKey(identity.with_name(&name));
            assert_eq!(moved.catalog().functions.map.by_id(id).unwrap().0, &key);
            assert!(moved.exact_routine_definition(identity).is_none());
            assert!(moved.exact_routine_definition(&key.0).is_some());
        }
        let dropped = apply(moved, "DROP EXTENSION ext;")?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        assert!(
            dropped
                .routine_definitions(&FullName::with_schema("dst", "p"))
                .is_empty()
        );
        assert_eq!(
            dropped
                .routine_definitions(&FullName::with_schema("dst", "f"))
                .len(),
            2
        );
        assert_eq!(
            dropped
                .routine_definitions(&FullName::with_schema("public", "f"))
                .len(),
            1
        );
        assert_eq!(parent.schema_members("src").len(), 4);
        assert!(parent.schema_members("dst").is_empty());
        Ok(())
    }
}
