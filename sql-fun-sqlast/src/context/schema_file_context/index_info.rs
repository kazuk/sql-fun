//! Catalog registration and removal of analyzed indexes.

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{Index, Table},
    context::{
        BaseParseContext, FrozenBaseContext, IndexInfoRead, OperatorInfoRead, OwnershipInfoRead,
        ParseContext, SchemaFileContext, TableInfoRead, TablespaceInfoRead, TablespaceInfoWrite,
        dependency::{
            DependencyIdentity, DependencyKind, DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::{
            dependency::OwnedIndex,
            layered_map::{Definition, IdentifiedDefinition},
        },
    },
    names::{ColumnName, FullName},
    sem::{
        AnalysisError, CastResolution, ColumnReferenceExpr, IndexElement, IndexId, MembershipExpr,
        OperatorIdentity, OwnershipIdentity, RemovalCause, SemScalarExpr, SemanticVisitor,
        SequenceId, SourcePathWithSpan, TableId, TypeCastExpr, TypeReference, ViewId,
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
    type Deletion = IndexDeletion;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.get_index_impl(key)
    }
}

impl IdentifiedDefinition<FullName> for Index {
    type Id = IndexId;
    fn identity(&self) -> IndexId {
        self.id()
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
        if self.dialect() == Dialect::sqlite() {
            self.register_sqlite_index_ownership(index)?;
        } else if self.dialect() == Dialect::postgres() {
            let temporary = index.target().table_id().is_some_and(|id| {
                self.get_table_by_id(id)
                    .is_some_and(|(_, table)| table.temporary())
            });
            let inherited = match index.partition_parent() {
                Some(parent) => self.relation_tablespace(&DependencyIdentity::Index(*parent)),
                None => None,
            };
            let declared = if inherited.is_some() {
                None
            } else {
                index.tablespace()
            };
            let placement = match index.placement() {
                Some(id) => id,
                None => {
                    let Some(id) = self.resolve_creation_tablespace(
                        declared,
                        temporary,
                        inherited,
                        index.target().is_partitioned(),
                    )?
                    else {
                        return Ok(());
                    };
                    id
                }
            };
            self.register_index_dependencies(index)?;
            self.place_relation(DependencyIdentity::Index(index.id()), placement);
        }
        self.inner.catalog.store_index(index);
        Ok(())
    }

    pub(super) fn store_updated_index(&mut self, index: &Index) -> Result<(), AnalysisError> {
        let identity = DependencyIdentity::Index(index.id());
        let placement = self.relation_tablespace(&identity);
        self.inner.catalog.clear_dependency_sources(&identity);
        if self.dialect() == Dialect::sqlite() {
            self.register_sqlite_index_ownership(index)?;
        } else if self.dialect() == Dialect::postgres() {
            self.register_index_dependencies(index)?;
        }
        if let Some(placement) = placement {
            self.place_relation(identity, placement);
        }
        self.inner.catalog.store_index(index);
        Ok(())
    }

    fn register_sqlite_index_ownership(&mut self, index: &Index) -> Result<(), AnalysisError> {
        let Some(id) = index.target().table_id() else {
            return AnalysisError::raise_unexpected_none("SQLite index target table ID");
        };
        let Some((_, table)) = self.get_table_by_id(id) else {
            return AnalysisError::raise_unexpected_none("SQLite index target table");
        };
        let mut references = SqliteIndexReferences {
            table,
            targets: Vec::new(),
        };
        index.visit_references(&mut references)?;
        let mut targets = references.targets;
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
        Ok(())
    }
}

#[cfg(test)]
#[cfg(feature = "sqlite")]
mod test_sqlite_index_registration {
    use crate::{
        catalog_objects::Index,
        context::{BaseParseContext, IndexInfoRead, TableInfoRead, dependency::DependencyIdentity},
        names::{AliasName, ColumnName, FullName, TableName},
        sem::{
            ColumnReferenceExpr, CreateIndex, IndexElement, IndexElementCollection,
            IndexElementWithOrder, SemScalarExpr, SortOrder, TableId,
        },
        test_helpers,
    };

    #[derive(Clone, Copy)]
    enum InvalidBinding {
        UnboundTarget,
        StaleTarget,
        MissingColumn,
        UnresolvedExpression,
        WrongOwner,
    }

    #[rstest::rstest]
    #[case::unbound_target(InvalidBinding::UnboundTarget, "SQLite index target table ID")]
    #[case::stale_target(InvalidBinding::StaleTarget, "SQLite index target table")]
    #[case::missing_column(
        InvalidBinding::MissingColumn,
        "SQLite index target table has no column named missing"
    )]
    #[case::unresolved_expression(
        InvalidBinding::UnresolvedExpression,
        "SQLite index requires a bound table column"
    )]
    #[case::wrong_owner(
        InvalidBinding::WrongOwner,
        "SQLite index column belongs to a different table"
    )]
    fn invalid_bindings_leave_no_index_or_edges(
        #[case] binding: InvalidBinding,
        #[case] error_message: &str,
    ) -> testresult::TestResult {
        let mut context =
            test_helpers::sqlite_schema(&["CREATE TABLE t(a,b)", "CREATE TABLE other(a,b)"])?;
        let table_name = FullName::with_schema("main", "t");
        let index_name = FullName::with_schema("main", "ix");
        let table = context.get_table_impl(&table_name).unwrap().id();
        let a = ColumnName::from("a");
        let missing = ColumnName::from("missing");
        let extra = match binding {
            InvalidBinding::UnresolvedExpression => IndexElement::from(
                &SemScalarExpr::column_reference(ColumnReferenceExpr::UndefinedColumn(missing)),
            ),
            InvalidBinding::WrongOwner => {
                let other = context
                    .get_table_impl(&FullName::with_schema("main", "other"))
                    .unwrap();
                let reference = ColumnReferenceExpr::table_column(
                    &AliasName::from("other"),
                    &a,
                    other.id(),
                    other.get_column_def(&a),
                    false,
                );
                IndexElement::from(&SemScalarExpr::column_reference(reference))
            }
            _ => IndexElement::from(&missing),
        };
        let mut keys = IndexElementCollection::from_column_names(&vec![a.clone()].into());
        keys.push(IndexElementWithOrder::new(&extra, SortOrder::Asc, &None));
        let declaration = CreateIndex::new(&index_name, &TableName::from(table_name), &keys);
        let declaration = match binding {
            InvalidBinding::UnboundTarget => declaration,
            InvalidBinding::StaleTarget => {
                declaration.with_bound_table(TableId::for_test(u64::MAX))
            }
            _ => declaration.with_bound_table(table),
        };
        let index = Index::from_create_index(declaration, &context);
        let error = context.store_created_index(&index).unwrap_err();
        assert!(error.to_string().ends_with(error_message), "{error}");
        assert!(context.get_index_impl(&index_name).is_none());
        assert!(context.get_index_by_id(index.id()).is_none());
        assert!(
            context
                .dependency_targets(&DependencyIdentity::Index(index.id()))
                .is_empty()
        );
        for target in [
            DependencyIdentity::Table(table),
            DependencyIdentity::TableColumn(table, a),
        ] {
            assert!(context.registered_dependents(&target).is_empty());
        }
        Ok(())
    }
}

impl SchemaFileContext {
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

struct SqliteIndexReferences<'a> {
    table: &'a Table,
    targets: Vec<DependencyIdentity>,
}

impl SemanticVisitor for SqliteIndexReferences<'_> {
    fn column_reference(&mut self, reference: &ColumnReferenceExpr) -> Result<(), AnalysisError> {
        if let Some(binding) = reference.table_column_reference()
            && binding.bound_column().is_some()
        {
            return Ok(());
        }
        Err(AnalysisError::unexpected_input_error(
            "SQLite index requires a bound table column",
        ))
    }

    fn schema_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        if id != self.table.id() {
            return Err(AnalysisError::unexpected_input_error(
                "SQLite index column belongs to a different table",
            ));
        }
        if let Some(definition) = self.table.find_column(column, true)
            && let Some(name) = definition.name()
        {
            let target = DependencyIdentity::TableColumn(id, name.clone());
            if !self.targets.contains(&target) {
                self.targets.push(target);
            }
            return Ok(());
        }
        Err(AnalysisError::unexpected_input_error(&format!(
            "SQLite index target table has no column named {column}"
        )))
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
        catalog_objects::TablespaceId,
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
            &[
                DependencyIdentity::Table(table_id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT),
            ]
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
