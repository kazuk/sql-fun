use crate::{
    catalog_objects::Operator,
    context::{
        FrozenBaseContext, OperatorInfoRead, OperatorSignatureVisitor,
        schema_file_context::layered_map::{
            Definition, LayeredCatalogMap, RekeyError, field, full_name,
        },
    },
    names::OperatorName,
    sem::{
        AnalysisError, CascadeRemoval, CascadeTarget, OperatorIdentity, OperatorLinks,
        SourcePathWithSpan, TypeReference,
    },
};
use std::{
    collections::HashMap,
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering},
};

fn storage_key(
    name: &OperatorName,
    left: Option<&TypeReference>,
    right: Option<&TypeReference>,
) -> String {
    let mut key = String::new();
    field(&mut key, &name.to_name_string());
    for operand in [left, right] {
        match operand {
            None => key.push('N'),
            Some(TypeReference::Bound(t)) => {
                write!(key, "B{}:{};", t.id().catalog_number(), t.is_array())
                    .expect("writing to String")
            }
            Some(TypeReference::Unresolved(t) | TypeReference::Failed(t)) => {
                key.push(if matches!(operand, Some(TypeReference::Failed(_))) {
                    'F'
                } else {
                    'U'
                });
                key.push(if t.is_array() { 'A' } else { 'S' });
                full_name(&mut key, t.full_name());
            }
            Some(TypeReference::Dynamic(_)) => {
                unreachable!("anonymous records cannot be declared operator operands")
            }
        }
    }
    key
}

#[cfg(test)]
mod test_storage_key {
    use crate::{
        context::{TypeId, schema_file_context::layered_map::operator::storage_key},
        names::{FullName, OperatorName},
        sem::TypeReference,
    };

    #[test]
    fn encoding_matches_signature_equality() {
        let symbolic = TypeReference::from_full_name(FullName::with_schema("a.b", "t"));
        let bound = TypeReference::bound(TypeId::allocate(), false);
        let types = [
            symbolic.clone(),
            symbolic.array_type(),
            symbolic.failed_lookup(),
            TypeReference::from_full_name(FullName::with_schema("a", "b.t")),
            TypeReference::from_full_name(FullName::with_schema("a.b", "t[]")),
            bound.clone(),
            bound.array_type(),
            TypeReference::bound(TypeId::allocate(), false),
        ];
        let mut keys = Vec::new();
        for schema in [None, Some("a.b"), Some("a")] {
            let name = OperatorName::from_parts(schema, "%%");
            for ty in &types {
                for (left, right) in [
                    (Some(ty), None),
                    (None, Some(ty)),
                    (Some(ty), Some(&bound)),
                    (Some(&bound), Some(ty)),
                ] {
                    keys.push(((name.clone(), left, right), storage_key(&name, left, right)));
                }
            }
        }
        for (signature, key) in &keys {
            for (other, encoded) in &keys {
                assert_eq!(key == encoded, signature == other);
            }
        }
    }
}
fn exact_key(identity: &OperatorIdentity) -> String {
    let operands = identity.operands();
    storage_key(identity.name(), operands.left(), Some(operands.right()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct OperatorId(u64);

impl OperatorId {
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("operator identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

#[derive(Debug, Clone)]
struct OperatorRecord {
    id: OperatorId,
    // A shell has settings but no candidate until CREATE completes it.
    declaration: Option<Operator>,
    links: OperatorLinks,
}
impl Definition<String> for OperatorRecord {
    type Id = OperatorId;
    type Deletion = Option<SourcePathWithSpan>;
    fn identity(&self) -> OperatorId {
        self.id
    }
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.operators()?.records.get(key)
    }
    fn inherited_key(base: &FrozenBaseContext, id: OperatorId) -> Option<&String> {
        Some(base.operators()?.records.by_id(id)?.0)
    }
    fn inherited_deletion<'a>(
        base: &'a FrozenBaseContext,
        key: &String,
    ) -> Option<(&'a Self, &'a Self::Deletion)> {
        base.operators()?.records.deleted(key)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OperatorCatalog {
    records: LayeredCatalogMap<String, OperatorRecord>,
    // A touched group covers all effective siblings. None stops parent fallback.
    groups: HashMap<(OperatorName, bool, bool), Option<Operator>>,
}

impl OperatorCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            records: LayeredCatalogMap::new(base),
            groups: HashMap::new(),
        }
    }
    pub(in crate::context) fn group(
        &self,
        name: &OperatorName,
        left: bool,
        right: bool,
    ) -> Option<&Operator> {
        if let Some(group) = self.groups.get(&(name.clone(), left, right)) {
            return group.as_ref();
        }
        self.records
            .base
            .as_ref()?
            .get_operator_op(name, left, right)
    }
    pub(in crate::context) fn shadows_binary(&self, name: &OperatorName) -> bool {
        self.groups.contains_key(&(name.clone(), true, true))
    }
    pub(in crate::context) fn visit_local(&self, visit: &mut OperatorSignatureVisitor<'_>) {
        for ((name, _, _), group) in &self.groups {
            if let Some(group) = group {
                let full = name.full_name().expect("valid operator name");
                group.visit_operands(|left, right| visit(&full, left, right));
            }
        }
    }
    pub(in crate::context) fn links(&self, identity: &OperatorIdentity) -> Option<&OperatorLinks> {
        let operands = identity.operands();
        if !identity.name().is_valid()
            || operands.left().is_some_and(TypeReference::is_dynamic)
            || operands.right().is_dynamic()
        {
            return None;
        }
        self.records.get_with(
            &exact_key(identity),
            |record| &record.links,
            |base, _| base.operator_links(identity),
        )
    }
    fn candidates(&self, identity: &OperatorIdentity) -> Option<&Operator> {
        self.group(identity.name(), identity.binary(), true)
    }
    fn publish(&mut self, identity: &OperatorIdentity, group: Operator) {
        self.groups.insert(
            (identity.name().clone(), identity.binary(), true),
            if group.is_empty() { None } else { Some(group) },
        );
    }
    pub(in crate::context) fn set_links(
        &mut self,
        identity: &OperatorIdentity,
        links: OperatorLinks,
    ) {
        let key = exact_key(identity);
        let mut record = self
            .records
            .get(&key)
            .cloned()
            .unwrap_or_else(|| OperatorRecord {
                id: OperatorId::allocate(),
                declaration: match self.candidates(identity) {
                    Some(group) => identity.exact_declaration(group),
                    None => None,
                },
                links: OperatorLinks::default(),
            });
        record.links = links;
        self.records.insert(&key, record);
    }
    pub(in crate::context) fn create(
        &mut self,
        identity: &OperatorIdentity,
        definition: Operator,
        links: &OperatorLinks,
    ) -> Result<(), AnalysisError> {
        let key = exact_key(identity);
        let previous = self.records.get(&key);
        if previous.is_some_and(|record| record.declaration.is_some()) {
            return AnalysisError::raise_unexpected_input("duplicate operator declaration");
        }
        let id = previous.map_or_else(OperatorId::allocate, Definition::identity);
        let mut group = definition.clone();
        if let Some(old) = self.candidates(identity) {
            if let (Some(new), Some(entries)) = (group.as_binary_mut(), old.as_binary()) {
                new.extend_from_slice(entries);
            }
            if let (Some(new), Some(entries)) = (group.as_right_unary_mut(), old.as_right_unary()) {
                new.extend_from_slice(entries);
            }
        }
        self.records.insert(
            &key,
            OperatorRecord {
                id,
                declaration: Some(definition),
                links: links.clone(),
            },
        );
        self.publish(identity, group);
        for commutator in [true, false] {
            if let Some(related) = links.target(commutator)
                && related != identity
            {
                let reciprocal = self
                    .links(related)
                    .cloned()
                    .unwrap_or_default()
                    .with_reciprocal(commutator, identity);
                self.set_links(related, reciprocal);
            }
        }
        Ok(())
    }
    pub(in crate::context) fn update_dependent(
        &mut self,
        identity: &OperatorIdentity,
        target: &CascadeTarget,
        removal: Option<&dyn CascadeRemoval>,
    ) {
        let key = exact_key(identity);
        let Some(mut record) = self.records.get(&key).cloned() else {
            return;
        };
        let Some(definition) = &mut record.declaration else {
            return;
        };
        let Some(mut group) = self.candidates(identity).cloned() else {
            return;
        };
        identity.update_dependent(definition, target, removal);
        identity.update_dependent(&mut group, target, removal);
        self.records.insert(&key, record);
        self.publish(identity, group);
    }
    pub(in crate::context) fn remove(
        &mut self,
        identity: &OperatorIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let key = exact_key(identity);
        let Some(record) = self.records.get(&key).cloned() else {
            return AnalysisError::raise_unexpected_input("resolved operator missing from catalog");
        };
        let Some(mut group) = self.candidates(identity).cloned() else {
            return AnalysisError::raise_unexpected_input("resolved operator missing from index");
        };
        identity.remove_from(&mut group);
        for related in [record.links.target(true), record.links.target(false)]
            .into_iter()
            .flatten()
        {
            if related != identity
                && let Some(links) = self.links(related).cloned()
            {
                self.set_links(related, links.without_target(identity));
            }
        }
        self.records.remove(&key, record, source.cloned());
        self.publish(identity, group);
        Ok(())
    }
    pub(in crate::context) fn move_groups(
        &mut self,
        old: &OperatorName,
        new: &OperatorName,
    ) -> Result<(), RekeyError> {
        let mut moves = Vec::new();
        let mut groups = Vec::new();
        for (left, right) in [(true, true), (true, false), (false, true)] {
            if let Some(group) = self.group(old, left, right) {
                if self.group(new, left, right).is_some() {
                    return Err(RekeyError::OccupiedDestination);
                }
                group.visit_operands(|l, r| {
                    moves.push((storage_key(old, l, r), storage_key(new, l, r)))
                });
                groups.push((left, right, group.clone()));
            }
        }
        for (source, destination) in &moves {
            if self.records.get(source).is_none() {
                return Err(RekeyError::MissingSource);
            }
            if self.records.get(destination).is_some() {
                return Err(RekeyError::OccupiedDestination);
            }
        }
        for (source, destination) in moves {
            self.records.rekey(&source, &destination)?;
        }
        for (left, right, group) in groups {
            self.groups.insert((old.clone(), left, right), None);
            self.groups.insert((new.clone(), left, right), Some(group));
        }
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::context) fn install_test_group(&mut self, name: &OperatorName, group: Operator) {
        use crate::sem::OperatorKind;
        let (left, right) = match group.kind() {
            OperatorKind::Binary => (true, true),
            OperatorKind::LeftUnary => (true, false),
            OperatorKind::RightUnary => (false, true),
        };
        self.groups.insert((name.clone(), left, right), Some(group));
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            OperatorInfoRead, ParseContext, schema_file_context::layered_map::operator::storage_key,
        },
        names::OperatorName,
        test_helpers::{
            apply, apply_located_ownership_sql, ownership_context, schema_creation_child as child,
        },
    };
    #[test]
    fn individual_lifetimes_across_layers() -> testresult::TestResult {
        let create = "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop)";
        let parent = apply(
            ownership_context(),
            &format!(
                "CREATE FUNCTION iop(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
                 CREATE FUNCTION top(text, text) RETURNS text LANGUAGE sql AS 'SELECT $1';
                 {create};
                 CREATE OPERATOR %% (LEFTARG=text, RIGHTARG=text, FUNCTION=top);"
            ),
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = OperatorName::from_parts(Some("public"), "%%");
        let entries = parent
            .get_operator_op(&name, true, true)
            .unwrap()
            .as_binary()
            .unwrap();
        assert_eq!(entries.len(), 2);
        let mut keys = Vec::new();
        for entry in entries {
            let key = storage_key(
                &name,
                Some(entry.left_arg_type()),
                Some(entry.right_arg_type()),
            );
            let record = parent.operators().unwrap().records.get(&key).unwrap();
            keys.push((key, record.id));
        }
        let first = "DROP OPERATOR public.%% (integer, integer)";
        let last = "DROP OPERATOR public.%% (text, text)";
        let sql = format!("  {first}; {last};");
        let partial = apply_located_ownership_sql(child(parent.clone()), &sql, first)?.freeze();
        let survivor = partial
            .get_operator_op(&name, true, true)
            .unwrap()
            .as_binary()
            .unwrap();
        assert_eq!(survivor.len(), 1);
        let surviving = storage_key(
            &name,
            Some(survivor[0].left_arg_type()),
            Some(survivor[0].right_arg_type()),
        );
        let dropped = apply_located_ownership_sql(child(partial.clone()), &sql, last)?.freeze();
        assert!(dropped.get_operator_op(&name, true, true).is_none());
        let recreated = apply(child(partial.clone()), create)?.freeze();
        assert_eq!(
            recreated
                .get_operator_op(&name, true, true)
                .unwrap()
                .as_binary()
                .unwrap()
                .len(),
            2
        );
        for (key, id) in keys {
            let statement = if key == surviving { last } else { first };
            let records = &dropped.operators().unwrap().records;
            let (removed, source) = records.deleted(&key).unwrap();
            assert_eq!(removed.id, id);
            assert_eq!(
                removed
                    .declaration
                    .as_ref()
                    .unwrap()
                    .as_binary()
                    .unwrap()
                    .len(),
                1
            );
            assert!(records.by_id(id).is_none());
            let source = source.as_ref().unwrap();
            assert_eq!(source.source_path(), std::path::Path::new("creation.sql"));
            assert_eq!(
                source.span(),
                &crate::StringSpan::new(sql.find(statement).unwrap(), statement.len())
            );
            let current = &recreated.operators().unwrap().records;
            assert_eq!(current.get(&key).unwrap().id == id, key == surviving);
            assert_eq!(
                parent.operators().unwrap().records.get(&key).unwrap().id,
                id
            );
        }
        Ok(())
    }
    #[test]
    fn shell_completion_and_updates_preserve_identity() -> testresult::TestResult {
        use crate::sem::OperatorIdentity;
        let parent = apply(ownership_context(),
            "CREATE FUNCTION iop(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
             CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR='@#@#');")?.freeze();
        let name = OperatorName::from_parts(Some("public"), "%%");
        let entry = &parent
            .get_operator_op(&name, true, true)
            .unwrap()
            .as_binary()
            .unwrap()[0];
        let identity =
            OperatorIdentity::bound(&name, Some(entry.left_arg_type()), entry.right_arg_type());
        let shell = parent
            .operator_links(&identity)
            .unwrap()
            .target(true)
            .unwrap();
        let key = storage_key(
            shell.name(),
            Some(entry.right_arg_type()),
            Some(entry.left_arg_type()),
        );
        let original = parent.operators().unwrap().records.get(&key).unwrap();
        assert!(original.declaration.is_none());
        let completed = apply(
            child(parent.clone()),
            "CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop);",
        )?
        .freeze();
        let live = completed.operators().unwrap().records.get(&key).unwrap();
        assert_eq!(live.id, original.id);
        assert!(live.declaration.is_some());
        let rejected = apply(
            child(completed.clone()),
            "ALTER OPERATOR @#@# (integer,integer) SET (FUNCTION=iop);",
        )?;
        assert!(!rejected.problems().is_empty());
        assert!(
            rejected
                .catalog()
                .operators
                .records
                .slots
                .get(&key)
                .is_none()
        );
        let removed = apply(
            child(completed.clone()),
            "DROP OPERATOR %% (integer,integer);",
        )?
        .freeze();
        let remaining = removed.operators().unwrap().records.get(&key).unwrap();
        assert_eq!(remaining.id, original.id);
        assert!(remaining.links.target(true).is_none());
        assert_eq!(live.links.target(true), Some(&identity));
        assert!(parent.get_operator_op(shell.name(), true, true).is_none());
        Ok(())
    }

    #[test]
    fn move_checks_destination_before_rekeying() -> testresult::TestResult {
        use crate::context::schema_file_context::layered_map::{OperatorCatalog, RekeyError};
        let parent = apply(
            ownership_context(),
            "CREATE FUNCTION iop(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
             CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop);
             CREATE OPERATOR ## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop);",
        )?
        .freeze();
        let mut catalog = OperatorCatalog::new(&parent);
        let old = OperatorName::from_parts(Some("public"), "%%");
        let occupied = OperatorName::from_parts(Some("public"), "##");
        let new = OperatorName::from_parts(Some("moved"), "%%");
        let entry = &parent
            .get_operator_op(&old, true, true)
            .unwrap()
            .as_binary()
            .unwrap()[0];
        let left = Some(entry.left_arg_type());
        let right = Some(entry.right_arg_type());
        let source = storage_key(&old, left, right);
        let id = catalog.records.get(&source).unwrap().id;
        assert_eq!(
            catalog.move_groups(&old, &occupied),
            Err(RekeyError::OccupiedDestination)
        );
        assert!(catalog.groups.is_empty());
        assert_eq!(catalog.records.by_id(id).unwrap().0, &source);
        catalog.move_groups(&old, &new)?;
        assert_eq!(
            catalog.records.by_id(id).unwrap().0,
            &storage_key(&new, left, right)
        );
        assert!(catalog.records.get(&source).is_none());
        assert!(catalog.group(&old, true, true).is_none());
        assert!(
            catalog
                .group(&new, true, true)
                .unwrap()
                .has_operands(left, right)
        );
        assert_eq!(
            parent.operators().unwrap().records.by_id(id).unwrap().0,
            &source
        );
        Ok(())
    }
}
