use crate::{
    catalog_objects::Operator,
    context::{
        CatalogLayerAccess, FrozenBaseContext, OperatorInfoRead, OperatorSignatureVisitor,
        schema_file_context::layered_map::{
            Definition, IdentifiedDefinition, LayeredCatalogMap, RekeyError, Slot, field, full_name,
        },
    },
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, CascadeRemoval, CascadeTarget, OperatorId, OperatorIdentity, OperatorKind,
        OperatorLinks, OperatorSettings, PendingOperatorLink, SourcePathWithSpan, TypeReference,
    },
};
use std::{collections::HashMap, fmt::Write};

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

#[derive(Debug, Clone)]
pub struct OperatorRecord {
    id: OperatorId,
    signature: Option<OperatorIdentity>,
    // A shell has settings but no candidate until CREATE completes it.
    declaration: Option<Operator>,
    links: OperatorLinks,
}
impl OperatorRecord {
    fn provider(
        id: OperatorId,
        signature: Option<OperatorIdentity>,
        declaration: Operator,
        links: Option<&OperatorLinks>,
    ) -> Self {
        Self {
            id,
            signature,
            declaration: Some(declaration),
            links: links.cloned().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
impl OperatorRecord {
    fn assert_same_binary_record(&self, original: &Self) {
        assert_eq!(self.id, original.id);
        assert_eq!(self.links, original.links);
        let actual = self
            .declaration
            .as_ref()
            .unwrap()
            .test_binary_declarations()
            .unwrap();
        let expected = original
            .declaration
            .as_ref()
            .unwrap()
            .test_binary_declarations()
            .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), 1);
        use crate::sem::BinaryOperatorDefinition;
        let targets = |entry: &BinaryOperatorDefinition| {
            entry
                .dependents()
                .entries()
                .iter()
                .map(|action| action.target())
                .collect::<Vec<_>>()
        };
        assert_eq!(targets(&actual[0]), targets(&expected[0]));
    }
}
impl Definition<String> for OperatorRecord {
    type Deletion = Option<SourcePathWithSpan>;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.operator_binding(CatalogLayerAccess(()), key)
    }
}

impl IdentifiedDefinition<String> for OperatorRecord {
    type Id = OperatorId;
    fn identity(&self) -> OperatorId {
        self.id
    }
    fn inherited_key(base: &FrozenBaseContext, id: OperatorId) -> Option<&String> {
        base.operator_key(CatalogLayerAccess(()), id)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct OperatorCatalog {
    records: LayeredCatalogMap<String, OperatorRecord>,
    // A touched group covers all effective siblings. None stops parent fallback.
    groups: HashMap<(OperatorName, OperatorKind), Option<Operator>>,
    // Only incomplete declarations. A local empty list shadows inherited shells.
    shells: HashMap<OperatorName, Vec<OperatorIdentity>>,
}

impl OperatorCatalog {
    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self {
            records: LayeredCatalogMap::new(base),
            groups: HashMap::new(),
            shells: HashMap::new(),
        }
    }
    pub(in crate::context) fn group(
        &self,
        name: &OperatorName,
        kind: OperatorKind,
    ) -> Option<&Operator> {
        if let Some(group) = self.groups.get(&(name.clone(), kind)) {
            return group.as_ref();
        }
        self.records.base.as_ref()?.get_operator_op(name, kind)
    }
    pub(in crate::context) fn shadows_binary(&self, name: &OperatorName) -> bool {
        self.groups
            .contains_key(&(name.clone(), OperatorKind::Binary))
    }
    pub(crate) fn visit_local(&self, visit: &mut OperatorSignatureVisitor<'_>) {
        for ((name, _), group) in &self.groups {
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
        self.group(identity.name(), identity.kind())
    }
    fn publish(&mut self, identity: &OperatorIdentity, group: Operator) {
        self.groups.insert(
            (identity.name().clone(), identity.kind()),
            if group.is_empty() { None } else { Some(group) },
        );
    }
    fn shells(&self, name: &OperatorName) -> &[OperatorIdentity] {
        if let Some(shells) = self.shells.get(name) {
            return shells;
        }
        if let Some(base) = &self.records.base {
            return base.operator_shells(CatalogLayerAccess(()), name);
        }
        &[]
    }

    pub(in crate::context) fn visit_shell_names(
        &self,
        visit: &mut dyn FnMut(&FullName, Option<&str>),
    ) {
        for (name, shells) in &self.shells {
            if !shells.is_empty()
                && let Some(name) = name.full_name()
            {
                visit(&name, None);
            }
        }
    }

    // Providers expose borrowed groups. Materialize only the exact overload
    // touched by a mutation, retaining its bound types and provider settings.
    fn effective_record(&self, identity: &OperatorIdentity) -> Option<OperatorRecord> {
        if let Some(record) = self.records.get(&exact_key(identity)) {
            return Some(record.clone());
        }
        let group = self.candidates(identity)?;
        let declaration = identity.exact_declaration(group)?;
        let links = match self.links(identity) {
            Some(links) => Some(links),
            None => identity.builtin_settings(|_| Some(group)),
        };
        let id = self.records.base.as_ref()?.operator_id(identity)?;
        Some(OperatorRecord::provider(
            id,
            Some(identity.clone()),
            declaration,
            links,
        ))
    }

    pub(in crate::context) fn id(&self, identity: &OperatorIdentity) -> Option<OperatorId> {
        if let Some(record) = self.records.get(&exact_key(identity)) {
            return Some(record.id);
        }
        if !identity.exists_in(|_| self.candidates(identity)) {
            return None;
        }
        self.records.base.as_ref()?.operator_id(identity)
    }

    pub(in crate::context) fn by_id(&self, id: OperatorId) -> Option<OperatorIdentity> {
        if let Some((_, record)) = self.records.by_id(id) {
            return record.signature.clone();
        }
        let signature = self.records.base.as_ref()?.operator_by_id(id)?;
        if self.id(&signature) == Some(id) {
            Some(signature)
        } else {
            None
        }
    }

    pub(in crate::context) fn set_links(&mut self, id: OperatorId, links: &OperatorLinks) {
        self.edit_links(id, |stored| stored.clone_from(links));
    }

    fn edit_links(&mut self, id: OperatorId, edit: impl FnOnce(&mut OperatorLinks)) {
        let identity = self.by_id(id).expect("operator link target has no binding");
        let key = exact_key(&identity);
        if let Some(Slot::Live(record)) = self.records.slots.get_mut(&key) {
            edit(&mut record.links);
        } else {
            let mut record = self
                .effective_record(&identity)
                .expect("bound operator has no record");
            edit(&mut record.links);
            self.records.insert(&key, record);
        }
    }

    fn reserve_link_target(
        &mut self,
        subject: &OperatorIdentity,
        subject_id: OperatorId,
        target: &OperatorIdentity,
    ) -> OperatorId {
        if target == subject {
            return subject_id;
        }
        if let Some(id) = self.id(target) {
            return id;
        }
        let id = OperatorId::allocate();
        let mut shells = self.shells(target.name()).to_vec();
        shells.push(target.clone());
        self.shells.insert(target.name().clone(), shells);
        self.records.insert(
            &exact_key(target),
            OperatorRecord {
                id,
                signature: Some(target.clone()),
                declaration: None,
                links: OperatorLinks::default(),
            },
        );
        id
    }
}

#[cfg(test)]
mod test_provider_settings {
    use crate::{
        context::{
            CatalogLayerAccess, OperatorInfoRead, ParseContext,
            schema_file_context::layered_map::operator::exact_key,
        },
        names::OperatorName,
        sem::OperatorKind,
        test_helpers::schema_creation_child as child,
    };
    #[test]
    fn builtin_settings_keep_the_bound_declaration_and_protection() -> testresult::TestResult {
        use crate::{
            sem::{OperatorIdentity, PgBuiltInType},
            test_helpers::heavy,
        };
        let root = heavy::postgres_root("18")?;
        let name = OperatorName::from_parts(Some("pg_catalog"), "=");
        let integer = PgBuiltInType::int4();
        let symbolic = OperatorIdentity::bound(&name, Some(&integer), &integer);
        let mut layer = child(root.clone());
        let (identity, _) =
            OperatorIdentity::resolve(&name, Some(&integer), &integer, &layer).unwrap();
        let settings = root.operator_links(&symbolic).unwrap();
        assert_eq!(root.operator_links(&identity), Some(settings));
        layer
            .inner
            .catalog
            .operators
            .set_links(root.operator_id(&identity).unwrap(), settings);
        let frozen = layer.freeze();
        assert!(frozen.operator_is_system_required(&identity));
        assert!(frozen.operator_is_system_required(&symbolic));
        let record = frozen
            .operator_binding(CatalogLayerAccess(()), &exact_key(&identity))
            .unwrap();
        assert_eq!(&record.links, settings);
        assert_eq!(
            record
                .declaration
                .as_ref()
                .unwrap()
                .test_binary_declarations(),
            identity
                .exact_declaration(root.get_operator_op(&name, OperatorKind::Binary).unwrap())
                .unwrap()
                .test_binary_declarations()
        );
        assert!(
            frozen
                .operator_shells(CatalogLayerAccess(()), &name)
                .is_empty()
        );
        Ok(())
    }
}

impl OperatorCatalog {
    pub(in crate::context) fn create(
        &mut self,
        identity: &OperatorIdentity,
        definition: Operator,
        links: &OperatorSettings<PendingOperatorLink>,
    ) -> Result<(), AnalysisError> {
        let key = exact_key(identity);
        let previous = self.effective_record(identity);
        if previous
            .as_ref()
            .is_some_and(|record| record.declaration.is_some())
        {
            return AnalysisError::raise_unexpected_input("duplicate operator declaration");
        }
        let id = if let Some(shell) = previous {
            let mut shells = self.shells(identity.name()).to_vec();
            shells.retain(|item| item != identity);
            self.shells.insert(identity.name().clone(), shells);
            shell.id
        } else {
            OperatorId::allocate()
        };
        let links = links.bind(|target| self.reserve_link_target(identity, id, target));
        let mut group = definition.clone();
        if let Some(old) = self.candidates(identity) {
            group.append_previous(old);
        }
        self.records.insert(
            &key,
            OperatorRecord {
                id,
                signature: Some(identity.clone()),
                declaration: Some(definition),
                links: links.clone(),
            },
        );
        self.publish(identity, group);
        for commutator in [true, false] {
            if let Some(related) = links.target(commutator)
                && related != id
            {
                self.edit_links(related, |stored| stored.add_reciprocal(commutator, id));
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
        let Some(mut record) = self.effective_record(identity) else {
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
    ) {
        let key = exact_key(identity);
        let candidates = self.candidates(identity);
        if !identity.exists_in(|_| candidates) {
            assert!(
                self.records
                    .get(&key)
                    .is_none_or(|record| record.declaration.is_none()),
                "live operator declaration is missing from the candidate index"
            );
            return;
        }
        let mut group = candidates
            .expect("indexed operator has a candidate group")
            .clone();
        if self.records.get(&key).is_none() {
            let record = self
                .effective_record(identity)
                .expect("indexed operator has no provider record");
            self.records.insert(&key, record);
        }
        let record = self.records.get(&key).expect("materialized operator");
        let id = record.id;
        let related = [record.links.target(true), record.links.target(false)];
        identity.remove_from(&mut group);
        for related in related.into_iter().flatten() {
            if related != id {
                self.edit_links(related, |stored| stored.remove_target(id));
            }
        }
        self.records.remove(&key, source.cloned());
        self.publish(identity, group);
    }
}
#[cfg(test)]
mod tests {
    use crate::{
        context::{
            CatalogLayerAccess, OperatorInfoRead, ParseContext,
            schema_file_context::layered_map::operator::storage_key,
        },
        names::OperatorName,
        sem::OperatorKind,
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
            .get_operator_op(&name, OperatorKind::Binary)
            .unwrap()
            .test_binary_declarations()
            .unwrap();
        assert_eq!(entries.len(), 2);
        let mut keys = Vec::new();
        for entry in entries {
            let key = storage_key(
                &name,
                Some(entry.left_arg_type()),
                Some(entry.right_arg_type()),
            );
            let record = parent
                .operator_binding(CatalogLayerAccess(()), &key)
                .unwrap();
            keys.push((key, record.id));
        }
        let first = "DROP OPERATOR public.%% (integer, integer)";
        let last = "DROP OPERATOR public.%% (text, text)";
        let sql = format!("  {first}; {last};");
        let partial_layer = apply_located_ownership_sql(child(parent.clone()), &sql, first)?;
        let partial = partial_layer.retain_catalog();
        let survivor = partial
            .get_operator_op(&name, OperatorKind::Binary)
            .unwrap()
            .test_binary_declarations()
            .unwrap();
        assert_eq!(survivor.len(), 1);
        let surviving = storage_key(
            &name,
            Some(survivor[0].left_arg_type()),
            Some(survivor[0].right_arg_type()),
        );
        let dropped_layer = apply_located_ownership_sql(child(partial.clone()), &sql, last)?;
        let dropped = dropped_layer.retain_catalog();
        assert!(
            dropped
                .get_operator_op(&name, OperatorKind::Binary)
                .is_none()
        );
        let recreated = apply(child(partial.clone()), create)?.freeze();
        assert_eq!(
            recreated
                .get_operator_op(&name, OperatorKind::Binary)
                .unwrap()
                .test_binary_declarations()
                .unwrap()
                .len(),
            2
        );
        for (key, id) in keys {
            let statement = if key == surviving { last } else { first };
            let layer = if key == surviving {
                &dropped_layer
            } else {
                &partial_layer
            };
            let records = &layer.catalog().operators.records;
            let (removed, source) = records.deleted(&key).unwrap();
            removed.assert_same_binary_record(
                parent
                    .operator_binding(CatalogLayerAccess(()), &key)
                    .unwrap(),
            );
            assert!(dropped.operator_key(CatalogLayerAccess(()), id).is_none());
            let source = source.as_ref().unwrap();
            assert_eq!(source.source_path(), std::path::Path::new("creation.sql"));
            assert_eq!(
                source.span(),
                &crate::StringSpan::new(sql.find(statement).unwrap(), statement.len())
            );
            let current = recreated
                .operator_binding(CatalogLayerAccess(()), &key)
                .unwrap();
            assert_eq!(current.id == id, key == surviving);
            assert_eq!(
                parent
                    .operator_binding(CatalogLayerAccess(()), &key)
                    .unwrap()
                    .id,
                id
            );
        }
        Ok(())
    }
    #[test]
    fn type_cascade_retains_exact_record_and_source() -> testresult::TestResult {
        use crate::test_helpers::postgres;
        let parent=postgres("CREATE TYPE mood AS ENUM ('ok');
             CREATE FUNCTION matches(mood, mood) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             CREATE OPERATOR === (LEFTARG=mood, RIGHTARG=mood, FUNCTION=matches, COMMUTATOR='===');")?.freeze();
        let name = OperatorName::from_parts(Some("public"), "===");
        let entry = &parent
            .get_operator_op(&name, OperatorKind::Binary)
            .unwrap()
            .test_binary_declarations()
            .unwrap()[0];
        let key = storage_key(
            &name,
            Some(entry.left_arg_type()),
            Some(entry.right_arg_type()),
        );
        let original = parent
            .operator_binding(CatalogLayerAccess(()), &key)
            .unwrap();
        let statement = "DROP TYPE mood CASCADE";
        let source = format!("  {statement};");
        let dropped_layer = apply_located_ownership_sql(child(parent.clone()), &source, statement)?;
        let dropped = dropped_layer.retain_catalog();
        let (removed, location) = dropped_layer
            .catalog()
            .operators
            .records
            .deleted(&key)
            .unwrap();
        removed.assert_same_binary_record(original);
        let location = location.as_ref().unwrap();
        assert_eq!(location.source_path(), std::path::Path::new("creation.sql"));
        assert_eq!(location.span(), &crate::StringSpan::new(2, statement.len()));
        assert!(
            dropped
                .get_operator_op(&name, OperatorKind::Binary)
                .is_none()
        );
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
            .get_operator_op(&name, OperatorKind::Binary)
            .unwrap()
            .test_binary_declarations()
            .unwrap()[0];
        let identity =
            OperatorIdentity::bound(&name, Some(entry.left_arg_type()), entry.right_arg_type());
        let shell = parent
            .operator_links(&identity)
            .unwrap()
            .target(true)
            .unwrap();
        let shell = parent.operator_by_id(shell).unwrap();
        let key = storage_key(
            shell.name(),
            Some(entry.right_arg_type()),
            Some(entry.left_arg_type()),
        );
        let original = parent
            .operator_binding(CatalogLayerAccess(()), &key)
            .unwrap();
        assert!(original.declaration.is_none());
        let completed = apply(
            child(parent.clone()),
            "CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop);",
        )?
        .freeze();
        let live = completed
            .operator_binding(CatalogLayerAccess(()), &key)
            .unwrap();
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
        let remaining = removed
            .operator_binding(CatalogLayerAccess(()), &key)
            .unwrap();
        assert_eq!(remaining.id, original.id);
        assert!(remaining.links.target(true).is_none());
        assert_eq!(live.links.target(true), parent.operator_id(&identity));
        assert!(
            parent
                .get_operator_op(shell.name(), OperatorKind::Binary)
                .is_none()
        );
        Ok(())
    }
}

struct BindingMove {
    source: String,
    destination: String,
    provider: Option<OperatorRecord>,
}

pub(in crate::context) struct OperatorMove {
    old: OperatorName,
    new: OperatorName,
    keys: Vec<BindingMove>,
    kinds: Vec<OperatorKind>,
    shells: Vec<OperatorIdentity>,
}

impl OperatorCatalog {
    pub(in crate::context) fn prepare_move(
        &self,
        old: &OperatorName,
        new: &OperatorName,
    ) -> Result<OperatorMove, RekeyError> {
        let mut keys = Vec::new();
        let mut kinds = Vec::new();
        let mut missing_identity = false;
        for kind in [
            OperatorKind::Binary,
            OperatorKind::LeftUnary,
            OperatorKind::RightUnary,
        ] {
            let Some(group) = self.group(old, kind) else {
                continue;
            };
            if self.group(new, kind).is_some() {
                return Err(RekeyError::OccupiedDestination);
            }
            kinds.push(kind);
            group.visit_declarations(|left, right, definition, settings| {
                let source = storage_key(old, left, right);
                let provider = if self.records.get(&source).is_none() {
                    let signature = right.map(|right| OperatorIdentity::bound(old, left, right));
                    let id = if let Some(signature) = &signature {
                        let Some(base) = self.records.base.as_ref() else {
                            missing_identity = true;
                            return;
                        };
                        let Some(id) = base.operator_id(signature) else {
                            missing_identity = true;
                            return;
                        };
                        id
                    } else {
                        OperatorId::allocate()
                    };
                    Some(OperatorRecord::provider(
                        id, signature, definition, settings,
                    ))
                } else {
                    None
                };
                keys.push(BindingMove {
                    source,
                    destination: storage_key(new, left, right),
                    provider,
                });
            });
        }
        if missing_identity {
            return Err(RekeyError::MissingSource);
        }
        let mut shells = Vec::new();
        for shell in self.shells(old) {
            let operands = shell.operands();
            let moved = OperatorIdentity::bound(new, operands.left(), operands.right());
            let source = exact_key(shell);
            if self.records.get(&source).is_none() {
                return Err(RekeyError::MissingSource);
            }
            if self.effective_record(&moved).is_some() {
                return Err(RekeyError::OccupiedDestination);
            }
            keys.push(BindingMove {
                source,
                destination: exact_key(&moved),
                provider: None,
            });
            shells.push(moved);
        }
        for binding in &keys {
            if self.records.get(&binding.destination).is_some() {
                return Err(RekeyError::OccupiedDestination);
            }
        }
        Ok(OperatorMove {
            old: old.clone(),
            new: new.clone(),
            keys,
            kinds,
            shells,
        })
    }

    pub(in crate::context) fn commit_move(&mut self, plan: OperatorMove) {
        let OperatorMove {
            old,
            new,
            keys,
            kinds,
            mut shells,
        } = plan;
        for BindingMove {
            source,
            destination,
            provider,
        } in keys
        {
            if let Some(record) = provider
                && self.records.get(&source).is_none()
            {
                self.records.insert(&source, record);
            }
            self.records
                .rekey(&source, &destination)
                .expect("preflight checked operator keys");
            if let Some(Slot::Live(record)) = self.records.slots.get_mut(&destination)
                && let Some(signature) = &mut record.signature
            {
                *signature = signature.renamed(&new);
            }
        }
        // Consumer updates can change dependent metadata. Read the groups
        // after those updates, while the old index entries are still visible.
        for kind in kinds {
            let group = self.group(&old, kind).cloned();
            self.groups.insert((old.clone(), kind), None);
            self.groups.insert((new.clone(), kind), group);
        }
        if !shells.is_empty() {
            shells.extend_from_slice(self.shells(&new));
            self.shells.insert(old, Vec::new());
            self.shells.insert(new, shells);
        }
    }
}

#[cfg(test)]
mod test_move {
    use crate::{
        context::{
            CatalogLayerAccess, OperatorInfoRead, ParseContext,
            schema_file_context::layered_map::operator::{exact_key, storage_key},
        },
        names::OperatorName,
        sem::OperatorKind,
        test_helpers::{apply, ownership_context},
    };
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
            .get_operator_op(&old, OperatorKind::Binary)
            .unwrap()
            .test_binary_declarations()
            .unwrap()[0];
        let left = Some(entry.left_arg_type());
        let right = Some(entry.right_arg_type());
        let source = storage_key(&old, left, right);
        let id = catalog.records.get(&source).unwrap().id;
        assert_eq!(
            catalog.prepare_move(&old, &occupied).map(|_| ()),
            Err(RekeyError::OccupiedDestination)
        );
        assert!(catalog.groups.is_empty());
        assert_eq!(catalog.records.by_id(id).unwrap().0, &source);
        let plan = catalog.prepare_move(&old, &new)?;
        catalog.commit_move(plan);
        assert_eq!(
            catalog.records.by_id(id).unwrap().0,
            &storage_key(&new, left, right)
        );
        assert!(catalog.records.get(&source).is_none());
        assert!(catalog.group(&old, OperatorKind::Binary).is_none());
        assert!(
            catalog
                .group(&new, OperatorKind::Binary)
                .unwrap()
                .has_operands(left, right)
        );
        assert_eq!(
            parent.operator_key(CatalogLayerAccess(()), id).unwrap(),
            &source
        );
        Ok(())
    }
    #[test]
    fn provider_declarations_support_moves_updates_and_removal() -> testresult::TestResult {
        use crate::{
            context::schema_file_context::layered_map::OperatorCatalog,
            sem::{
                CascadeTarget, OperatorFamilyId, OperatorId, OperatorIdentity, OperatorLinks,
                PgBuiltInType,
            },
            test_helpers::TestParseContext,
        };
        let mut provider = TestParseContext::default();
        provider.setup_binary("+", "int4", "int4", "int4", true);
        let root = provider.freeze();
        let name = OperatorName::from_parts(Some("pg_catalog"), "+");
        let new = OperatorName::from_parts(Some("dst"), "+");
        let ty = PgBuiltInType::int4();
        let identity = OperatorIdentity::bound(&name, Some(&ty), &ty);
        let provider_id = root.operator_id(&identity).unwrap();
        let source = storage_key(&name, Some(&ty), Some(&ty));
        let mut catalog = OperatorCatalog::new(&root);
        let plan = catalog.prepare_move(&name, &new)?;
        catalog.commit_move(plan);
        let destination = storage_key(&new, Some(&ty), Some(&ty));
        let moved = catalog.records.get(&destination).unwrap();
        assert_eq!(moved.id, provider_id);
        assert_eq!(catalog.by_id(provider_id).unwrap().name(), &new);
        assert_eq!(catalog.records.by_id(moved.id).unwrap().0, &destination);
        assert!(catalog.group(&name, OperatorKind::Binary).is_none());
        assert_eq!(
            moved
                .declaration
                .as_ref()
                .unwrap()
                .test_binary_declarations(),
            root.get_operator_op(&name, OperatorKind::Binary)
                .unwrap()
                .test_binary_declarations()
        );
        let definition = identity
            .exact_declaration(root.get_operator_op(&name, OperatorKind::Binary).unwrap())
            .unwrap();
        catalog.create(&identity, definition, &Default::default())?;
        let replacement_id = catalog.id(&identity).unwrap();
        assert_ne!(replacement_id, provider_id);
        assert_eq!(catalog.by_id(provider_id).unwrap().name(), &new);
        assert_eq!(catalog.by_id(replacement_id).unwrap().name(), &name);
        assert_eq!(root.operator_id(&identity), Some(provider_id));
        let sibling = OperatorCatalog::new(&root);
        assert_eq!(sibling.id(&identity), Some(provider_id));
        let mut updated = OperatorCatalog::new(&root);
        let target =
            CascadeTarget::OperatorFamily(OperatorFamilyId::allocate(), OperatorId::allocate());
        updated.update_dependent(&identity, &target, None);
        let id = updated.checked_id(&identity);
        let mut links = OperatorLinks::default();
        links.add_reciprocal(true, id);
        updated.set_links(id, &links);
        assert_eq!(updated.checked_id(&identity), id);
        assert_eq!(updated.links(&identity).unwrap().target(true), Some(id));
        assert!(updated.shells(&name).is_empty());
        let mut dropped = OperatorCatalog::new(&root);
        dropped.remove(&identity, None);
        dropped.remove(&identity, None);
        assert!(dropped.records.deleted(&source).is_some());
        assert!(dropped.by_id(provider_id).is_none());
        assert!(dropped.group(&name, OperatorKind::Binary).is_none());
        assert!(root.get_operator_op(&name, OperatorKind::Binary).is_some());
        Ok(())
    }

    #[test]
    fn shell_only_name_moves_without_becoming_callable() -> testresult::TestResult {
        use crate::{sem::OperatorIdentity, test_helpers::schema_creation_child};
        let parent = apply(
            ownership_context(),
            "CREATE SCHEMA pending;
             CREATE FUNCTION iop(integer,integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';
             CREATE OPERATOR public.%% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR=OPERATOR(pending.##));",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let old = OperatorName::from_parts(Some("pending"), "##");
        let new = OperatorName::from_parts(Some("moved"), "##");
        let original = &parent.operator_shells(CatalogLayerAccess(()), &old)[0];
        let operands = original.operands();
        let replacement = OperatorIdentity::bound(&new, operands.left(), operands.right());
        let record = parent
            .operator_binding(CatalogLayerAccess(()), &exact_key(original))
            .unwrap();
        let moved = apply(
            schema_creation_child(parent.clone()),
            "ALTER SCHEMA pending RENAME TO moved;",
        )?
        .freeze();
        assert!(moved.operator_links(original).is_none());
        let current = moved
            .operator_binding(CatalogLayerAccess(()), &exact_key(&replacement))
            .unwrap();
        assert_eq!(record.id, current.id);
        assert_eq!(record.links, current.links);
        assert!(moved.get_operator_op(&new, OperatorKind::Binary).is_none());
        assert_eq!(parent.operator_links(original), Some(&record.links));
        let owner = current.links.target(true).unwrap();
        assert_eq!(
            moved
                .operator_links(&moved.operator_by_id(owner).unwrap())
                .unwrap()
                .target(true),
            Some(record.id)
        );
        assert_eq!(parent.operator_by_id(record.id).unwrap().name(), &old);
        assert_eq!(moved.operator_by_id(record.id).unwrap().name(), &new);
        let completed = apply(
            schema_creation_child(moved.clone()),
            "CREATE OPERATOR moved.## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop);
             CREATE SCHEMA pending;
             CREATE OPERATOR pending.## (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.iop);",
        )?;
        assert!(
            completed.problems().is_empty(),
            "{:?}",
            completed.problems()
        );
        let completed = completed.freeze();
        assert!(
            completed
                .operator_shells(CatalogLayerAccess(()), &new)
                .is_empty()
        );
        assert_eq!(completed.operator_id(&replacement), Some(record.id));
        assert_ne!(completed.operator_id(original), Some(record.id));
        assert_eq!(
            completed
                .operator_links(&completed.operator_by_id(owner).unwrap())
                .unwrap()
                .target(true),
            Some(record.id)
        );
        assert!(
            completed
                .get_operator_op(&new, OperatorKind::Binary)
                .is_some()
        );
        let dropped = apply(
            schema_creation_child(completed.clone()),
            "DROP OPERATOR moved.## (integer, integer);",
        )?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        let dropped = dropped.freeze();
        let owner_signature = dropped.operator_by_id(owner).unwrap();
        assert_eq!(
            dropped
                .operator_links(&owner_signature)
                .unwrap()
                .commutator(),
            None
        );
        assert!(dropped.operator_by_id(record.id).is_none());
        assert_eq!(
            completed
                .operator_links(&owner_signature)
                .unwrap()
                .commutator(),
            Some(record.id)
        );
        Ok(())
    }
}

#[cfg(test)]
impl OperatorCatalog {
    pub(in crate::context) fn checked_id(&self, identity: &OperatorIdentity) -> OperatorId {
        let key = exact_key(identity);
        let record = self.records.get(&key).unwrap();
        assert_eq!(self.records.by_id(record.id).unwrap().0, &key);
        record.id
    }
    pub(in crate::context) fn install_test_group(&mut self, name: &OperatorName, group: Operator) {
        let kind = group.kind();
        let mut shells = self.shells(name).to_vec();
        shells.retain(|shell| !shell.exists_in(|_| Some(&group)));
        self.shells.insert(name.clone(), shells);
        if let Some(previous) = self.group(name, kind).cloned() {
            previous.visit_operands(|l, r| self.records.mask(&storage_key(name, l, r)));
        }
        group.visit_declarations(|l, r, definition, settings| {
            self.records.insert(
                &storage_key(name, l, r),
                OperatorRecord::provider(
                    OperatorId::allocate(),
                    r.map(|right| OperatorIdentity::bound(name, l, right)),
                    definition,
                    settings,
                ),
            );
        });
        self.groups.insert((name.clone(), kind), Some(group));
    }
}
#[cfg(test)]
mod test_install {
    use crate::{
        context::{
            CatalogLayerAccess, OperatorInfoRead,
            schema_file_context::layered_map::operator::storage_key,
        },
        names::OperatorName,
        sem::{OperatorKind, PgBuiltInType},
        test_helpers::{assert_returns, operator_layer},
    };

    #[rstest::rstest]
    #[case(true, true)]
    #[case(true, false)]
    #[case(false, true)]
    fn replacement_and_inherited_siblings_have_exact_records(
        #[case] left: bool,
        #[case] right: bool,
    ) {
        let (parent, child) = operator_layer(left, right);
        let kind = OperatorKind::from_operands(left, right).unwrap();
        for (token, result) in [("+", PgBuiltInType::int8()), ("-", PgBuiltInType::int4())] {
            let name = OperatorName::from_parts(Some("pg_catalog"), token);
            let group = child.get_operator_op(&name, kind).unwrap();
            assert_returns(group, &result);
            group.visit_operands(|l, r| {
                let key = storage_key(&name, l, r);
                let current = child
                    .operator_binding(CatalogLayerAccess(()), &key)
                    .unwrap();
                let original = parent
                    .operator_binding(CatalogLayerAccess(()), &key)
                    .unwrap();
                assert_returns(current.declaration.as_ref().unwrap(), &result);
                assert_returns(
                    original.declaration.as_ref().unwrap(),
                    &PgBuiltInType::int4(),
                );
                assert_eq!(current.id == original.id, token == "-");
                assert_eq!(
                    child
                        .operator_key(CatalogLayerAccess(()), original.id)
                        .is_some(),
                    token == "-"
                );
            });
        }
    }
}

impl OperatorCatalog {
    pub(in crate::context) fn operator_binding(&self, key: &String) -> Option<&OperatorRecord> {
        self.records.get(key)
    }

    pub(in crate::context) fn operator_key(&self, id: OperatorId) -> Option<&String> {
        self.records.by_id(id).map(|(key, _)| key)
    }

    pub(in crate::context) fn operator_shells(&self, name: &OperatorName) -> &[OperatorIdentity] {
        self.shells(name)
    }
}
