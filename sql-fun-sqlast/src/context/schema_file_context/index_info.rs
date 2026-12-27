//! Catalog registration and removal of analyzed indexes.

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::Index,
    context::{
        BaseParseContext, FrozenBaseContext, IndexInfoRead, OperatorInfoRead, OwnershipInfoRead,
        ParseContext, SchemaFileContext, TableInfoRead,
        dependency::{
            DependencyIdentity, DependencyKind, DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::{dependency::OwnedIndex, layered_map::Definition},
    },
    names::{ColumnName, FullName},
    sem::{
        AnalysisError, CastResolution, IndexElement, IndexId, MembershipExpr, OperatorIdentity,
        OwnershipIdentity, RemovalCause, SemScalarExpr, SemanticVisitor, SequenceId,
        SourcePathWithSpan, TableId, TypeCastExpr, TypeReference, ViewId,
    },
};
use std::{collections::HashSet, sync::Arc};

#[derive(Clone)]
pub(in crate::context) struct IndexDeletion {
    cause: RemovalCause,
    // Some causes carry only the statement kind.
    source: Option<SourcePathWithSpan>,
}

impl From<DependencyRemovalSource<'_>> for IndexDeletion {
    fn from(source: DependencyRemovalSource<'_>) -> Self {
        Self {
            cause: source.removal_cause(),
            source: source.source_span().cloned(),
        }
    }
}

impl std::fmt::Debug for IndexDeletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexDeletion")
            .field("cause", &self.cause)
            .field("source", &self.source)
            .finish()
    }
}

impl Definition<FullName> for Index {
    type Id = IndexId;
    type Deletion = IndexDeletion;

    fn identity(&self) -> IndexId {
        self.id()
    }

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.get_index_impl(key)
    }

    fn inherited_key(base: &FrozenBaseContext, id: IndexId) -> Option<&FullName> {
        base.index_name_by_id(id)
    }
}

impl SchemaFileContext {
    pub(super) fn remove_index(
        &mut self,
        id: IndexId,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, index)) = self.inner.catalog.indexes.by_id(id) else {
            return Ok(());
        };
        let name = name.clone();
        let table_id = index.target().table_id();
        let index = index.clone();
        if self
            .inner
            .catalog
            .indexes
            .remove(&name, index, source.into())
            .is_none()
        {
            return AnalysisError::raise_unexpected_input("missing index during removal");
        }
        if let Some(id) = table_id
            && let Some((key, table)) = self.get_table_by_id(id)
        {
            let mut table = table.clone();
            if table.clear_replica_identity_index(&name) {
                let key = key.clone();
                self.inner.catalog.store_table(&key, &table);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_index_removal {
    use crate::{
        context::{IndexInfoRead, ParseContext},
        names::FullName,
        sem::RemovalCause,
        test_helpers,
        test_helpers::{apply, apply_located_ownership_sql, schema_creation_child as child},
    };
    use std::path::Path;

    // Exercise SQLite registration, owner lookup and removal across catalog layers.
    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_table_drop_removes_inherited_indexes_and_edges() -> testresult::TestResult {
        use crate::{
            StringSpan,
            context::{
                BaseParseContext, MutSourcePathWithSpan, TableInfoRead,
                dependency::{DependencyIdentity, DependencyKind},
            },
            names::{ColumnName, TableName},
            sem::{
                CreateIndex, IndexElement, IndexElementCollection, IndexElementWithOrder,
                ScalarConstExpr, SemScalarExpr, SortOrder, SourcePathWithSpan,
            },
        };

        let table = FullName::with_schema("main", "t");
        let mut parent = test_helpers::sqlite_schema(&["CREATE TABLE t(a,b,c)"])?;
        let columns = IndexElementCollection::from_column_names(
            &vec![ColumnName::from("A"), ColumnName::from("b")].into(),
        );
        let mut constant = IndexElementCollection::default();
        constant.push(IndexElementWithOrder::new(
            &IndexElement::from(&SemScalarExpr::literal(&ScalarConstExpr::new_integer(1))),
            SortOrder::Asc,
            &None,
        ));
        let id = parent.get_table_impl(&table).unwrap().id();
        let cases = [
            (
                FullName::with_schema("main", "ix"),
                columns,
                vec![
                    DependencyIdentity::TableColumn(id, ColumnName::from("a")),
                    DependencyIdentity::TableColumn(id, ColumnName::from("b")),
                ],
            ),
            (
                FullName::with_schema("main", "ix_const"),
                constant,
                vec![DependencyIdentity::Table(id)],
            ),
        ];
        for (name, keys, _) in &cases {
            parent = parent.apply_create_index(&CreateIndex::new(
                name,
                &TableName::from(table.clone()),
                keys,
            ))?;
        }
        let owned = parent.indexes_for_table_id(id);
        assert_eq!(owned.len(), cases.len());
        for (name, _, _) in &cases {
            assert_eq!(owned.iter().filter(|index| index.name() == name).count(), 1);
        }

        let parent = parent.freeze();
        let mut context = test_helpers::child(&parent);
        let source = SourcePathWithSpan::new("sqlite-drop.sql", &StringSpan::new(3, 12));
        context.set_source_path_with_span(&source);
        let dropped = test_helpers::sqlite(context, "DROP TABLE t")?.into_context();
        assert!(dropped.get_table_by_id(id).is_none());
        assert!(parent.get_table_by_id(id).is_some());
        for (name, _, targets) in &cases {
            let index_id = parent.get_index_impl(name).unwrap().id();
            let identity = DependencyIdentity::Index(index_id);
            assert!(dropped.get_index_impl(name).is_none());
            assert!(dropped.get_index_by_id(index_id).is_none());
            assert!(parent.get_index_by_id(index_id).is_some());
            assert!(dropped.dependency_targets(&identity).is_empty());
            assert_eq!(parent.dependency_targets(&identity), targets);
            for target in targets {
                assert_eq!(
                    parent
                        .registered_dependents(target)
                        .iter()
                        .filter(|edge| {
                            edge.dependent() == &identity && edge.kind() == DependencyKind::Owned
                        })
                        .count(),
                    1
                );
                assert!(
                    dropped
                        .registered_dependents(target)
                        .iter()
                        .all(|edge| edge.dependent() != &identity)
                );
            }
            let (_, deletion) = dropped.inner.catalog.indexes.deleted(name).unwrap();
            let RemovalCause::Table(Some(location)) = &deletion.cause else {
                panic!("expected index removal to retain the table drop location");
            };
            assert_eq!(location.source_path(), source.source_path());
            assert_eq!(location.span().offset(), source.span().offset());
            assert_eq!(location.span().len(), source.span().len());
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::direct("DROP INDEX public.ix", true)]
    #[case::dependent("DROP TABLE public.items", false)]
    fn retains_initiating_statement(
        #[case] statement: &str,
        #[case] direct: bool,
    ) -> testresult::TestResult {
        let parent = apply(
            test_helpers::serial_context(),
            "CREATE TABLE public.items (id integer);
            CREATE INDEX ix ON public.items(id);
            ALTER INDEX public.ix SET (fillfactor = 80);",
        )?
        .freeze();
        let name = FullName::with_schema("public", "ix");
        let original = parent.get_index_impl(&name).unwrap();
        let sql = format!("-- remove\n{statement};");
        let dropped = apply_located_ownership_sql(child(parent.clone()), &sql, statement)?;
        let (removed, deletion) = dropped.inner.catalog.indexes.deleted(&name).unwrap();
        assert_eq!(removed.id(), original.id());
        assert_eq!(removed.applied_alter_locations().len(), 1);
        assert!(dropped.get_index_by_id(original.id()).is_none());
        let cause = match &deletion.cause {
            RemovalCause::Index(location) if direct => location,
            RemovalCause::Table(location) if !direct => location,
            other => panic!("unexpected removal cause {other:?}"),
        };
        for location in [cause.as_ref().unwrap(), deletion.source.as_ref().unwrap()] {
            assert_eq!(location.source_path(), Path::new("creation.sql"));
            assert_eq!(location.span().offset(), "-- remove\n".len());
            assert_eq!(location.span().len(), statement.len());
        }
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn store_created_index(&mut self, index: &Index) -> Result<(), AnalysisError> {
        if self.dialect() == Dialect::postgres() || self.dialect() == Dialect::sqlite() {
            self.register_index_dependencies(index)?;
        }
        self.inner.catalog.store_index(index);
        Ok(())
    }

    fn register_sqlite_index_ownership(&mut self, index: &Index, columns: Vec<DependencyIdentity>) {
        let Some(id) = index.target().table_id() else {
            return;
        };
        let Some((_, table)) = self.get_table_by_id(id) else {
            return;
        };
        let mut seen = HashSet::new();
        let mut targets: Vec<_> = columns
            .into_iter()
            .filter_map(|target| {
                let DependencyIdentity::TableColumn(owner, column) = target else {
                    return None;
                };
                if owner != id {
                    return None;
                }
                let name = table.find_column(&column, true)?.name().as_ref()?;
                Some(DependencyIdentity::TableColumn(id, name.clone()))
            })
            .filter(|target| seen.insert(target.clone()))
            .collect();
        if targets.is_empty() {
            targets.push(DependencyIdentity::Table(id));
        }
        let action = Arc::new(OwnedIndex::new(index.id()));
        for target in targets {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    DependencyIdentity::Index(index.id()),
                    DependencyKind::Owned,
                    action.clone(),
                ),
            );
        }
    }

    pub(super) fn register_partition_index(&mut self, index: &Index) {
        if let Some(parent) = index.partition_parent() {
            self.register_dependency(
                DependencyIdentity::Index(*parent),
                DependencyRegistration::new(
                    DependencyIdentity::Index(index.id()),
                    DependencyKind::Owned,
                    Arc::new(OwnedIndex::new(index.id())),
                ),
            );
        }
    }
    fn register_index_dependencies(&mut self, index: &Index) -> Result<(), AnalysisError> {
        let mut references = IndexReferences {
            context: self,
            columns: Vec::new(),
            external: Vec::new(),
            types: Vec::new(),
        };
        index.visit_references(&mut references)?;
        if self.dialect() == Dialect::sqlite() {
            self.register_sqlite_index_ownership(index, references.columns);
            return Ok(());
        }
        let owner = match (index.target().table_id(), index.owning_constraint()) {
            (Some(id), Some(name)) => Some(DependencyIdentity::Constraint(id, name.into())),
            _ => None,
        };
        let relation = if let Some(id) = index.target().table_id() {
            Some(DependencyIdentity::Table(id))
        } else {
            index.target().view_id().map(DependencyIdentity::View)
        };
        let index_identity = DependencyIdentity::Index(index.id());
        let action = Arc::new(OwnedIndex::new(index.id()));
        let types: Vec<_> = references
            .types
            .iter()
            .filter_map(|ty| self.inner.catalog.catalog_type_dependency(ty))
            .collect();
        let external = references.external;
        let has_simple_column =
            index
                .keys()
                .chain(index.includes())
                .any(|entry| match entry.element() {
                    IndexElement::ColumnName(_) | IndexElement::BoundColumn(_) => true,
                    IndexElement::Expr(expression) => is_simple_index_column(expression, self),
                });
        let automatic = if let Some(owner) = owner {
            // The constraint owns its index and carries the key-column dependencies.
            std::iter::once(owner).chain(relation).collect()
        } else {
            let mut columns = references.columns;
            if !has_simple_column {
                columns.extend(relation);
            }
            columns
        };
        self.register_index_methods(index);
        self.register_partition_index(index);
        let mut registered = HashSet::new();
        for target in automatic
            .into_iter()
            .filter(|target| registered.insert(target.clone()))
        {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    index_identity.clone(),
                    DependencyKind::Owned,
                    action.clone(),
                ),
            );
        }
        for target in external
            .into_iter()
            .chain(types)
            .filter(|target| registered.insert(target.clone()))
        {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    index_identity.clone(),
                    DependencyKind::Normal,
                    action.clone(),
                ),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod partition_indexes {
    use crate::{
        context::{IndexInfoRead, ParseContext},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };
    #[test]
    fn partition_index_drop_follows_attachment() -> testresult::TestResult {
        let frozen = test_helpers::schema(&[
            "CREATE TABLE p(i integer) PARTITION BY LIST(i)",
            "CREATE INDEX pi ON p(i)",
            "CREATE TABLE c(i integer)",
            "CREATE INDEX ci ON c(i)",
            "ALTER TABLE p ATTACH PARTITION c FOR VALUES IN (1)",
            "CREATE TABLE d PARTITION OF p FOR VALUES IN (2)",
        ])?
        .freeze();
        for detached in [false, true] {
            let mut child = test_helpers::child(&frozen);
            if detached {
                child =
                    apply_ownership_sql(child, "ALTER TABLE p DETACH PARTITION c")?.into_context();
            }
            let child = apply_ownership_sql(child, "DROP INDEX pi")?.into_context();
            for (index, exists) in [("pi", false), ("ci", detached), ("d_i_idx", false)] {
                let name = test_helpers::name(index);
                assert!(frozen.get_index_impl(&name).is_some());
                assert_eq!(child.get_index_impl(&name).is_some(), exists, "{index}");
            }
        }
        Ok(())
    }
}

// PostgreSQL strips top-level COLLATE and identity casts when classifying index attributes.
fn is_simple_index_column(expression: &SemScalarExpr, context: &SchemaFileContext) -> bool {
    match expression {
        SemScalarExpr::ColumnRef(_) => true,
        SemScalarExpr::Collate(collate) => is_simple_index_column(collate.argument(), context),
        SemScalarExpr::TypeCast(cast) => {
            let (argument, target) = cast.projection_operand();
            argument
                .get_type()
                .is_some_and(|source| context.same_catalog_type(&source, target))
                && is_simple_index_column(argument, context)
        }
        _ => false,
    }
}

struct IndexReferences<'a> {
    context: &'a SchemaFileContext,
    columns: Vec<DependencyIdentity>,
    external: Vec<DependencyIdentity>,
    types: Vec<TypeReference>,
}

impl IndexReferences<'_> {
    fn register_operator_reference(&mut self, identity: &OperatorIdentity) {
        if !self.context.operator_is_system_required(identity) {
            self.external.push(DependencyIdentity::operator(identity));
        }
    }
}

impl SemanticVisitor for IndexReferences<'_> {
    fn walk_source_column_values(&self) -> bool {
        false
    }

    fn walk_whole_row_fields(&self) -> bool {
        false
    }

    fn schema_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        self.columns
            .push(DependencyIdentity::TableColumn(id, column.clone()));
        Ok(())
    }

    fn schema_view_column(&mut self, id: ViewId, column: &ColumnName) -> Result<(), AnalysisError> {
        self.columns
            .push(DependencyIdentity::ViewColumn(id, column.clone()));
        Ok(())
    }

    fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
        self.types.push(reference.clone());
        Ok(())
    }

    fn schema_index(&mut self, id: IndexId) -> Result<(), AnalysisError> {
        self.external.push(DependencyIdentity::Index(id));
        Ok(())
    }

    fn schema_sequence(&mut self, id: SequenceId) -> Result<(), AnalysisError> {
        self.external.push(DependencyIdentity::Sequence(id));
        Ok(())
    }

    fn operator_overload(&mut self, operator: &OperatorIdentity) {
        self.register_operator_reference(operator);
    }

    fn membership(&mut self, value: &MembershipExpr) -> Result<(), AnalysisError> {
        for identity in value
            .comparisons()
            .iter()
            .filter_map(|comparison| comparison.expression()?.operator_declaration())
        {
            self.register_operator_reference(identity);
        }
        Ok(())
    }

    fn expression(&mut self, expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        if let Some(name) = expression.function_dependency()
            && let Some(call) = expression.as_function_call()
            && let Some(overload) = call.overload()
        {
            let identity = OwnershipIdentity::with_arguments(
                ObjectKind::FUNCTION,
                name,
                &overload.declaration_arguments(),
            );
            if name
                .schema()
                .is_none_or(|schema| schema.as_str() != "pg_catalog")
                || self
                    .context
                    .exact_routine_definition(&identity)
                    .is_some_and(|definition| definition.source().is_some())
            {
                self.external
                    .push(DependencyIdentity::Routine(Arc::new(identity)));
            }
        }
        let conversion = match expression {
            SemScalarExpr::TypeCast(cast) => {
                let (argument, target) = cast.projection_operand();
                TypeCastExpr::resolved_conversion(self.context, argument, target)
            }
            SemScalarExpr::ImplicitCast(cast) => {
                let (argument, target) = cast.projection_operand();
                if let Some(source) = argument.get_type() {
                    self.context.get_implicit_cast(&source, target)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(conversion) = conversion
            && let Some(identity) = conversion.schema_function()
        {
            self.external
                .push(DependencyIdentity::Routine(identity.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_index_dependencies {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, IndexInfoRead, ParseContext, SequenceInfoRead, TableInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{ColumnName, FullName},
        sem::{OwnershipIdentity, PgBuiltInType},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[test]
    fn retained_index_edges_follow_column_and_index_renames_and_function_drop()
    -> testresult::TestResult {
        let mut context = test_helpers::schema(&[
            "CREATE TABLE public.items(id integer, extra integer, flag integer)",
            "CREATE FUNCTION public.index_key(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE FUNCTION public.index_key() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
            "CREATE INDEX idx_expr ON public.items (public.index_key(id)) INCLUDE (extra) WHERE flag IS NOT NULL",
            "CREATE INDEX idx_const ON public.items ((1))",
        ])?;
        let table = FullName::with_schema("public", "items");
        let table_id = context.get_table_impl(&table).unwrap().id();
        let original = FullName::with_schema("public", "idx_expr");
        let constant = DependencyIdentity::Index(
            context
                .get_index_impl(&FullName::with_schema("public", "idx_const"))
                .unwrap()
                .id(),
        );
        assert_eq!(
            context.dependency_targets(&constant),
            &[DependencyIdentity::Table(table_id)]
        );
        for sql in [
            "ALTER TABLE public.items RENAME COLUMN flag TO active",
            "ALTER INDEX public.idx_expr RENAME TO idx_active",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let index = FullName::with_schema("public", "idx_active");
        let identity = DependencyIdentity::Index(context.get_index_impl(&index).unwrap().id());
        for column in ["id", "extra", "active"] {
            let target = DependencyIdentity::TableColumn(table_id, ColumnName::from(column));
            assert!(context.direct_dependents(&target).iter().any(|edge| {
                edge.dependent() == &identity && edge.kind() == DependencyKind::Owned
            }));
        }
        assert!(context.get_index_impl(&original).is_none());
        assert!(
            context
                .dependency_targets(&identity)
                .iter()
                .all(|target| !matches!(target, DependencyIdentity::Table(_)))
        );
        let function = FullName::with_schema("public", "index_key");
        let routine = DependencyIdentity::Routine(
            OwnershipIdentity::with_arguments(
                ObjectKind::FUNCTION,
                &function,
                &[Some(PgBuiltInType::int4())],
            )
            .into(),
        );
        assert!(
            context
                .direct_dependencies(&identity)
                .iter()
                .any(|edge| edge.target() == &routine && edge.kind() == DependencyKind::Normal)
        );
        let parent = context.freeze();
        let rejected = apply_ownership_sql(
            test_helpers::child(&parent),
            "DROP FUNCTION public.index_key(integer) RESTRICT",
        )?;
        assert!(
            rejected
                .context()
                .problems()
                .iter()
                .any(|problem| problem.code() == "drop_function_dependency")
        );
        assert!(rejected.context().get_index_impl(&index).is_some());
        let child = apply_ownership_sql(
            test_helpers::child(&parent),
            "DROP FUNCTION public.index_key(integer) CASCADE",
        )?
        .into_context();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_index_impl(&index).is_none());
        assert!(child.dependency_targets(&identity).is_empty());
        assert!(child.registered_dependents(&routine).is_empty());
        assert!(parent.get_index_impl(&index).is_some());
        Ok(())
    }
    #[test]
    fn regclass_dependencies_follow_the_original_index() -> testresult::TestResult {
        use crate::{context::ViewInfoRead, test_helpers};

        let parent = test_helpers::apply(
            test_helpers::serial_context(),
            "CREATE TABLE public.items (id integer);
             CREATE INDEX ix ON public.items (id);
             CREATE VIEW public.v AS SELECT 'public.ix'::regclass AS target;
             CREATE INDEX expr ON public.items (('public.ix'::regclass));",
        )?
        .freeze();
        let name = FullName::with_schema("public", "ix");
        let original = parent.get_index_impl(&name).unwrap().id();
        let view = parent
            .get_view_impl(&FullName::with_schema("public", "v"))
            .unwrap();
        let expr = parent
            .get_index_impl(&FullName::with_schema("public", "expr"))
            .unwrap();
        let mut child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER INDEX public.ix RENAME TO renamed;
             CREATE INDEX ix ON public.items (id);",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let replacement = child.get_index_impl(&name).unwrap().id();
        assert_ne!(replacement, original);
        let renamed = FullName::with_schema("public", "renamed");
        let moved = FullName::with_schema("archive", "renamed");
        let index = child.get_index_by_id(original).unwrap();
        assert_eq!(index.name(), &renamed);
        let updated = index.clone().with_name(&moved);
        child.apply_index_rename(&renamed, &updated)?;
        assert_eq!(child.get_index_by_id(original).unwrap().name(), &moved);
        assert_eq!(parent.get_index_by_id(original).unwrap().name(), &name);
        for owner in [
            DependencyIdentity::View(view.id()),
            DependencyIdentity::Index(expr.id()),
        ] {
            let targets = child.dependency_targets(&owner);
            assert!(targets.contains(&DependencyIdentity::Index(original)));
            assert!(!targets.contains(&DependencyIdentity::Index(replacement)));
        }
        Ok(())
    }

    #[test]
    fn sequence_reference_survives_rename_and_name_reuse() -> testresult::TestResult {
        let original = FullName::with_schema("public", "original");
        let renamed = FullName::with_schema("public", "renamed");
        let index = FullName::with_schema("public", "seq_idx");
        let parent = test_helpers::apply(
            test_helpers::serial_context(),
            "CREATE TABLE public.items (id integer);
             CREATE SEQUENCE public.original;
             CREATE INDEX seq_idx ON public.items (('public.original'::regclass));",
        )?
        .freeze();
        let identity = DependencyIdentity::Index(parent.get_index_impl(&index).unwrap().id());
        let id = parent.get_sequence_impl(&original).unwrap().id();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SEQUENCE public.original RENAME TO renamed;
             CREATE SEQUENCE public.original;
             DROP SEQUENCE public.original RESTRICT;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(child.get_sequence_by_id(id).unwrap().0, &renamed);
        assert!(
            child
                .dependency_targets(&identity)
                .contains(&DependencyIdentity::Sequence(id))
        );

        let child = test_helpers::apply(child, "DROP SEQUENCE public.renamed CASCADE;")?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_index_impl(&index).is_none());
        assert!(parent.get_index_impl(&index).is_some());
        Ok(())
    }
}
