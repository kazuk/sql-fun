use crate::context::SchemaId;
use crate::sem::search_path::qualified_namespace;
use crate::sem::{RemovalCause, SequenceId, SourcePathWithSpan, TableId};
use std::collections::HashSet;

use crate::{
    ast::ObjectKind,
    context::{
        BaseParseContext, ExtensionInfoRead, ObjectInfoRead, ParseContext, SequenceInfoRead,
        SequenceInfoWrite, TableInfoRead, ViewInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    context::{FrozenBaseContext, schema_file_context::layered_map::Definition},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterSequence, AnalysisError, CreateSequence, DropSequence, ExtensionMembershipChange,
        Kind, OwnershipIdentity,
    },
};

#[derive(Clone)]
pub(in crate::context) struct SequenceDeletion {
    cause: RemovalCause,
    // Some causes carry only the statement kind.
    source: Option<SourcePathWithSpan>,
}

impl From<DependencyRemovalSource<'_>> for SequenceDeletion {
    fn from(source: DependencyRemovalSource<'_>) -> Self {
        Self {
            cause: source.removal_cause(),
            source: source.source_span().cloned(),
        }
    }
}

impl std::fmt::Debug for SequenceDeletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SequenceDeletion")
            .field("cause", &self.cause)
            .field("source", &self.source)
            .finish()
    }
}

impl Definition<FullName> for CreateSequence {
    type Id = SequenceId;
    type Deletion = SequenceDeletion;

    fn identity(&self) -> SequenceId {
        self.id()
    }

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.get_sequence_impl(key)
    }

    fn inherited_key(base: &FrozenBaseContext, id: SequenceId) -> Option<&FullName> {
        Some(base.get_sequence_by_id(id)?.0)
    }
}

impl SchemaCatalog {
    fn sequence_owner(definition: &CreateSequence) -> Option<DependencyIdentity> {
        let column = definition.owning_column()?;
        if let Some(id) = definition.foreign_owner() {
            return Some(DependencyIdentity::ForeignTable(id));
        }
        if let Some(view) = definition.owning_view_id() {
            return Some(DependencyIdentity::ViewColumn(view, column.clone()));
        }
        Some(DependencyIdentity::TableColumn(
            definition.owning_table_id()?,
            column.clone(),
        ))
    }

    fn owned_sequences(
        &self,
        columns: impl Iterator<Item = DependencyIdentity>,
    ) -> Vec<CreateSequence> {
        let mut seen = HashSet::new();
        let mut sequences = Vec::new();
        for column in columns {
            for edge in self.registered_dependents(&column) {
                if let DependencyIdentity::Sequence(id) = edge.dependent()
                    && matches!(
                        edge.kind(),
                        DependencyKind::Owned | DependencyKind::Internal
                    )
                    && let Some((_, definition)) = self.get_sequence_by_id(*id)
                    && Self::sequence_owner(definition).as_ref() == Some(&column)
                    && seen.insert(*id)
                {
                    sequences.push(definition.clone());
                }
            }
        }
        sequences
    }
}

#[cfg(test)]
mod effective_sequence_ownership {
    use crate::{
        context::{ParseContext, SequenceInfoRead, TableInfoRead},
        names::{ColumnName, FullName},
        test_helpers::{
            schema_creation::{apply, child},
            serial,
        },
    };

    #[test]
    fn inherited_sequence_follows_transfer_rename_and_detachment() -> testresult::TestResult {
        let parent = apply(
            serial::context(),
            "CREATE TABLE public.a (id serial);
             CREATE TABLE public.b (id integer);",
        )?
        .freeze();
        let a = parent
            .get_table_impl(&FullName::with_schema("public", "a"))
            .unwrap()
            .id();
        let b = parent
            .get_table_impl(&FullName::with_schema("public", "b"))
            .unwrap()
            .id();
        let id = parent
            .get_sequence_impl(&FullName::with_schema("public", "a_id_seq"))
            .unwrap()
            .id();
        let moved = apply(
            child(parent.clone()),
            "ALTER SEQUENCE public.a_id_seq OWNED BY public.b.id;
             ALTER TABLE public.b RENAME COLUMN id TO renamed;",
        )?
        .freeze();
        assert!(moved.sequences_owned_by_table(a).is_empty());
        let owned = moved.sequences_owned_by_table(b);
        let [sequence] = owned.as_slice() else {
            panic!("expected one transferred sequence")
        };
        assert_eq!(sequence.id(), id);
        assert_eq!(sequence.owning_column(), Some(&ColumnName::from("renamed")));
        let detached = apply(
            child(moved.clone()),
            "ALTER SEQUENCE public.a_id_seq OWNED BY NONE",
        )?;
        assert!(detached.sequences_owned_by_table(a).is_empty());
        assert!(detached.sequences_owned_by_table(b).is_empty());
        assert!(
            detached
                .get_sequence_by_id(id)
                .unwrap()
                .1
                .owning_column()
                .is_none()
        );
        assert_eq!(moved.sequences_owned_by_table(b)[0].id(), id);
        assert_eq!(parent.sequences_owned_by_table(a)[0].id(), id);
        assert!(parent.sequences_owned_by_table(b).is_empty());
        Ok(())
    }
}

impl SequenceInfoRead for SchemaCatalog {
    fn get_sequence_by_id(&self, id: SequenceId) -> Option<(&FullName, &CreateSequence)> {
        let (key, definition) = self.sequences.by_id(id)?;
        if self.sequence_visible(key) {
            Some((key, definition))
        } else {
            None
        }
    }

    fn sequences_owned_by(&self, table: &TableName) -> Vec<CreateSequence> {
        if let Some(view) = self.get_view_impl(table.full_name()) {
            return self.owned_sequences(view.column_dependencies());
        }
        let Some(table) = self.get_table_impl(table.full_name()) else {
            return Vec::new();
        };
        self.sequences_owned_by_table(table.id())
    }

    fn sequences_owned_by_table(&self, id: TableId) -> Vec<CreateSequence> {
        let Some((_, table)) = self.get_table_by_id(id) else {
            return Vec::new();
        };
        self.owned_sequences(
            table
                .dependency_column_names()
                .map(|column| DependencyIdentity::TableColumn(id, column)),
        )
    }

    fn get_sequence_impl(&self, key: &FullName) -> Option<&CreateSequence> {
        if !self.sequence_visible(key) {
            return None;
        }
        self.sequences.get(key)
    }
}

impl SchemaCatalog {
    fn sequence_visible(&self, key: &FullName) -> bool {
        !self.renamed_relations.contains(key)
            && self
                .objects
                .get(&key.to_string())
                .is_none_or(|kind| *kind == Kind::Sequence)
    }
}

impl SequenceInfoWrite for SchemaFileContext {
    fn apply_alter_sequence(mut self, alter_seq: &AlterSequence) -> Result<Self, AnalysisError>
    where
        Self: Sized,
    {
        if !alter_seq.can_apply() {
            return Ok(self);
        }
        let name_change = if let Some(rename) = alter_seq.rename() {
            Some(rename.catalog_keys().ok_or_else(|| {
                AnalysisError::unexpected_input_error(
                    "applicable sequence rename without catalog keys",
                )
            })?)
        } else if let Some(schema_move) = alter_seq.schema_move() {
            schema_move.catalog_keys()
        } else {
            None
        };
        if let Some((id, destination)) = name_change {
            self.change_sequence_catalog_name(id, destination, alter_seq)?;
            return Ok(self);
        }
        if let Some(id) = alter_seq.target()
            && let Some((key, sequence)) = self.get_sequence_by_id(id)
        {
            self.store_altered_sequence(&key.clone(), sequence.clone(), alter_seq)?;
        }
        Ok(self)
    }

    fn apply_drop_sequence(mut self, statement: &DropSequence) -> Result<Self, AnalysisError> {
        if !statement.applicable() {
            return Ok(self);
        }
        let source = DependencyRemovalSource::from_sequence_drop(statement);
        self.apply_dependency_removals(statement.dependency_removals(), source)?;
        for &id in statement.removals() {
            self.remove_sequence(id, source)?;
            self.clear_dependencies(&DependencyIdentity::Sequence(id));
        }
        Ok(self)
    }

    fn apply_create_sequence(
        mut self,
        create_sequence: &CreateSequence,
    ) -> Result<Self, AnalysisError> {
        if !create_sequence.can_apply() {
            return Ok(self);
        }
        let name = self.creation_name(create_sequence.name(), create_sequence.temporary())?;
        if !self.permits_relation_creation(
            &name,
            Kind::sequence(),
            create_sequence.if_not_exists(),
            false,
        )? {
            return Ok(self);
        }
        let schema = qualified_namespace(&self, &name);
        self.inner.catalog.create_sequence(
            schema,
            &name,
            &create_sequence.with_catalog_name(&name),
        );
        self.record_named_extension_member(ObjectKind::SEQUENCE, &name);
        Ok(self)
    }
}

#[cfg(test)]
mod test_sequence_provenance {
    use std::path::Path;

    use crate::{
        context::{ParseContext, SequenceInfoRead, SequenceInfoWrite},
        names::FullName,
        sem::{CreateSequence, Role},
        test_helpers::{
            ownership::{apply_located_ownership_sql, apply_ownership_sql, ownership_context},
            schema_layer, serial,
        },
    };

    #[rstest::rstest]
    #[case::explicit("CREATE SEQUENCE public.items_id_seq")]
    #[case::serial("CREATE TABLE public.items (id serial)")]
    fn catalog_retains_sequence_statement_locations(
        #[case] create: &str,
    ) -> testresult::TestResult {
        let name = FullName::with_schema("public", "items_id_seq");
        let mut inventory = serial::context();
        inventory.insert_role(&Role::from("alice"));
        let base = schema_layer(Path::new("create.sql"), &inventory.freeze());
        let prefix = "-- café\n";
        let alter = "ALTER SEQUENCE public.items_id_seq OWNED BY NONE";
        let source = format!("{prefix}{create};\n{alter};");
        let base = apply_located_ownership_sql(base, &source, create)?;
        let base = apply_located_ownership_sql(base, &source, alter)?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();

        let next = schema_layer(Path::new("alter.sql"), &base);
        let owner = "ALTER SEQUENCE public.items_id_seq OWNER TO alice";
        let create_skipped = "CREATE SEQUENCE IF NOT EXISTS public.items_id_seq";
        let create_conflict = "CREATE SEQUENCE public.items_id_seq";
        let invalid_dependency = "ALTER SEQUENCE public.items_id_seq OWNED BY public.missing.id";
        let invalid_owner = "ALTER SEQUENCE public.items_id_seq OWNER TO missing";
        let missing_target = "ALTER SEQUENCE public.missing OWNED BY NONE";
        let next = apply_ownership_sql(next, invalid_dependency)?.into_context();
        let next = apply_ownership_sql(next, invalid_owner)?.into_context();
        assert_eq!(next.problems().len(), 2, "{:?}", next.problems());
        assert!(std::ptr::eq(
            next.get_sequence_impl(&name).unwrap(),
            base.get_sequence_impl(&name).unwrap(),
        ));

        let next_sql = format!("{prefix}{owner};");
        let mut next = apply_located_ownership_sql(next, &next_sql, owner)?;
        next = apply_ownership_sql(next, create_skipped)?.into_context();
        assert_eq!(next.problems().len(), 2, "{:?}", next.problems());
        for rejected in [create_conflict, missing_target] {
            next = apply_ownership_sql(next, rejected)?.into_context();
        }
        assert_eq!(next.problems().len(), 4, "{:?}", next.problems());

        let definition = next.get_sequence_impl(&name).unwrap();
        let creation = definition.creation_location().unwrap();
        assert_eq!(creation.source_path(), Path::new("create.sql"));
        assert_eq!(creation.span().offset(), prefix.len());
        assert_eq!(creation.span().len(), create.len());
        let [first, second] = definition.alter_statements() else {
            panic!("expected two applied alterations");
        };
        let first = first.source_location().unwrap();
        assert_eq!(first.source_path(), Path::new("create.sql"));
        assert_eq!(first.span().offset(), prefix.len() + create.len() + 2);
        assert_eq!(first.span().len(), alter.len());
        let second = second.source_location().unwrap();
        assert_eq!(second.source_path(), Path::new("alter.sql"));
        assert_eq!(second.span().offset(), prefix.len());
        assert_eq!(second.span().len(), owner.len());
        assert_eq!(
            base.get_sequence_impl(&name)
                .unwrap()
                .alter_statements()
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn definition_created_without_sql_can_gain_located_history() -> testresult::TestResult {
        let name = FullName::with_schema("public", "s");
        let inventory = ownership_context().freeze();
        let catalog = schema_layer(Path::new("alter.sql"), &inventory)
            .apply_create_sequence(&CreateSequence::new(&name))?;
        let definition = catalog.get_sequence_impl(&name).unwrap();
        assert!(definition.creation_location().is_none());
        assert!(definition.alter_statements().is_empty());

        let alter = "ALTER SEQUENCE public.s OWNER TO CURRENT_USER";
        let catalog = apply_located_ownership_sql(catalog, alter, alter)?;
        let definition = catalog.get_sequence_impl(&name).unwrap();
        assert!(definition.creation_location().is_none());
        let [applied] = definition.alter_statements() else {
            panic!("expected one applied alteration");
        };
        let location = applied.source_location().unwrap();
        assert_eq!(location.source_path(), Path::new("alter.sql"));
        assert_eq!(location.span().offset(), 0);
        assert_eq!(location.span().len(), alter.len());
        Ok(())
    }
}

#[cfg(test)]
mod drop_sequence_tests {
    use crate::test_helpers::ownership::apply_located_ownership_sql;
    use crate::{
        context::{
            BaseParseContext, ObjectInfoRead, ParseContext, SequenceInfoRead, TableInfoRead,
            dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName, TableName},
        sem::{Kind, RemovalCause},
        test_helpers::{
            schema_creation::{apply, child},
            serial,
        },
    };
    use std::path::Path;

    #[test]
    fn drops_inherited_sequences_and_bound_defaults_atomically() -> testresult::TestResult {
        let initial = apply(
            serial::context(),
            "CREATE TABLE items (id serial);
             CREATE SEQUENCE public.unused;
             CREATE SEQUENCE public.owned OWNED BY public.items.id;",
        )?
        .freeze();
        let unused = FullName::with_schema("public", "unused");
        let serial = FullName::with_schema("public", "items_id_seq");
        let owned = FullName::with_schema("public", "owned");
        let items = FullName::with_schema("public", "items");
        let id = initial.get_sequence_impl(&serial).unwrap().id();
        let identity = DependencyIdentity::Sequence(id);

        let rejected = apply(
            child(initial.clone()),
            "DROP SEQUENCE public.unused, public.missing;
             DROP SEQUENCE public.unused, public.items_id_seq RESTRICT;",
        )?;
        assert_eq!(rejected.problems().len(), 2);
        assert!(rejected.get_sequence_impl(&unused).is_some());
        assert_eq!(rejected.get_sequence_by_id(id).unwrap().0, &serial);

        let first = "DROP SEQUENCE public.owned";
        let second =
            "DROP SEQUENCE IF EXISTS public.missing, public.unused, public.items_id_seq CASCADE";
        let sql = format!("{first};\n{second};");
        let dropped = apply_located_ownership_sql(rejected, &sql, first)?;
        let dropped = apply_located_ownership_sql(dropped, &sql, second)?;
        assert_eq!(dropped.problems().len(), 2);
        for (name, statement, offset) in [
            (&serial, second, first.len() + 2),
            (&unused, second, first.len() + 2),
            (&owned, first, 0),
        ] {
            assert!(dropped.get_sequence_impl(name).is_none());
            assert_eq!(dropped.object_kind(name), None);
            let (removed, deletion) = dropped.inner.catalog.sequences.deleted(name).unwrap();
            assert_eq!(removed.id(), initial.get_sequence_impl(name).unwrap().id());
            let RemovalCause::Sequence(cause) = &deletion.cause else {
                panic!("expected DROP SEQUENCE")
            };
            for location in [cause.source().unwrap(), deletion.source.as_ref().unwrap()] {
                assert_eq!(location.source_path(), Path::new("creation.sql"));
                assert_eq!(location.span().offset(), offset);
                assert_eq!(location.span().len(), statement.len());
            }
            assert!(dropped.get_sequence_by_id(removed.id()).is_none());
            assert!(initial.get_sequence_impl(name).is_some());
        }
        let table_name = TableName::from(items.clone());
        assert!(dropped.sequences_owned_by(&table_name).is_empty());
        assert_eq!(initial.sequences_owned_by(&table_name).len(), 2);
        assert!(!initial.registered_dependents(&identity).is_empty());
        assert!(dropped.registered_dependents(&identity).is_empty());
        assert!(dropped.dependency_targets(&identity).is_empty());
        let column = ColumnName::from("id");
        let default = DependencyIdentity::ColumnDefault(
            initial.get_table_impl(&items).unwrap().id(),
            column.clone(),
        );
        assert!(dropped.dependency_targets(&default).is_empty());
        let column = dropped
            .get_table_impl(&items)
            .unwrap()
            .get_column_def(&column)
            .unwrap();
        assert!(column.default_expression().is_none());

        let recreated = apply(
            dropped,
            "CREATE SEQUENCE public.items_id_seq; CREATE TABLE public.unused (id integer);",
        )?;
        assert_eq!(recreated.problems().len(), 2);
        let replacement = recreated.get_sequence_impl(&serial).unwrap().id();
        assert_ne!(id, replacement);
        assert_eq!(
            recreated.get_sequence_by_id(replacement).unwrap().0,
            &serial
        );
        assert!(recreated.get_sequence_by_id(id).is_none());
        assert!(
            recreated
                .get_sequence_impl(&serial)
                .unwrap()
                .owning_table_id()
                .is_none()
        );
        let table = recreated.get_table_impl(&items).unwrap();
        assert!(recreated.serial_sequences_for_table(table).is_empty());
        assert_eq!(recreated.object_kind(&unused), Some(Kind::Table));
        assert!(recreated.get_sequence_impl(&unused).is_none());
        Ok(())
    }
    #[test]
    fn detached_serial_reference_survives_only_for_its_original_definition()
    -> testresult::TestResult {
        let parent = apply(
            serial::context(),
            "CREATE TABLE items (id serial);
             ALTER SEQUENCE items_id_seq OWNED BY NONE;
             ALTER TABLE items ALTER COLUMN id SET DEFAULT 42;",
        )?
        .freeze();
        let table = FullName::with_schema("public", "items");
        let sequence = DependencyIdentity::Sequence(
            parent
                .get_sequence_impl(&FullName::with_schema("public", "items_id_seq"))
                .unwrap()
                .id(),
        );
        assert!(parent.registered_dependents(&sequence).is_empty());
        assert_eq!(
            parent.dependency_targets(&sequence),
            &[DependencyIdentity::Schema(
                crate::context::OwnershipInfoRead::schema_id(&parent, "public").unwrap()
            )]
        );
        assert_eq!(
            parent
                .serial_sequences_for_table(parent.get_table_impl(&table).unwrap())
                .len(),
            1
        );

        let child = apply(
            child(parent.clone()),
            "DROP SEQUENCE items_id_seq; CREATE SEQUENCE items_id_seq;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(
            child
                .serial_sequences_for_table(child.get_table_impl(&table).unwrap())
                .is_empty()
        );
        assert_eq!(
            parent
                .serial_sequences_for_table(parent.get_table_impl(&table).unwrap())
                .len(),
            1
        );
        Ok(())
    }
    #[test]
    fn sequence_allocations_do_not_change_serialized_expressions_or_diagnostics()
    -> testresult::TestResult {
        let sql = "CREATE SEQUENCE public.counter;
                   CREATE TABLE public.items (
                       id bigint DEFAULT nextval('public.counter'::regclass)
                   );
                   DROP SEQUENCE public.counter RESTRICT;";
        let left = apply(serial::context(), sql)?;
        let right = apply(serial::context(), sql)?;
        let sequence = FullName::with_schema("public", "counter");
        assert_ne!(
            left.get_sequence_impl(&sequence).unwrap().id(),
            right.get_sequence_impl(&sequence).unwrap().id()
        );

        assert_eq!(left.problems()[0].code(), "drop_sequence_dependency");
        assert_eq!(
            ::serde_json::to_value(left.problems())?,
            ::serde_json::to_value(right.problems())?
        );
        let table = FullName::with_schema("public", "items");
        let column = ColumnName::from("id");
        let expression_json = |catalog: &dyn BaseParseContext| {
            ::serde_json::to_value(
                catalog
                    .get_table_impl(&table)
                    .unwrap()
                    .find_column(&column, false)
                    .unwrap()
                    .default_expression()
                    .unwrap(),
            )
        };
        assert_eq!(expression_json(&left)?, expression_json(&right)?);
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn register_sequence_owner(&mut self, definition: &CreateSequence) {
        let sequence = DependencyIdentity::Sequence(definition.id());
        let next = Self::sequence_owner(definition);
        let current = self.dependency_targets(&sequence).iter().find(|target| {
            matches!(
                target,
                DependencyIdentity::ForeignTable(_)
                    | DependencyIdentity::TableColumn(..)
                    | DependencyIdentity::ViewColumn(..)
            )
        });
        if current == next.as_ref() {
            return;
        }
        if let Some(target) = current.cloned() {
            self.unregister_dependency(&target, &sequence);
        }
        if let Some(target) = next {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    sequence,
                    if definition.is_identity_sequence() {
                        DependencyKind::Internal
                    } else {
                        DependencyKind::Owned
                    },
                    std::sync::Arc::new(OwnedSequence(definition.id())),
                ),
            );
        }
    }
}

#[derive(Debug)]
pub(super) struct OwnedSequence(SequenceId);

impl OwnedSequence {
    pub(super) fn registration(id: SequenceId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Sequence(id),
            kind,
            std::sync::Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for OwnedSequence {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_sequence(self.0, source)
    }
}

#[derive(Debug)]
pub(super) struct ColumnDefault {
    table: TableId,
    column: ColumnName,
}

impl ColumnDefault {
    pub(super) const fn new(table: TableId, column: ColumnName) -> Self {
        Self { table, column }
    }
}

impl CatalogDependent for ColumnDefault {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if let Some((name, table)) = context.get_table_by_id(self.table) {
            let name = name.clone();
            let mut table = table.clone();
            table.clear_column_default(&self.column);
            source.record_table_history(&mut table);
            context.inner.catalog.store_table(&name, &table);
        }
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn store_owned_sequence_update(&mut self, sequence: &CreateSequence) {
        let (key, _) = self
            .get_sequence_by_id(sequence.id())
            .expect("owned sequence has a current catalog key");
        let key = key.clone();
        self.inner.catalog.store_sequence(&key, sequence);
    }

    pub(super) fn store_altered_sequence(
        &mut self,
        name: &FullName,
        mut sequence: CreateSequence,
        alteration: &AlterSequence,
    ) -> Result<(), AnalysisError> {
        if !sequence.apply_alter_if_applicable(alteration)? {
            return Ok(());
        }
        self.inner.catalog.store_sequence(name, &sequence);
        Ok(())
    }

    fn remove_sequence(
        &mut self,
        id: SequenceId,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, definition)) = self.get_sequence_by_id(id) else {
            return Ok(());
        };
        let definition = definition.clone();
        let name = name.clone();
        let member = OwnershipIdentity::named(ObjectKind::SEQUENCE, &name);
        if let Some(extension) = self.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        let catalog = &mut self.inner.catalog;
        if catalog
            .sequences
            .remove(&name, definition, source.into())
            .is_none()
        {
            return AnalysisError::raise_unexpected_input("missing sequence during removal");
        }
        catalog.renamed_relations.insert(name);
        Ok(())
    }
}

impl SchemaFileContext {
    fn change_sequence_catalog_name(
        &mut self,
        id: SequenceId,
        new: &FullName,
        statement: &AlterSequence,
    ) -> Result<(), AnalysisError> {
        let (old, sequence) = self.get_sequence_by_id(id).ok_or_else(|| {
            AnalysisError::unexpected_input_error("validated sequence name change has no source")
        })?;
        if self.object_kind(new).is_some() {
            return AnalysisError::raise_unexpected_input(
                "validated sequence name change has an occupied destination",
            );
        }
        let old = old.clone();
        let mut updated = sequence.with_catalog_name(new);
        updated.apply_alter(statement)?;
        let schema = match statement.schema_move() {
            Some(change) => change.schema_id(),
            None => None,
        };
        self.inner
            .catalog
            .relocate_sequence(&old, new, &updated, schema)
    }
}

impl SchemaCatalog {
    pub(super) fn relocate_sequence(
        &mut self,
        old: &FullName,
        new: &FullName,
        definition: &CreateSequence,
        schema: Option<SchemaId>,
    ) -> Result<(), AnalysisError> {
        self.sequences.rekey(old, new)?;
        if let Some(schema) = schema {
            self.unregister_namespace(&DependencyIdentity::Sequence(definition.id()));
            self.register_namespace(
                schema,
                OwnedSequence::registration(definition.id(), DependencyKind::Normal),
            );
        }
        self.renamed_relations.insert(old.clone());
        self.store_sequence(new, definition);
        self.rename_extension_member(ObjectKind::SEQUENCE, old, new);
        Ok(())
    }
}

#[cfg(test)]
mod sequence_dependency_lifecycle_tests {
    //! Integration tests for sequence DDL, table changes, and frozen catalog layers.
    use std::path::Path;

    use crate::{
        context::{
            BaseParseContext, MutSourcePathWithSpan, ParseContext, SchemaFileContext,
            SequenceInfoRead, TableInfoRead, ViewInfoRead,
            dependency::{
                DependencyDropAnalysis, DependencyIdentity, DependencyKind, DependencyRemovalSource,
            },
        },
        names::{ColumnName, FullName, SchemaName, TableName},
        sem::{AlterTable, AnalysisError, SemAst, SequenceId, traversal::SemanticVisitor},
        test_helpers::{
            TestParseContext, ownership::apply_ownership_sql, schema_layer, serial, source_span,
        },
    };

    #[rstest::rstest]
    #[case::local(false)]
    #[case::frozen(true)]
    fn moved_sequence_ownership(#[case] frozen: bool) -> testresult::TestResult {
        use crate::{
            sem::OwnerSpecification,
            test_helpers::schema_creation::{apply, child},
        };
        let mut context = apply(
            serial::context(),
            "CREATE SCHEMA a; CREATE SCHEMA b; CREATE SCHEMA c;
             CREATE SEQUENCE a.ext;
             CREATE TABLE a.t (i serial, j integer GENERATED ALWAYS AS IDENTITY,
                 k integer, l bigint DEFAULT nextval('a.ext'));
             CREATE SEQUENCE a.owned OWNED BY a.t.k;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let table = context
            .get_table_impl(&FullName::with_schema("a", "t"))
            .unwrap()
            .id();
        let names = ["t_i_seq", "t_j_seq", "owned"].map(|name| FullName::with_schema("a", name));
        let originals = names
            .each_ref()
            .map(|name| context.get_sequence_impl(name).unwrap().clone());
        let external = context
            .get_sequence_impl(&FullName::with_schema("a", "ext"))
            .unwrap()
            .clone();
        context = apply(context, "ALTER TABLE a.t SET SCHEMA b")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(context.sequences_owned_by_table(table).len(), 3);
        let parent = if frozen {
            let parent = context.freeze();
            context = child(parent.clone());
            Some(parent)
        } else {
            None
        };
        context = apply(
            context,
            "CREATE SEQUENCE a.t_i_seq; CREATE SEQUENCE a.t_j_seq; CREATE SEQUENCE a.owned;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let replacements = names
            .each_ref()
            .map(|name| context.get_sequence_impl(name).unwrap().clone());
        let owner = OwnerSpecification::session_user();
        context.change_dependent_sequence_owners(
            &TableName::from(FullName::with_schema("b", "t")),
            &owner,
        );
        context = apply(context, "ALTER TABLE b.t RENAME COLUMN i TO renamed")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        for schema in ["b", "c"] {
            if schema == "c" {
                context = apply(context, "ALTER TABLE b.t SET SCHEMA c")?;
                assert!(context.problems().is_empty(), "{:?}", context.problems());
            }
            let owned = context.sequences_owned_by_table(table);
            assert_eq!(owned.len(), originals.len());
            for original in &originals {
                let (key, current) = context.get_sequence_by_id(original.id()).unwrap();
                assert_eq!(
                    key,
                    &original.name().replace_schema(&SchemaName::from(schema))
                );
                assert_eq!(current.name(), original.name());
                if original.name() == &names[0] {
                    assert_eq!(current.owning_column(), Some(&ColumnName::from("renamed")));
                } else {
                    assert_eq!(current.owning_column(), original.owning_column());
                }
                assert_eq!(current.owner(), Some(&owner));
                let listed = owned.iter().find(|s| s.id() == original.id()).unwrap();
                assert_eq!(listed.owner(), current.owner());
                if let Some(parent) = &parent {
                    let (key, previous) = parent.get_sequence_by_id(original.id()).unwrap();
                    assert_eq!(key.schema(), Some(&SchemaName::from("b")));
                    assert_eq!(previous.owner(), original.owner());
                }
            }
            for untouched in replacements.iter().chain([&external]) {
                let current = context.get_sequence_impl(untouched.name()).unwrap();
                assert_eq!(current.id(), untouched.id());
                assert_eq!(current.owner(), untouched.owner());
            }
        }
        Ok(())
    }

    #[test]
    fn moving_a_sequence_replaces_only_its_namespace() -> testresult::TestResult {
        use crate::test_helpers::schema_creation::{apply, child, postgres};
        let parent = postgres(
            "CREATE EXTENSION bundle;
            CREATE SCHEMA app;
            ALTER EXTENSION bundle ADD SCHEMA app;
            CREATE SEQUENCE app.counter;
            CREATE EXTENSION peer;
            ALTER EXTENSION peer ADD SEQUENCE app.counter;",
        )?
        .freeze();
        let old = FullName::with_schema("app", "counter");
        let new = FullName::with_schema("public", "counter");
        let id = parent.get_sequence_impl(&old).unwrap().id();
        let sequence = DependencyIdentity::Sequence(id);
        use crate::context::OwnershipInfoRead;
        let source =
            DependencyIdentity::Schema(OwnershipInfoRead::schema_id(&parent, "app").unwrap());
        let destination =
            DependencyIdentity::Schema(OwnershipInfoRead::schema_id(&parent, "public").unwrap());
        let peer = DependencyIdentity::Extension("peer".into());
        let moved = apply(
            child(parent.clone()),
            "ALTER SEQUENCE app.counter SET SCHEMA public",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert!(!moved.dependency_targets(&sequence).contains(&source));
        assert!(moved.dependency_targets(&sequence).contains(&destination));
        assert!(moved.dependency_targets(&sequence).contains(&peer));
        assert!(moved.dependency_targets(&peer).contains(&sequence));
        assert!(parent.dependency_targets(&sequence).contains(&source));
        let moved = moved.freeze();
        for sql in [
            "DROP EXTENSION bundle RESTRICT",
            "DROP EXTENSION bundle CASCADE",
        ] {
            let removed = apply(child(moved.clone()), sql)?;
            assert!(removed.problems().is_empty(), "{:?}", removed.problems());
            assert_eq!(removed.get_sequence_impl(&new).unwrap().id(), id);
        }
        Ok(())
    }

    #[test]
    fn generated_name_conflict_retains_rejected_table() -> testresult::TestResult {
        let pair = apply_ownership_sql(
            serial::context(),
            "CREATE TABLE items (
                id integer GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME items),
                s serial
            )",
        )?;
        let table = pair.ast().as_create_table().unwrap().clone();
        assert!(!table.declarations_can_apply());
        let mut context = pair.into_context();
        assert_eq!(context.problems()[0].code(), "conflicting_creation");
        let name = FullName::with_schema("public", "items");
        let serial = FullName::with_schema("public", "items_s_seq");
        assert!(context.get_table_impl(&name).is_none());
        assert!(context.get_sequence_impl(&name).is_none());
        assert!(context.get_sequence_impl(&serial).is_none());

        context.inner.problems.clear();
        let context = context.apply_create_table(&table)?;
        assert!(context.problems().is_empty());
        assert!(context.get_table_impl(&name).is_none());
        assert!(context.get_sequence_impl(&serial).is_none());
        let context = apply_ownership_sql(context, "CREATE TABLE items (s serial)")?.into_context();
        assert!(context.problems().is_empty());
        assert!(context.get_table_impl(&name).is_some());
        assert!(context.get_sequence_impl(&serial).is_some());
        Ok(())
    }

    #[test]
    fn cross_schema_identity_follows_the_existing_column() -> testresult::TestResult {
        let mut context = serial::context();
        for sql in [
            "CREATE SCHEMA other",
            "CREATE TABLE other.items (unused integer, id text)",
            "CREATE TABLE items (
                id integer GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME other.custom_seq),
                local_id integer GENERATED ALWAYS AS IDENTITY
            )",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        let remote = FullName::with_schema("other", "custom_seq");
        let local = FullName::with_schema("public", "items_local_id_seq");
        let owner = context
            .get_table_impl(&FullName::with_schema("other", "items"))
            .unwrap()
            .id();
        let sequence = context.get_sequence_impl(&remote).unwrap();
        let id = sequence.id();
        let column = ColumnName::from("id");
        assert!(sequence.is_identity_sequence());
        assert_eq!(sequence.owning_table_id(), Some(owner));
        assert_eq!(sequence.owning_column(), Some(&column));
        let edges = context.registered_dependents(&DependencyIdentity::TableColumn(owner, column));
        assert!(edges.iter().any(|edge| {
            edge.dependent() == &DependencyIdentity::Sequence(id)
                && edge.kind() == DependencyKind::Internal
        }));
        assert!(context.get_sequence_impl(&local).is_some());
        let context = apply_ownership_sql(context, "DROP TABLE items")?.into_context();
        assert!(context.get_sequence_impl(&local).is_none());
        assert_eq!(context.get_sequence_impl(&remote).unwrap().id(), id);
        let context = apply_ownership_sql(context, "DROP TABLE other.items")?.into_context();
        assert!(context.problems().is_empty());
        assert!(context.get_sequence_impl(&remote).is_none());
        Ok(())
    }

    #[test]
    fn view_identity_dependency_ends_with_the_view() -> testresult::TestResult {
        let mut context = serial::context();
        for sql in [
            "CREATE SCHEMA other",
            "CREATE VIEW other.items AS SELECT 0 AS unused, 1 AS id",
            "CREATE TABLE items (id integer GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME other.custom_seq))",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty());
        for sql in [
            "ALTER SEQUENCE other.custom_seq OWNED BY NONE",
            "DROP SEQUENCE other.custom_seq CASCADE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            [
                "alter_identity_sequence_ownership",
                "drop_identity_sequence"
            ]
        );
        let view = context
            .get_view_impl(&FullName::with_schema("other", "items"))
            .unwrap();
        let column = ColumnName::from("id");
        let target = DependencyIdentity::ViewColumn(view.id(), column.clone());
        let name = FullName::with_schema("other", "custom_seq");
        let sequence = DependencyIdentity::Sequence(context.get_sequence_impl(&name).unwrap().id());
        assert!(context.registered_dependents(&target).iter().any(|edge| {
            edge.dependent() == &sequence && edge.kind() == DependencyKind::Internal
        }));

        let context = apply_ownership_sql(context, "DROP VIEW other.items")?.into_context();
        assert_eq!(context.problems().len(), 2);
        assert!(context.get_sequence_impl(&name).is_none());
        assert!(context.registered_dependents(&target).is_empty());
        assert!(context.dependency_targets(&sequence).is_empty());
        let table = context
            .get_table_impl(&FullName::with_schema("public", "items"))
            .unwrap();
        assert!(table.get_column_def(&column).unwrap().has_identity());
        Ok(())
    }

    #[test]
    fn missing_cross_schema_owner_rejects_all_staged_sequences() -> testresult::TestResult {
        use crate::{
            ast::StatementNode,
            sem::{ConstraintNames, CreateTable},
            test_helpers::ownership::ownership_statement,
        };

        let mut context =
            apply_ownership_sql(serial::context(), "CREATE SCHEMA other")?.into_context();
        let StatementNode::Table(syntax) = ownership_statement(
            "CREATE TABLE items (
                s serial,
                id integer GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME other.custom_seq)
            )",
        )?
        else {
            panic!("CREATE TABLE");
        };
        context.begin_parameter_type_analysis();
        let table = CreateTable::from_ast_inner(
            &syntax,
            &mut context,
            &source_span(),
            &mut ConstraintNames::default(),
        )?;
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems[0].code(), "table_not_found");
        let table = context.finish_analysis(Ok(table))?;
        assert!(!table.declarations_can_apply());
        let remote = FullName::with_schema("other", "custom_seq");
        let rejected = table
            .staged_generated_sequences()
            .find(|seq| seq.name() == &remote)
            .unwrap();
        assert!(!rejected.can_apply());
        assert!(rejected.owning_table_id().is_none());
        assert!(context.problems().is_empty());
        let context = context.apply_create_table(&table)?;
        let name = FullName::with_schema("public", "items");
        assert!(context.get_table_impl(&name).is_none());
        assert!(context.get_sequence_impl(&remote).is_none());
        assert!(
            context
                .get_sequence_impl(&FullName::with_schema("public", "items_s_seq"))
                .is_none()
        );
        let context = apply_ownership_sql(context, "CREATE TABLE items (s serial)")?.into_context();
        assert!(context.problems().is_empty());
        assert!(context.get_table_impl(&name).is_some());
        Ok(())
    }

    #[test]
    fn identity_dependency_survives_column_rename_and_rejected_ddl() -> testresult::TestResult {
        let metadata = ::serde_json::from_value(::serde_json::json!({
            "engine": "PostgreSQL", "dialect": "postgres", "version": "18",
            "search_path": ["public"], "database-name": "identity_fixture",
        }))?;
        let mut inventory = TestParseContext::default().with_metadata(&metadata);
        inventory.set_search_path(&[SchemaName::from("public")]);
        serial::register_nextval(&mut inventory);
        let args = inventory.get_args().clone();
        let base = inventory.freeze();
        let mut context =
            SchemaFileContext::new(Path::new("identity.sql"), &base, &args, &metadata);
        context.set_source_path_with_span(&source_span());
        let parent = apply_ownership_sql(
            context,
            "CREATE TABLE items (
                id integer GENERATED ALWAYS AS IDENTITY (
                    SEQUENCE NAME identity_fixture.public.items_id_seq
                ),
                s serial
            )",
        )?
        .into_context()
        .freeze();
        let identity_name = FullName::with_schema("public", "items_id_seq");
        let serial_name = FullName::with_schema("public", "items_s_seq");
        let identity = parent.get_sequence_impl(&identity_name).unwrap();
        let table = identity.owning_table_id().unwrap();
        let identity_id = identity.id();
        let mut child = schema_layer(Path::new("identity.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        for sql in [
            "CREATE TABLE IF NOT EXISTS items (extra integer GENERATED ALWAYS AS IDENTITY)",
            "ALTER TABLE items RENAME COLUMN id TO renamed",
            "ALTER SEQUENCE items_id_seq OWNED BY NONE",
            "DROP SEQUENCE items_s_seq, items_id_seq CASCADE",
        ] {
            child = apply_ownership_sql(child, sql)?.into_context();
        }
        assert!(
            child
                .get_sequence_impl(&FullName::with_schema("public", "items_extra_seq"))
                .is_none()
        );
        let identity = child.get_sequence_impl(&identity_name).unwrap();
        assert_eq!(identity.id(), identity_id);
        assert!(identity.is_identity_sequence());
        assert_eq!(
            identity.owning_table_id().zip(identity.owning_column()),
            Some((table, &ColumnName::from("renamed")))
        );
        assert!(identity.alter_statements().is_empty());
        assert!(child.get_sequence_impl(&serial_name).is_some());
        let edges = child.registered_dependents(&DependencyIdentity::TableColumn(
            table,
            ColumnName::from("renamed"),
        ));
        assert!(edges.iter().any(|edge| {
            edge.dependent() == &DependencyIdentity::Sequence(identity_id)
                && edge.kind() == DependencyKind::Internal
        }));
        assert_eq!(
            parent
                .get_sequence_impl(&identity_name)
                .unwrap()
                .owning_column(),
            Some(&ColumnName::from("id")),
        );
        assert_eq!(
            child
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            [
                "alter_identity_sequence_ownership",
                "drop_identity_sequence"
            ],
        );
        Ok(())
    }

    #[test]
    fn sequence_schema_move_preserves_bindings_and_frozen_parent() -> testresult::TestResult {
        let mut parent = serial::context();
        for sql in [
            "CREATE SCHEMA destination",
            "CREATE SEQUENCE public.counter",
            "CREATE TABLE consumer (id bigint DEFAULT nextval('public.counter'::regclass))",
        ] {
            parent = apply_ownership_sql(parent, sql)?.into_context();
        }
        let parent = parent.freeze();
        let old = FullName::with_schema("public", "counter");
        let new = FullName::with_schema("destination", "counter");
        let before = parent.get_sequence_impl(&old).unwrap();
        let id = before.id();
        let consumer = FullName::with_schema("public", "consumer");
        let default = DependencyIdentity::ColumnDefault(
            parent.get_table_impl(&consumer).unwrap().id(),
            ColumnName::from("id"),
        );
        let mut child = schema_layer(Path::new("move.sql"), &parent);
        child.set_source_path_with_span(&source_span());

        let (rejected, child) =
            apply_ownership_sql(child, "ALTER SEQUENCE public.counter SET SCHEMA missing")?
                .into_parts();
        let SemAst::AlterSequence(rejected) = rejected else {
            panic!("expected ALTER SEQUENCE");
        };
        assert!(!rejected.schema_move().as_ref().unwrap().applicable());
        assert_eq!(child.get_sequence_by_id(id).unwrap().0, &old);
        assert_eq!(child.problems().len(), 1);

        let (moved, child) = apply_ownership_sql(
            child,
            "ALTER SEQUENCE public.counter SET SCHEMA destination",
        )?
        .into_parts();
        let SemAst::AlterSequence(moved) = moved else {
            panic!("expected ALTER SEQUENCE");
        };
        assert!(moved.schema_move().as_ref().unwrap().applicable());
        let (key, after) = child.get_sequence_by_id(id).unwrap();
        assert_eq!(key, &new);
        assert!(after.same_catalog_identity(before));
        assert_eq!(after.alter_statements().len(), 1);
        assert!(child.get_sequence_impl(&old).is_none());
        assert!(parent.get_sequence_impl(&new).is_none());
        assert_eq!(parent.get_sequence_by_id(id).unwrap().0, &old);
        assert_eq!(
            serial::sequence_targets(child.dependency_targets(&default)),
            &[DependencyIdentity::Sequence(id)]
        );

        let child = apply_ownership_sql(
            child,
            "ALTER SEQUENCE destination.counter SET SCHEMA destination",
        )?
        .into_context();
        assert_eq!(
            child
                .get_sequence_by_id(id)
                .unwrap()
                .1
                .alter_statements()
                .len(),
            1
        );
        assert_eq!(child.problems().len(), 1);
        Ok(())
    }

    #[test]
    fn catalog_preserves_and_removes_a_sequence_target() -> testresult::TestResult {
        let context = serial::context();
        let context =
            apply_ownership_sql(context, "CREATE TABLE items (id serial)")?.into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE TABLE consumers (extra bigint DEFAULT nextval('items_id_seq'::regclass))",
        )?
        .into_context();
        let initial_name = FullName::with_schema("public", "items_id_seq");
        let replacement = FullName::with_schema("public", "counter");
        let id = context.get_sequence_impl(&initial_name).unwrap().id();
        let target = DependencyIdentity::Sequence(id);
        let column = ColumnName::from("id");
        let table_name = FullName::with_schema("public", "items");
        let default = DependencyIdentity::ColumnDefault(
            context.get_table_impl(&table_name).unwrap().id(),
            column.clone(),
        );

        let base = context.freeze();
        let mut child = schema_layer(Path::new("rename.sql"), &base);
        child.set_source_path_with_span(&source_span());
        child = apply_ownership_sql(
            child,
            "ALTER SEQUENCE public.items_id_seq RENAME TO counter",
        )?
        .into_context();
        let renamed_base = child.freeze();
        let mut child = schema_layer(Path::new("alter.sql"), &renamed_base);
        child.set_source_path_with_span(&source_span());
        child = apply_ownership_sql(child, "ALTER TABLE items ADD COLUMN unrelated integer")?
            .into_context();
        assert!(std::ptr::eq(
            child.registered_dependents(&target),
            renamed_base.registered_dependents(&target),
        ));
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.get_sequence_by_id(id).unwrap().0, &replacement);
        assert_eq!(base.get_sequence_by_id(id).unwrap().0, &initial_name);
        assert!(child.get_sequence_impl(&initial_name).is_none());
        assert_eq!(
            serial::sequence_targets(child.dependency_targets(&default)),
            std::slice::from_ref(&target)
        );
        assert_eq!(
            child.registered_dependents(&target)[0].dependent(),
            &default
        );

        let items = child.get_table_impl(&table_name).unwrap();
        assert_eq!(
            child.serial_sequences_for_table(items)[0].name(),
            &replacement
        );
        let consumers = child
            .get_table_impl(&FullName::with_schema("public", "consumers"))
            .unwrap();
        let extra = consumers
            .find_column(&ColumnName::from("extra"), false)
            .unwrap();
        let mut references = SequenceReferences::default();
        extra.default_expression().unwrap().visit(&mut references)?;
        assert_eq!(references.0, [id]);

        let edges = DependencyDropAnalysis::default()
            .resolve(&child, target.clone(), true)?
            .unwrap();
        let source = AlterTable::new(&TableName::from(table_name.clone()), &[], &source_span());
        child.apply_dependency_removals(
            &edges,
            DependencyRemovalSource::from_alter_table(&source),
        )?;
        child.inner.catalog.clear_dependencies(&target);
        child.remove_sequence(id, DependencyRemovalSource::from_alter_table(&source))?;
        assert!(child.get_sequence_impl(&replacement).is_none());
        assert!(child.get_sequence_by_id(id).is_none());
        assert!(child.dependency_targets(&default).is_empty());
        assert!(
            child
                .get_table_impl(&table_name)
                .unwrap()
                .find_column(&column, false)
                .unwrap()
                .default_expression()
                .is_none()
        );
        assert_eq!(
            serial::sequence_targets(base.dependency_targets(&default)),
            std::slice::from_ref(&target)
        );
        Ok(())
    }

    #[derive(Default)]
    struct SequenceReferences(Vec<SequenceId>);

    impl SemanticVisitor for SequenceReferences {
        fn schema_sequence(&mut self, id: SequenceId) -> Result<(), AnalysisError> {
            self.0.push(id);
            Ok(())
        }
    }

    #[test]
    fn ownership_and_defaults_follow_effective_catalog_changes() -> testresult::TestResult {
        use DependencyIdentity::{ColumnDefault, Sequence, TableColumn};

        let base = serial::context().freeze();
        let mut context = schema_layer(Path::new("base.sql"), &base);
        context.set_source_path_with_span(&source_span());
        for sql in [
            "CREATE TABLE items (id serial, other integer)",
            "CREATE TABLE consumers (a bigint DEFAULT nextval('public.items_id_seq'::regclass), b bigint DEFAULT nextval('items_id_seq'), late bigint DEFAULT nextval('items_id_seq'::text))",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let items = FullName::with_schema("public", "items");
        let consumers = FullName::with_schema("public", "consumers");
        let sequence_name = FullName::with_schema("public", "items_id_seq");
        let sequence = Sequence(context.get_sequence_impl(&sequence_name).unwrap().id());
        let id = ColumnName::from("id");
        let items_id = context.get_table_impl(&items).unwrap().id();
        let consumers_id = context.get_table_impl(&consumers).unwrap().id();
        let source = TableColumn(items_id, id.clone());
        let own_default = ColumnDefault(items_id, id.clone());
        let external = ColumnDefault(consumers_id, ColumnName::from("a"));
        let implicit = ColumnDefault(consumers_id, ColumnName::from("b"));
        let late = ColumnDefault(consumers_id, ColumnName::from("late"));
        assert_eq!(
            context.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&context, "public").unwrap()
                ),
                source.clone()
            ]
        );
        assert_eq!(
            context.registered_dependents(&source)[0].kind(),
            DependencyKind::Owned
        );
        for dependent in [&own_default, &external, &implicit] {
            assert_eq!(
                serial::sequence_targets(context.dependency_targets(dependent)),
                std::slice::from_ref(&sequence)
            );
        }
        assert!(serial::sequence_targets(context.dependency_targets(&late)).is_empty());
        let inbound = context.registered_dependents(&sequence);
        assert_eq!(inbound.len(), 3);
        assert!(
            inbound
                .iter()
                .all(|edge| edge.kind() == DependencyKind::Normal)
        );
        assert!(
            DependencyDropAnalysis::default()
                .resolve(&context, sequence.clone(), false)?
                .is_none()
        );

        let base = context.freeze();
        let mut child = schema_layer(Path::new("child.sql"), &base);
        child.set_source_path_with_span(&source_span());
        child = apply_ownership_sql(child, "ALTER SEQUENCE items_id_seq OWNED BY items.missing")?
            .into_context();
        assert_eq!(child.problems().len(), 1);
        assert_eq!(
            child.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                ),
                source.clone()
            ]
        );
        for sql in [
            "ALTER SEQUENCE items_id_seq OWNED BY items.other",
            "ALTER TABLE items RENAME COLUMN other TO renamed",
            "ALTER TABLE items RENAME TO renamed_items",
            "ALTER TABLE consumers ALTER COLUMN a SET DEFAULT '42'",
        ] {
            child = apply_ownership_sql(child, sql)?.into_context();
        }
        assert_eq!(child.problems().len(), 1, "{:?}", child.problems());
        let renamed = FullName::with_schema("public", "renamed_items");
        let reassigned = TableColumn(items_id, ColumnName::from("renamed"));
        assert_eq!(
            child.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                ),
                reassigned.clone()
            ]
        );
        assert!(child.registered_dependents(&source).is_empty());
        assert!(child.dependency_targets(&external).is_empty());
        let renamed_default = ColumnDefault(items_id, id);
        assert_eq!(
            serial::sequence_targets(child.dependency_targets(&renamed_default)),
            std::slice::from_ref(&sequence)
        );
        assert_eq!(
            base.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&base, "public").unwrap()
                ),
                source.clone()
            ]
        );
        assert_eq!(
            serial::sequence_targets(base.dependency_targets(&external)),
            std::slice::from_ref(&sequence)
        );

        let mut detached = schema_layer(Path::new("detach.sql"), &base);
        detached.set_source_path_with_span(&source_span());
        let detached = apply_ownership_sql(detached, "ALTER SEQUENCE items_id_seq OWNED BY NONE")?
            .into_context();
        assert_eq!(
            detached.dependency_targets(&sequence),
            &[DependencyIdentity::Schema(
                crate::context::OwnershipInfoRead::schema_id(&detached, "public").unwrap()
            )]
        );
        assert_eq!(detached.registered_dependents(&sequence).len(), 3);

        let targets = [reassigned, renamed_default];
        assert!(
            DependencyDropAnalysis::default()
                .resolve_all(&child, &targets, false)?
                .is_err()
        );
        assert!(child.get_sequence_impl(&sequence_name).is_some());
        let edges = DependencyDropAnalysis::default()
            .resolve_all(&child, &targets, true)?
            .unwrap();
        let source = AlterTable::new(&TableName::from(renamed), &[], &source_span());
        child.apply_dependency_removals(
            &edges,
            DependencyRemovalSource::from_alter_table(&source),
        )?;
        for target in &targets {
            child.clear_dependencies(target);
        }
        assert!(child.get_sequence_impl(&sequence_name).is_none());
        assert!(child.registered_dependents(&sequence).is_empty());
        assert!(child.dependency_targets(&implicit).is_empty());
        assert!(
            child
                .get_table_impl(&consumers)
                .unwrap()
                .find_column(&ColumnName::from("b"), false)
                .unwrap()
                .default_expression()
                .is_none()
        );
        assert!(
            child
                .get_table_impl(&consumers)
                .unwrap()
                .find_column(&ColumnName::from("late"), false)
                .unwrap()
                .default_expression()
                .is_some()
        );
        assert!(base.get_sequence_impl(&sequence_name).is_some());
        Ok(())
    }
}
