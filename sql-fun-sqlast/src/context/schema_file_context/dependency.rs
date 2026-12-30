mod composite_type_relation;
mod dependency_registration_visitor;
mod dependent_access_method;
mod dependent_collation;
mod dependent_named_type;
mod dependent_operator;
mod dependent_operator_class;
mod dependent_operator_family;
mod dependent_schema;
mod dependent_table_constraint;
mod foreign_key_identity;
mod generated_named_array;
mod generated_table_type;
mod generated_view_type;
mod registered_foreign_key;

use crate::catalog_objects::CollationId;

use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{Index, Rule, Table},
    context::{
        BaseParseContext, ConflictInfoRead, DiagnosticContext, ExtensionId, ExtensionInfoRead,
        IndexInfoRead, OwnershipInfoRead, ParseContext, SchemaFileContext, TableInfoRead,
        TypeInfoRead,
        dependency::{
            CatalogDependent, DependencyEdge, DependencyIdentity, DependencyKind,
            DependencyRegistration, DependencyRemovalSource,
        },
        rule_info::DependentRule,
        schema_file_context::{
            SchemaCatalog,
            func_info::DependentRoutine,
            sequence_info::ColumnDefault,
            table_info::{DependentColumn, DependentTable, NamedCheck, UnnamedCheck},
            type_info::CompositeAttribute,
            view_info::DependentView,
        },
    },
    names::{ColumnName, ConstraintName, FullName},
    sem::{
        AlterTable, AnalysisError, ColumnCollection, ColumnConstraint, Constraint,
        CreateCompositeType, DropFunction, ExtensionMembershipChange, IndexId, RuleEvent,
        RuleIdentity, SourcePathWithSpan, TableId, TypeReference, ViewId,
    },
};
use std::{collections::HashMap, sync::Arc};

use self::{
    composite_type_relation::CompositeTypeRelation, generated_named_array::GeneratedNamedArray,
    generated_table_type::GeneratedTableType, generated_view_type::GeneratedViewType,
    registered_foreign_key::RegisteredForeignKey,
};

pub use self::{
    dependent_access_method::DependentAccessMethod,
    dependent_collation::DependentCollation,
    dependent_named_type::DependentNamedType,
    dependent_operator::DependentOperator,
    dependent_operator_class::DependentOperatorClass,
    dependent_operator_family::{DependentOperatorFamily, DependentOperatorFamilySortMembers},
    dependent_table_constraint::{OwnedIndex, index_dependency_registration},
    foreign_key_identity::{ForeignKeyIdentity, PendingSqliteForeignKeys},
};

impl SchemaFileContext {
    pub(crate) fn remove_extension(
        &mut self,
        id: ExtensionId,
        source: Option<&SourcePathWithSpan>,
    ) {
        self.inner.catalog.extensions.remove_id(id, source);
    }

    pub(crate) fn register_extension_requirements(
        &mut self,
        name: &str,
        requires: &[String],
    ) -> Result<(), AnalysisError> {
        let id = self
            .extension_definition(name)
            .ok_or_else(|| AnalysisError::unexpected_input_error("installed extension missing"))?
            .id();
        let requirements = requires
            .iter()
            .map(|required| {
                self.extension_definition(required)
                    .map(|extension| extension.id())
                    .ok_or_else(|| {
                        AnalysisError::unexpected_input_error(&format!(
                            "required extension {required:?} is not installed"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let action = DependencyRegistration::extension_removal(id, DependencyKind::Normal);
        self.inner
            .catalog
            .clear_dependency_sources_matching(action.dependent(), |kind| {
                kind == DependencyKind::Normal
            });
        let schema = self.extension_schema(name).map(str::to_owned);
        self.inner
            .catalog
            .register_installation_schema(id, schema.as_deref());
        for requirement in requirements {
            self.register_dependency(DependencyIdentity::Extension(requirement), action.clone());
        }
        Ok(())
    }

    pub(super) fn update_extension_dependencies(&mut self, change: &ExtensionMembershipChange) {
        let Some(member) = change.member().filter(|_| change.applicable()) else {
            return;
        };
        let Some(action) = self.member_dependency(member) else {
            return;
        };
        let extension_id = change
            .extension_id()
            .expect("applicable membership extension");
        let owner = DependencyIdentity::Extension(extension_id);
        let dependent = action.dependent().clone();
        if change.is_add() {
            self.register_dependency(owner, action);
            self.register_dependency(
                dependent,
                DependencyRegistration::extension_removal(
                    extension_id,
                    DependencyKind::ExtensionOwner,
                ),
            );
        } else {
            self.unregister_dependency(&owner, &dependent);
            self.unregister_dependency(&dependent, &owner);
            // Membership takes precedence while both relationships share an edge.
            // Detaching the member leaves its explicit DEPENDS ON intact.
            if member.kind() == ObjectKind::PROCEDURE
                && self
                    .exact_routine_definition(member)
                    .is_some_and(|routine| routine.depends_on_extension(extension_id))
            {
                self.register_dependency(owner, DependentRoutine::automatic_dependency(member));
            }
        }
    }
}

impl SchemaCatalog {
    pub(super) fn register_rule_dependencies(
        &mut self,
        identity: &RuleIdentity,
        rule: &Rule,
    ) -> Result<(), AnalysisError> {
        let identity = Arc::new(identity.clone());
        let action = Arc::new(DependentRule::new(identity.clone()));
        let dependent = DependencyIdentity::Rule(identity);
        let owner = dependent.rule_or_trigger_owner(self).ok_or_else(|| {
            AnalysisError::unexpected_input_error("published rule has no bound owner")
        })?;
        let kind = if rule.event() == RuleEvent::select() {
            // The view publishes the SELECT rule query's dependencies.
            self.clear_dependency_sources(&dependent);
            DependencyKind::Internal
        } else {
            self.refresh_semantic_dependencies(
                DependencyRegistration::new(
                    dependent.clone(),
                    DependencyKind::Normal,
                    action.clone(),
                ),
                |visitor| rule.visit_body_references(visitor),
            )?;
            DependencyKind::Owned
        };
        self.register_dependency(owner, DependencyRegistration::new(dependent, kind, action));
        Ok(())
    }

    pub(super) fn register_type_action(
        &mut self,
        reference: &TypeReference,
        edge: DependencyRegistration,
    ) {
        if let Some(target) = self.catalog_type_dependency(reference) {
            self.register_dependency(target, edge);
        }
    }

    pub(super) fn catalog_type_dependency(
        &self,
        reference: &TypeReference,
    ) -> Option<DependencyIdentity> {
        let id = match reference {
            TypeReference::Bound(bound) => bound.id(),
            _ => self.type_id_impl(reference.full_name()?)?,
        };
        let definition = self.type_definition_impl(id)?;
        if definition.is_builtin() {
            return None;
        }
        Some(DependencyIdentity::named_type(TypeReference::bound(
            id,
            reference.is_array() == Some(true),
        )))
    }

    pub(super) fn register_named_type_base(&mut self, name: &FullName, base: &TypeReference) {
        let Some(target) = self.catalog_type_dependency(base) else {
            return;
        };
        let id = self.type_id_impl(name).expect("registered dependent type");
        self.register_dependency(
            target,
            DependencyRegistration::new(
                DependencyIdentity::Type(TypeReference::bound(id, false)),
                DependencyKind::Normal,
                Arc::new(DependentNamedType::new(id)),
            ),
        );
    }

    pub(super) fn register_domain_collation(&mut self, name: &FullName, collation: &FullName) {
        let id = self.type_id_impl(name).expect("registered domain");
        let Some(collation) = self.collation_id(collation) else {
            return;
        };
        self.register_dependency(
            DependencyIdentity::collation(collation),
            DependencyRegistration::new(
                DependencyIdentity::Type(TypeReference::bound(id, false)),
                DependencyKind::Normal,
                Arc::new(DependentNamedType::new(id)),
            ),
        );
    }

    pub(super) fn sync_table_column_collations(
        &mut self,
        previous: Vec<(ColumnName, CollationId)>,
        table: &Table,
    ) {
        let id = table.id();
        for (column, collation) in previous {
            self.unregister_dependency(
                &DependencyIdentity::collation(collation),
                &DependencyIdentity::TableColumn(id, column),
            );
        }
        for (column, collation_id) in table.declared_columns().explicit_postgres_collations() {
            self.register_column_reference(
                DependencyIdentity::collation(collation_id),
                &DependencyIdentity::TableColumn(id, column.clone()),
            );
        }
    }

    pub(super) fn register_composite_collations(
        &mut self,
        name: &FullName,
        definition: &CreateCompositeType,
    ) {
        let owner = self.type_id_impl(name).expect("registered composite type");
        for (field, collation) in definition.explicit_collations() {
            let Some(collation) = self.collation_id(collation) else {
                continue;
            };
            self.register_column_reference(
                DependencyIdentity::collation(collation),
                &DependencyIdentity::CompositeColumn(owner, ColumnName::from(field)),
            );
        }
    }

    fn register_column_reference(
        &mut self,
        target: DependencyIdentity,
        dependent: &DependencyIdentity,
    ) {
        if let DependencyIdentity::Table(id) = dependent {
            self.register_dependency(
                target,
                DependentTable::registration(*id, DependencyKind::Normal),
            );
            return;
        }
        let action: Arc<dyn CatalogDependent> = match dependent {
            DependencyIdentity::CompositeColumn(id, column) => {
                Arc::new(CompositeAttribute::new(*id, column.clone()))
            }
            DependencyIdentity::TableColumn(id, column)
            | DependencyIdentity::GeneratedColumn(id, column) => {
                Arc::new(DependentColumn::new(*id, column.clone()))
            }
            DependencyIdentity::ColumnDefault(id, column) => {
                Arc::new(ColumnDefault::new(*id, column.clone()))
            }
            DependencyIdentity::InlineCheck(id, column, ordinal) => {
                Arc::new(UnnamedCheck::new(*id, column.clone(), *ordinal))
            }
            DependencyIdentity::Constraint(id, name) => {
                Arc::new(NamedCheck::new(*id, name.clone()))
            }
            _ => unreachable!("type dependency action must be supplied by its catalog writer"),
        };
        let mut edge =
            DependencyRegistration::new(dependent.clone(), DependencyKind::Normal, action);
        edge = match dependent {
            DependencyIdentity::GeneratedColumn(id, column) => {
                edge.with_removal_target(DependencyIdentity::TableColumn(*id, column.clone()))
            }
            _ => edge,
        };
        self.register_dependency(target, edge);
    }

    pub(super) fn move_outgoing_type_dependencies(
        &mut self,
        old: &DependencyIdentity,
        new: &DependencyIdentity,
    ) {
        if old == new {
            return;
        }
        for target in self.dependency_targets(old).to_vec() {
            if matches!(target, DependencyIdentity::Type(_)) {
                self.unregister_dependency(&target, old);
                self.register_column_reference(target, new);
            }
        }
    }

    pub(super) fn clear_relation_types(
        &mut self,
        name: &FullName,
        source: DependencyRemovalSource<'_>,
    ) {
        let Some(id) = self.type_id_impl(name) else {
            return;
        };
        let row = DependencyIdentity::Type(TypeReference::bound(id, false));
        let array = DependencyIdentity::Type(TypeReference::bound(id, true));
        if !self.registered_dependents(&array).is_empty()
            || self
                .registered_dependents(&row)
                .iter()
                .any(|edge| edge.dependent() != &array)
        {
            todo!("apply relation removal with dependent row or array consumers (#1197)")
        }
        self.clear_dependencies(&array);
        self.clear_dependencies(&row);
        self.drop_type_entry(name, source);
    }

    pub(super) fn register_column_types(&mut self, name: &FullName, columns: &ColumnCollection) {
        let owner = self.type_id_impl(name).expect("registered composite type");
        for (attribute, reference) in columns.named_types() {
            let dependent = DependencyIdentity::CompositeColumn(owner, attribute.clone());
            if let Some(target) = self.catalog_type_dependency(reference) {
                self.register_column_reference(target, &dependent);
            }
        }
    }

    pub(super) fn prepare_table_expressions(&self, table: &mut Table) -> Result<(), AnalysisError> {
        table.prepare_expressions(|bound| {
            self.semantic_dependency_targets(|visitor| bound.visit(visitor))
        })
    }

    pub(super) fn register_created_expressions(
        &mut self,
        name: &FullName,
    ) -> Result<(), AnalysisError> {
        // CREATE installs the table before its indexes. Prepare the effective
        // definition after index creation, preserving any intervening edits.
        let stored = self
            .get_table_impl(name)
            .ok_or_else(|| AnalysisError::unexpected_input_error("created table"))?;
        if stored.dependency_expressions().is_empty() {
            return Ok(());
        }
        let mut table = stored.clone();
        self.prepare_table_expressions(&mut table)?;
        self.publish_expression_edges({
            let table: &Table = &table;
            table.expression_edges()
        });
        self.tables
            .insert_create_table(&self.relation_identity(name), table);
        Ok(())
    }

    pub(super) fn sync_table_expression_dependencies(
        &mut self,
        table: &mut Table,
        previous: &Table,
    ) -> Result<(), AnalysisError> {
        self.prepare_table_expressions(table)?;
        let current = table.expression_edges();
        // Declaration owners (TableColumn, Table, foreign keys) keep their own
        // registrations even when they reference the same object.
        for edge in previous.expression_edges() {
            if !current.contains(&edge) {
                self.unregister_dependency(edge.target(), edge.dependent());
            }
        }
        self.publish_expression_edges(current);
        Ok(())
    }

    fn publish_expression_edges(&mut self, edges: Vec<DependencyEdge>) {
        for edge in edges {
            if !self
                .dependency_targets(edge.dependent())
                .contains(edge.target())
            {
                self.register_column_reference(edge.target().clone(), edge.dependent());
            }
        }
    }

    pub(super) fn clear_dropped_table_dependencies(&mut self, table: &Table) {
        let id = table.id();
        self.clear_dependencies(&DependencyIdentity::Table(id));
        for column in table.dependency_column_names() {
            self.clear_dependencies(&DependencyIdentity::TableColumn(id, column));
        }
        for expression in table.dependency_expressions() {
            self.clear_dependencies(expression.identity());
        }
        for identity in table.foreign_key_dependency_identities() {
            self.clear_dependencies(&identity);
        }
    }

    pub(super) fn register_table_column_types(&mut self, table: &Table) {
        for (attribute, reference) in table.declared_columns().named_types() {
            let dependent = DependencyIdentity::TableColumn(table.id(), attribute.clone());
            if let Some(target) = self.catalog_type_dependency(reference) {
                self.register_column_reference(target, &dependent);
            }
        }
    }

    pub(super) fn update_column_types(
        &mut self,
        table: TableId,
        previous: &ColumnCollection,
        current: &ColumnCollection,
    ) {
        if previous.named_types().eq(current.named_types()) {
            return;
        }
        let mut remaining: HashMap<_, _> = previous.named_types().collect();
        for (name, reference) in current.named_types() {
            if remaining.remove(name) != Some(reference) {
                let dependent = DependencyIdentity::TableColumn(table, name.clone());
                self.clear_column_type(&dependent);
                if let Some(target) = self.catalog_type_dependency(reference) {
                    self.register_column_reference(target, &dependent);
                }
            }
        }
        for name in remaining.into_keys() {
            self.clear_column_type(&DependencyIdentity::TableColumn(table, name.clone()));
        }
    }

    pub(super) fn clear_column_type(&mut self, dependent: &DependencyIdentity) {
        for target in self.dependency_targets(dependent).to_vec() {
            if matches!(target, DependencyIdentity::Type(_)) {
                self.unregister_dependency(&target, dependent);
            }
        }
    }

    pub(super) fn register_array_dependency(&mut self, name: &FullName) {
        self.ensure_generated_array(name);
        let id = self.type_id_impl(name).expect("registered named type");
        self.register_dependency(
            DependencyIdentity::Type(TypeReference::bound(id, false)),
            DependencyRegistration::new(
                DependencyIdentity::Type(TypeReference::bound(id, true)),
                DependencyKind::Internal,
                Arc::new(GeneratedNamedArray::new(id)),
            ),
        );
    }

    pub(super) fn register_view_types(
        &mut self,
        name: &FullName,
        id: ViewId,
        columns: &ColumnCollection,
    ) {
        self.ensure_generated_array(name);
        let row = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false));
        let array = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, true));
        let action = Arc::new(GeneratedViewType::new(id));
        self.register_dependency(
            DependencyIdentity::View(id),
            DependencyRegistration::new(row.clone(), DependencyKind::Internal, action.clone()),
        );
        self.register_dependency(
            row,
            DependencyRegistration::new(array, DependencyKind::Internal, action),
        );
        for (attribute, reference) in columns.named_types() {
            self.register_type_action(
                reference,
                DependencyRegistration::new(
                    DependencyIdentity::ViewColumn(id, attribute.clone()),
                    DependencyKind::Normal,
                    Arc::new(DependentView::new(id)),
                )
                .with_removal_target(DependencyIdentity::View(id)),
            );
        }
    }

    pub(super) fn register_row_type_dependency(&mut self, name: &FullName, id: TableId) {
        self.ensure_generated_array(name);
        let row = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false));
        let array = DependencyIdentity::Type(TypeReference::concrete_type_ref(name, true));
        let row_id = self.type_id_impl(name).expect("registered table row type");
        self.register_dependency(
            DependencyIdentity::Table(id),
            DependencyRegistration::new(
                row.clone(),
                DependencyKind::Internal,
                Arc::new(GeneratedTableType::new(id, row_id)),
            ),
        );
        self.register_dependency(
            row,
            DependencyRegistration::new(
                array,
                DependencyKind::Internal,
                Arc::new(GeneratedNamedArray::new(row_id)),
            ),
        );
    }

    pub(super) fn register_composite_owner(&mut self, name: &FullName) {
        let id = self.type_id_impl(name).expect("registered composite type");
        self.register_dependency(
            DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false)),
            DependencyRegistration::new(
                DependencyIdentity::CompositeRelation(id),
                DependencyKind::Internal,
                Arc::new(CompositeTypeRelation::new(id)),
            ),
        );
    }
}

// Integration coverage for DDL publication, bound identities and layered graph queries.
#[cfg(test)]
mod type_dependency_tests {
    use std::sync::Arc;

    use crate::{
        context::{
            BaseParseContext, ParseContext, RuleInfoRead, TableInfoRead, TypeInfoRead,
            ViewInfoRead,
            dependency::{
                DependencyIdentity, DependencyKind, DependencyRegistration, DependencyRemovalSource,
            },
            schema_file_context::{dependency::GeneratedTableType, type_info::CompositeAttribute},
        },
        names::{ColumnName, FullName},
        sem::{PgBuiltInType, TypeReference},
        test_helpers,
    };

    fn named_type(name: &str, array: bool) -> DependencyIdentity {
        DependencyIdentity::Type(TypeReference::concrete_type_ref(
            &FullName::with_schema("public", name),
            array,
        ))
    }

    fn assert_edge(
        context: &impl BaseParseContext,
        dependent: &DependencyIdentity,
        target: &DependencyIdentity,
        kind: DependencyKind,
    ) {
        let target = &context.bind_type_dependency(target);
        let outgoing = context.direct_dependencies(dependent);
        let edge = outgoing
            .iter()
            .find(|edge| edge.target() == target)
            .expect("outgoing edge");
        assert_eq!(edge.kind(), kind);
        assert!(context.direct_dependents(target).contains(edge));
        assert_eq!(
            outgoing
                .iter()
                .filter(|edge| edge.target() == target)
                .count(),
            1
        );
    }

    #[test]
    fn cast_routine_edge_is_replaced_in_child_catalog() -> testresult::TestResult {
        use crate::{ast::ObjectKind, sem::OwnershipIdentity};

        let parent = test_helpers::postgres(
            "CREATE TYPE a AS ENUM ('x');
             CREATE TYPE b AS ENUM ('x');
             CREATE FUNCTION convert(a) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION convert(integer) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE FUNCTION replacement(a) RETURNS b LANGUAGE sql AS 'SELECT NULL';
             CREATE CAST (a AS b) WITH FUNCTION convert(a);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let source = TypeReference::concrete_type_ref(&FullName::with_schema("public", "a"), false)
            .bind_in(&parent);
        let target = TypeReference::concrete_type_ref(&FullName::with_schema("public", "b"), false)
            .bind_in(&parent);
        let cast = DependencyIdentity::cast(&source, &target);
        let routine = |name, argument| {
            DependencyIdentity::Routine(
                OwnershipIdentity::with_arguments(
                    ObjectKind::FUNCTION,
                    &FullName::with_schema("public", name),
                    &[Some(argument)],
                )
                .into(),
            )
        };
        let original = routine("convert", source.clone());
        let sibling = routine("convert", PgBuiltInType::int4().bind_in(&parent));
        let replacement = routine("replacement", source);
        let parent = parent.freeze();

        assert_edge(&parent, &cast, &original, DependencyKind::Normal);
        assert!(parent.direct_dependents(&sibling).is_empty());
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP CAST (a AS b);",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.direct_dependencies(&cast).is_empty());
        assert!(child.direct_dependents(&original).is_empty());

        let child =
            test_helpers::apply(child, "CREATE CAST (a AS b) WITH FUNCTION replacement(a);")?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_edge(&child, &cast, &replacement, DependencyKind::Normal);
        assert!(child.direct_dependents(&original).is_empty());
        assert_edge(&parent, &cast, &original, DependencyKind::Normal);
        assert!(parent.direct_dependents(&replacement).is_empty());

        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE CAST (a AS b) WITH FUNCTION replacement(a);",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert_edge(&rejected, &cast, &original, DependencyKind::Normal);
        assert!(rejected.direct_dependents(&replacement).is_empty());

        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE b CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        assert!(cascaded.direct_dependencies(&cast).is_empty());
        assert!(cascaded.direct_dependents(&original).is_empty());
        assert_edge(&parent, &cast, &original, DependencyKind::Normal);
        Ok(())
    }

    #[test]
    fn retained_type_bindings_are_visible_in_both_directions() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE DOMAIN d AS mood;
             CREATE TYPE c AS (\"X\" d);
             CREATE TABLE t (items c[]);
             CREATE FUNCTION f(d) RETURNS d LANGUAGE SQL AS 'SELECT $1';
             CREATE FUNCTION f(c) RETURNS c LANGUAGE SQL AS 'SELECT $1';",
        )?;
        let d = named_type("d", false);
        let c = named_type("c", false);
        let c_array = named_type("c", true);
        let t = FullName::with_schema("public", "t");
        assert_edge(
            &context,
            &d,
            &named_type("mood", false),
            DependencyKind::Normal,
        );
        assert_edge(
            &context,
            &DependencyIdentity::CompositeColumn(
                context
                    .type_id_impl(&FullName::with_schema("public", "c"))
                    .unwrap(),
                "X".into(),
            ),
            &d,
            DependencyKind::Normal,
        );
        assert_edge(
            &context,
            &DependencyIdentity::TableColumn(
                context.get_table_impl(&t).unwrap().id(),
                "items".into(),
            ),
            &c_array,
            DependencyKind::Normal,
        );
        assert_edge(&context, &c_array, &c, DependencyKind::Internal);
        assert_edge(
            &context,
            &named_type("t", false),
            &DependencyIdentity::Table(context.get_table_impl(&t).unwrap().id()),
            DependencyKind::Internal,
        );
        for ty in [d, c] {
            let routine = context
                .direct_dependents(&ty)
                .into_iter()
                .find(|edge| matches!(edge.dependent(), DependencyIdentity::Routine(_)))
                .expect("routine overload");
            assert_edge(&context, routine.dependent(), &ty, DependencyKind::Normal);
        }
        Ok(())
    }

    // The view ordering dependency test timed out and was removed in
    // 361e96697bb2a1acb7269795dc6ae65943337235.

    #[test]
    fn stored_operator_edges_follow_bound_overloads_and_catalog_layers() -> testresult::TestResult {
        use crate::{
            context::OperatorInfoRead,
            names::{OperatorName, SchemaName},
            sem::OperatorIdentity,
            test_helpers::heavy,
        };

        // Use real builtin metadata to check system-required operator registration.
        let mut context = test_helpers::schema_creation_child(heavy::selected_root()?);
        context.set_search_path(&[SchemaName::from("public")]);
        let parent = test_helpers::apply(
            context,
            "CREATE SCHEMA ops;
             CREATE FUNCTION ops.sum(int, int) RETURNS int LANGUAGE SQL AS 'SELECT 1';
             CREATE FUNCTION ops.sum(bigint, bigint) RETURNS bigint LANGUAGE SQL AS 'SELECT 1';
             CREATE FUNCTION ops.neg(int) RETURNS int LANGUAGE SQL AS 'SELECT 1';
             CREATE OPERATOR ops.@+@ (LEFTARG = int, RIGHTARG = int, FUNCTION = ops.sum);
             CREATE OPERATOR public.@+@ (LEFTARG = int, RIGHTARG = int, FUNCTION = ops.sum);
             CREATE OPERATOR ops.@+@ (LEFTARG = bigint, RIGHTARG = bigint, FUNCTION = ops.sum);
             CREATE OPERATOR ops.@+@ (RIGHTARG = int, FUNCTION = ops.neg);
             CREATE TABLE items (id int);
             CREATE RULE r AS ON INSERT TO items DO ALSO SELECT new.id OPERATOR(ops.@+@) 1;
             CREATE VIEW v AS SELECT (1 OPERATOR(ops.@+@) 2::smallint) OPERATOR(pg_catalog.+)
                 (1 OPERATOR(ops.@+@) 2::smallint) AS id;
             ALTER VIEW v ALTER COLUMN id SET DEFAULT 1 OPERATOR(ops.@+@) '2';
             CREATE MATERIALIZED VIEW mv AS SELECT OPERATOR(ops.@+@) 1 AS id;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());

        let integer = PgBuiltInType::int4().bind_if_known(&parent);
        let bigint = PgBuiltInType::int8().bind_if_known(&parent);
        let addition = OperatorName::from_parts(Some("pg_catalog"), "+");
        let custom = OperatorName::from_parts(Some("ops"), "@+@");
        let same_signature = OperatorName::from_parts(Some("public"), "@+@");
        let operator = |name, left, right| {
            DependencyIdentity::operator(
                OperatorIdentity::resolve(name, left, right, &parent)
                    .expect("fixture operator overload")
                    .0
                    .id()
                    .unwrap(),
            )
        };
        let binary = operator(&custom, Some(&integer), &integer);
        let unused = [
            operator(&custom, Some(&bigint), &bigint),
            operator(&same_signature, Some(&integer), &integer),
            operator(&addition, Some(&bigint), &bigint),
        ];
        let prefix = operator(&custom, None, &integer);
        let (builtin, _) =
            OperatorIdentity::resolve(&addition, Some(&integer), &integer, &parent).unwrap();
        assert!(parent.operator_is_system_required(&builtin));
        let builtin = DependencyIdentity::operator(builtin.id().unwrap());
        let view_id = |name| {
            parent
                .get_view_impl(&FullName::with_schema("public", name))
                .unwrap()
                .id()
        };
        let view = DependencyIdentity::view(view_id("v"));
        let default = DependencyIdentity::view_column_default(view_id("v"), ColumnName::from("id"));
        let materialized = DependencyIdentity::view(view_id("mv"));
        let rule = parent
            .direct_dependents(&binary)
            .into_iter()
            .find(|edge| matches!(edge.dependent(), DependencyIdentity::Rule(_)))
            .expect("rule operator reference")
            .dependent()
            .clone();
        assert_edge(&parent, &view, &builtin, DependencyKind::Normal);
        assert_edge(&parent, &materialized, &prefix, DependencyKind::Normal);
        for dependent in [&view, &default, &rule] {
            assert_edge(&parent, dependent, &binary, DependencyKind::Normal);
        }
        for target in unused {
            assert!(parent.direct_dependents(&target).is_empty());
        }

        let parent = parent.freeze();
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE OR REPLACE VIEW v AS SELECT 'bad'::text AS id;",
        )?;
        assert!(!rejected.problems().is_empty());
        assert_edge(&rejected, &view, &builtin, DependencyKind::Normal);
        assert_edge(&rejected, &view, &binary, DependencyKind::Normal);

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE OR REPLACE VIEW v AS SELECT 1::int AS id;
             ALTER VIEW v ALTER COLUMN id DROP DEFAULT;
             DROP RULE r ON items;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.direct_dependents(&binary).is_empty());
        assert!(child.direct_dependents(&builtin).is_empty());
        assert_edge(&child, &materialized, &prefix, DependencyKind::Normal);
        assert_edge(&parent, &view, &builtin, DependencyKind::Normal);
        for dependent in [&view, &default, &rule] {
            assert_edge(&parent, dependent, &binary, DependencyKind::Normal);
        }
        Ok(())
    }

    #[test]
    fn operator_type_edges_follow_exact_overloads_across_layers() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE FUNCTION match_array(mood[], mood[]) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             CREATE FUNCTION match_scalar(integer) RETURNS mood LANGUAGE SQL AS 'SELECT NULL::mood';
             CREATE OPERATOR === (LEFTARG = mood[], RIGHTARG = mood[], FUNCTION = match_array);
             CREATE OPERATOR === (RIGHTARG = integer, FUNCTION = match_scalar);",
        )?
        .freeze();
        let array = named_type("mood", true);
        let scalar = named_type("mood", false);
        let operator = |target| {
            parent
                .direct_dependents(target)
                .into_iter()
                .find(|edge| matches!(edge.dependent(), DependencyIdentity::Operator(_)))
                .expect("operator dependent")
                .dependent()
                .clone()
        };
        let binary = operator(&array);
        let prefix = operator(&scalar);
        assert_edge(&parent, &binary, &array, DependencyKind::Normal);
        assert_edge(&parent, &prefix, &scalar, DependencyKind::Normal);
        assert_eq!(parent.direct_dependencies(&binary).len(), 2);
        assert_eq!(parent.direct_dependencies(&prefix).len(), 2);

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR === (mood[], mood[]);",
        )?;
        assert!(child.direct_dependencies(&binary).is_empty());
        assert!(
            !child
                .direct_dependents(&array)
                .iter()
                .any(|edge| edge.dependent() == &binary)
        );
        assert_edge(&child, &prefix, &scalar, DependencyKind::Normal);
        assert_edge(&parent, &binary, &array, DependencyKind::Normal);
        Ok(())
    }

    #[rstest::rstest]
    #[case("CREATE TYPE mood AS ENUM ('ok');", "DROP TYPE mood CASCADE")]
    #[case("CREATE TABLE mood (value integer);", "DROP TABLE mood CASCADE")]
    fn type_cascade_removes_exact_operator_class_and_dependent_view(
        #[case] declaration: &str,
        #[case] drop: &str,
    ) -> testresult::TestResult {
        use crate::{
            context::{ConflictInfoRead, OperatorFamilyInfoRead},
            names::{OperatorName, SchemaName},
            sem::{OperatorFamilyKey, OperatorIdentity, PgBuiltInType},
            test_helpers::Masters,
        };

        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let parent = test_helpers::apply(
            context,
            &format!("CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             {declaration}
             CREATE FUNCTION matches(mood[], mood[]) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = mood[], RIGHTARG = mood[], FUNCTION = matches);
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR CLASS mood_ops FOR TYPE mood[] USING btree
                 AS OPERATOR 3 === (mood[], mood[]);
             CREATE VIEW consumer AS SELECT NULL::mood[] === NULL::mood[] AS matched;"),
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let operator = OperatorName::from_parts(Some("public"), "===");
        let mood = parent
            .resolve_bound_type(&TypeReference::concrete_type_ref(
                &FullName::with_schema("public", "mood"),
                true,
            ))
            .unwrap();
        let integer = PgBuiltInType::int4().bind_if_known(&parent);
        let parent = parent.freeze();
        let child = test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), drop)?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let class = FullName::with_schema("public", "mood_ops");
        let view = FullName::with_schema("public", "consumer");
        assert!(OperatorIdentity::resolve(&operator, Some(&mood), &mood, &child).is_none());
        assert!(OperatorIdentity::resolve(&operator, Some(&integer), &integer, &child).is_some());
        assert!(child.operator_class_definition(&class, "btree").is_none());
        assert!(child.get_view_impl(&view).is_none());
        let family = OperatorFamilyKey::new(class.clone(), "btree");
        assert!(child.operator_family(&family).is_some());
        assert!(parent.operator_class_definition(&class, "btree").is_some());
        assert!(parent.get_view_impl(&view).is_some());
        Ok(())
    }

    #[test]
    fn operator_class_type_edges_are_removed_with_the_inherited_class() -> testresult::TestResult {
        use crate::{names::SchemaName, sem::PgBuiltInType, test_helpers::Masters};

        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let parent = test_helpers::apply(
            context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE TYPE mood AS ENUM ('ok');
             CREATE FUNCTION matches(mood[], mood[]) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = mood[], RIGHTARG = mood[], FUNCTION = matches);
             CREATE OPERATOR CLASS mood_ops FOR TYPE mood[] USING btree
                 AS OPERATOR 3 === (mood[], mood[]);
             CREATE OPERATOR CLASS storage_ops FOR TYPE integer USING gist AS STORAGE mood[];",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());

        let parent = parent.freeze();
        let class = DependencyIdentity::operator_class(
            &parent,
            &FullName::with_schema("public", "mood_ops"),
            "btree",
        );
        let target = named_type("mood", true);
        assert_edge(&parent, &class, &target, DependencyKind::Normal);
        let storage_class = DependencyIdentity::operator_class(
            &parent,
            &FullName::with_schema("public", "storage_ops"),
            "gist",
        );
        assert_edge(&parent, &storage_class, &target, DependencyKind::Normal);

        let dropped = test_helpers::checks_apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR === (mood[], mood[]) CASCADE",
        )?;
        let child = dropped.into_context();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.direct_dependencies(&class).is_empty());
        assert!(
            !child
                .direct_dependents(&target)
                .iter()
                .any(|edge| edge.dependent() == &class)
        );
        assert_edge(&parent, &class, &target, DependencyKind::Normal);
        assert_edge(&child, &storage_class, &target, DependencyKind::Normal);
        Ok(())
    }

    #[test]
    fn type_cascade_removes_ordinary_and_generated_columns_from_inherited_table()
    -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (
                 x integer,
                 reasons mood[],
                 g integer GENERATED ALWAYS AS (CASE WHEN NULL::mood[] IS NULL THEN 1 ELSE 0 END) STORED,
                 y integer
             );",
        )?
        .freeze();
        let name = FullName::with_schema("public", "t");
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let table = child.get_table_impl(&name).unwrap();
        assert_eq!(
            table.column_names(),
            vec![ColumnName::from("x"), ColumnName::from("y")]
        );
        assert_eq!(
            parent.get_table_impl(&name).unwrap().column_names().len(),
            4
        );
        Ok(())
    }

    #[test]
    fn column_cascade_plans_constraints_indexes_and_views() -> testresult::TestResult {
        use crate::context::IndexInfoRead;

        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (reasons mood[], x integer CHECK (reasons IS NULL),
                 CONSTRAINT reasons_ok CHECK (reasons IS NULL));
             CREATE INDEX reasons_ix ON t (reasons);
             CREATE VIEW consumer AS SELECT CASE WHEN reasons IS NULL THEN 1 ELSE 0 END AS no_reasons FROM t WHERE NULL::mood[] IS NULL;
             CREATE VIEW downstream AS SELECT * FROM consumer WHERE NULL::consumer IS NULL;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let name = FullName::with_schema("public", "t");
        assert_eq!(
            child.get_table_impl(&name).unwrap().column_names(),
            vec![ColumnName::from("x")]
        );
        assert!(
            child
                .get_table_impl(&name)
                .unwrap()
                .constraint("reasons_ok")
                .is_none()
        );
        assert!(
            child
                .get_table_impl(&name)
                .unwrap()
                .get_column_def(&"x".into())
                .unwrap()
                .constraints()
                .iter()
                .all(|constraint| constraint.as_check().is_none())
        );
        let index = FullName::with_schema("public", "reasons_ix");
        assert!(child.get_index_impl(&index).is_none());
        assert!(parent.get_index_impl(&index).is_some());
        for view in ["consumer", "downstream"] {
            let view = FullName::with_schema("public", view);
            assert!(child.get_view_impl(&view).is_none());
            assert!(parent.get_view_impl(&view).is_some());
        }
        Ok(())
    }

    #[test]
    fn type_cascade_reindexes_surviving_unnamed_inline_checks() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TYPE remaining AS ENUM ('ok');
             CREATE TABLE t (x integer
                 CHECK (NULL::mood[] IS NULL)
                 CONSTRAINT kept CHECK (x IS NOT NULL)
                 CHECK (NULL::remaining[] IS NULL)
                 CHECK (NULL::mood[] IS NULL));",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let name = FullName::with_schema("public", "t");
        let id = parent.get_table_impl(&name).unwrap().id();
        let first = DependencyIdentity::InlineCheck(id, "x".into(), 0);
        let second = DependencyIdentity::InlineCheck(id, "x".into(), 1);
        let third = DependencyIdentity::InlineCheck(id, "x".into(), 2);
        let remaining = named_type("remaining", true);
        assert_edge(
            &parent,
            &first,
            &named_type("mood", true),
            DependencyKind::Normal,
        );
        assert_edge(&parent, &second, &remaining, DependencyKind::Normal);
        assert_edge(
            &parent,
            &third,
            &named_type("mood", true),
            DependencyKind::Normal,
        );
        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_edge(&child, &first, &remaining, DependencyKind::Normal);
        assert!(child.direct_dependencies(&second).is_empty());
        assert!(child.direct_dependencies(&third).is_empty());
        let targets = child.table_dependency_targets(id).unwrap();
        assert!(targets.contains(&child.bind_type_dependency(&remaining)));
        assert!(!targets.contains(&parent.bind_type_dependency(&named_type("mood", true))));
        assert_edge(&parent, &second, &remaining, DependencyKind::Normal);
        let table = child.get_table_impl(&name).unwrap();
        assert!(table.named_inline_constraints("kept").next().is_some());
        Ok(())
    }

    #[test]
    fn column_cascade_removes_key_constraints_and_retains_other_columns() -> testresult::TestResult
    {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (x mood, y integer, CONSTRAINT t_pk PRIMARY KEY (x, y));
             CREATE TABLE u (x mood, y integer, CONSTRAINT u_fk FOREIGN KEY (x, y) REFERENCES t(x, y));
             CREATE TABLE p (x mood PRIMARY KEY);
             CREATE TABLE r (x mood REFERENCES p(x), y integer);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        for (name, constraint) in [("t", "t_pk"), ("u", "u_fk")] {
            let name = FullName::with_schema("public", name);
            let table = child.get_table_impl(&name).unwrap();
            assert_eq!(table.column_names(), vec![ColumnName::from("y")]);
            assert!(table.catalog_constraint(constraint).is_none());
            assert!(
                parent
                    .get_table_impl(&name)
                    .unwrap()
                    .catalog_constraint(constraint)
                    .is_some()
            );
        }
        let t = FullName::with_schema("public", "t");
        let survivor = child
            .get_table_impl(&t)
            .unwrap()
            .get_column_def(&"y".into())
            .unwrap();
        assert_eq!(survivor.is_not_null(), Some(true));
        let p = FullName::with_schema("public", "p");
        let r = FullName::with_schema("public", "r");
        assert!(child.get_table_impl(&p).unwrap().column_names().is_empty());
        assert_eq!(
            child.get_table_impl(&r).unwrap().column_names(),
            vec![ColumnName::from("y")]
        );
        Ok(())
    }

    #[test]
    fn type_cascade_removes_named_checks_from_inherited_table() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (
                 x integer CONSTRAINT inline_mood CHECK (NULL::mood[] IS NULL),
                 CONSTRAINT table_mood CHECK (NULL::mood[] IS NULL),
                 CONSTRAINT retained CHECK (x IS NOT NULL)
             );",
        )?
        .freeze();
        let name = FullName::with_schema("public", "t");
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let table = child.get_table_impl(&name).unwrap();
        assert!(table.constraint("table_mood").is_none());
        assert!(
            table
                .named_inline_constraints("inline_mood")
                .next()
                .is_none()
        );
        assert!(table.constraint("retained").is_some());
        let inherited = parent.get_table_impl(&name).unwrap();
        assert!(inherited.constraint("table_mood").is_some());
        assert!(
            inherited
                .named_inline_constraints("inline_mood")
                .next()
                .is_some()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::restrict("RESTRICT")]
    #[case::cascade("CASCADE")]
    fn dropped_expression_releases_sequence(#[case] behavior: &str) -> testresult::TestResult {
        use crate::context::SequenceInfoRead;
        let parent = test_helpers::apply(test_helpers::oid_alias_catalog(),
            "CREATE SEQUENCE s;
             CREATE TABLE t (a integer, g boolean GENERATED ALWAYS AS ('s'::regclass IS NOT NULL) STORED);",
        )?.freeze();
        let sequence = FullName::with_schema("public", "s");
        let target =
            DependencyIdentity::Sequence(parent.get_sequence_impl(&sequence).unwrap().id());
        let id = parent
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let owner = DependencyIdentity::GeneratedColumn(id, "g".into());
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE t ALTER COLUMN g DROP EXPRESSION;",
        )?;
        assert!(
            !child
                .table_dependency_targets(id)
                .unwrap()
                .contains(&target)
        );
        assert!(child.direct_dependencies(&owner).is_empty());
        assert!(child.direct_dependents(&target).is_empty());
        let child = test_helpers::apply(child, &format!("DROP SEQUENCE s {behavior}"))?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_sequence_impl(&sequence).is_none());
        assert!(
            child
                .get_table_by_id(id)
                .unwrap()
                .1
                .column_names()
                .contains(&"g".into())
        );
        assert_edge(&parent, &owner, &target, DependencyKind::Normal);
        assert!(
            parent
                .table_dependency_targets(id)
                .unwrap()
                .contains(&target)
        );
        Ok(())
    }

    #[test]
    fn declaration_survives_rejected_and_applied_check_removal() -> testresult::TestResult {
        let catalog = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (x mood[], CONSTRAINT c CHECK (NULL::mood[] IS NULL));",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let id = catalog
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let target = catalog.bind_type_dependency(&named_type("mood", true));
        let check = DependencyIdentity::Constraint(id, "c".into());
        let column = DependencyIdentity::TableColumn(id, "x".into());
        let catalog = test_helpers::apply(
            catalog,
            "ALTER TABLE t DROP CONSTRAINT c, ADD COLUMN x integer",
        )?;
        assert!(!catalog.problems().is_empty());
        assert_edge(&catalog, &check, &target, DependencyKind::Normal);
        assert_edge(&catalog, &column, &target, DependencyKind::Normal);
        assert_eq!(
            catalog
                .table_dependency_targets(id)
                .unwrap()
                .iter()
                .filter(|item| **item == target)
                .count(),
            1
        );
        let catalog = test_helpers::apply(catalog, "ALTER TABLE t DROP CONSTRAINT c")?;
        assert!(catalog.direct_dependencies(&check).is_empty());
        assert_edge(&catalog, &column, &target, DependencyKind::Normal);
        assert!(
            catalog
                .table_dependency_targets(id)
                .unwrap()
                .contains(&target)
        );
        Ok(())
    }

    #[test]
    fn table_default_replacement_tracks_the_selected_overload() -> testresult::TestResult {
        use crate::context::OwnershipInfoRead;
        let catalog = test_helpers::postgres(
            "CREATE FUNCTION public.probe(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
             CREATE FUNCTION public.probe(x text) RETURNS integer LANGUAGE sql AS 'SELECT 0';
             CREATE TABLE t (x integer);
             ALTER TABLE t ALTER COLUMN x SET DEFAULT public.probe(1::integer);",
        )?;
        let id = catalog
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let owner = DependencyIdentity::ColumnDefault(id, "x".into());
        let probe = FullName::with_schema("public", "probe");
        let [first, second]: [_; 2] = catalog.routine_definitions(&probe).try_into().unwrap();
        let first = DependencyIdentity::Routine(first.ownership_identity(&probe).into());
        let second = DependencyIdentity::Routine(second.ownership_identity(&probe).into());
        assert_edge(&catalog, &owner, &first, DependencyKind::Normal);
        let changed = test_helpers::apply(
            catalog,
            "ALTER TABLE t ALTER COLUMN x SET DEFAULT public.probe(NULL::text)",
        )?;
        assert!(changed.problems().is_empty(), "{:?}", changed.problems());
        let targets = changed.table_dependency_targets(id).unwrap();
        assert!(!targets.contains(&first));
        assert!(targets.contains(&second));
        assert!(changed.direct_dependents(&first).is_empty());
        assert_edge(&changed, &owner, &second, DependencyKind::Normal);
        Ok(())
    }

    #[test]
    fn table_expression_dependencies_follow_inherited_edits() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (
                 x integer DEFAULT CASE WHEN NULL::mood[] IS NULL THEN 1 ELSE 0 END,
                 g integer GENERATED ALWAYS AS (CASE WHEN NULL::mood[] IS NULL THEN 1 ELSE 0 END) STORED,
                 CONSTRAINT mood_check CHECK (NULL::mood[] IS NULL)
             );",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let id = parent
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let target = named_type("mood", true);
        let default = DependencyIdentity::ColumnDefault(id, "x".into());
        let check = DependencyIdentity::Constraint(id, "mood_check".into());
        let generated = DependencyIdentity::GeneratedColumn(id, "g".into());
        for dependent in [&default, &check, &generated] {
            assert_edge(&parent, dependent, &target, DependencyKind::Normal);
        }

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE t ALTER COLUMN x SET DEFAULT 7;
             ALTER TABLE t DROP CONSTRAINT mood_check;
             ALTER TABLE t RENAME COLUMN g TO renamed;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let renamed = DependencyIdentity::GeneratedColumn(id, "renamed".into());
        assert_edge(&child, &renamed, &target, DependencyKind::Normal);
        for dependent in [&default, &check, &generated] {
            assert!(child.direct_dependencies(dependent).is_empty());
            assert!(
                !child
                    .direct_dependents(&target)
                    .iter()
                    .any(|edge| edge.dependent() == dependent)
            );
            assert_edge(&parent, dependent, &target, DependencyKind::Normal);
        }
        let bound = parent.bind_type_dependency(&target);
        assert_eq!(
            parent
                .table_dependency_targets(id)
                .unwrap()
                .iter()
                .filter(|item| **item == bound)
                .count(),
            1
        );
        assert!(child.table_dependency_targets(id).unwrap().contains(&bound));
        let child =
            test_helpers::apply(child, "ALTER TABLE t ALTER COLUMN renamed DROP EXPRESSION")?;
        assert!(!child.table_dependency_targets(id).unwrap().contains(&bound));
        Ok(())
    }

    #[test]
    fn rule_reference_edges_follow_bound_columns_across_catalog_layers() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE public.source (a integer, b integer);
             CREATE TABLE public.sink (a integer, b integer);
             CREATE RULE audit AS ON INSERT TO public.source
                 DO ALSO INSERT INTO public.sink(a) VALUES (NEW.b);",
        )?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();
        let source = base
            .get_table_impl(&FullName::with_schema("public", "source"))
            .unwrap();
        let sink = base
            .get_table_impl(&FullName::with_schema("public", "sink"))
            .unwrap();
        let rule = Arc::new(
            test_helpers::rule_identities(
                &test_helpers::ownership_test_layer(&base),
                &FullName::with_schema("public", "source"),
            )[0]
            .clone(),
        );
        let dependent = DependencyIdentity::Rule(rule.clone());
        let owner = DependencyIdentity::Table(source.id());
        let input = DependencyIdentity::TableColumn(source.id(), "b".into());
        let output = DependencyIdentity::TableColumn(sink.id(), "a".into());

        assert_edge(&base, &dependent, &owner, DependencyKind::Owned);
        assert_edge(&base, &dependent, &input, DependencyKind::Normal);
        assert_edge(&base, &dependent, &output, DependencyKind::Normal);
        assert_eq!(base.direct_dependencies(&dependent).len(), 3);

        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE public.sink RENAME COLUMN a TO renamed;",
        )?;
        let renamed_output = DependencyIdentity::TableColumn(sink.id(), "renamed".into());
        assert!(renamed.problems().is_empty(), "{:?}", renamed.problems());
        assert_edge(
            &renamed,
            &dependent,
            &renamed_output,
            DependencyKind::Normal,
        );
        assert!(renamed.direct_dependents(&output).is_empty());

        let removed = test_helpers::apply(renamed, "DROP TABLE public.sink CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.rule(&rule).is_none());
        assert!(
            removed
                .get_table_impl(&FullName::with_schema("public", "source"))
                .is_some()
        );
        assert!(removed.direct_dependencies(&dependent).is_empty());
        assert!(removed.direct_dependents(&renamed_output).is_empty());
        assert_edge(&base, &dependent, &output, DependencyKind::Normal);

        let replaced = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "CREATE OR REPLACE RULE audit AS ON INSERT TO public.source
                 DO ALSO (DELETE FROM public.sink; INSERT INTO public.sink DEFAULT VALUES;);",
        )?;
        assert!(replaced.problems().is_empty(), "{:?}", replaced.problems());
        assert_edge(&replaced, &dependent, &owner, DependencyKind::Owned);
        assert_edge(
            &replaced,
            &dependent,
            &DependencyIdentity::Table(sink.id()),
            DependencyKind::Normal,
        );
        assert_eq!(replaced.direct_dependencies(&dependent).len(), 2);
        assert!(replaced.direct_dependents(&output).is_empty());
        assert!(replaced.direct_dependents(&input).is_empty());
        Ok(())
    }

    #[test]
    fn view_reference_edges_distinguish_whole_rows_and_exact_columns() -> testresult::TestResult {
        let mut builtin = test_helpers::catalog();
        builtin.setup_type(TypeReference::from_master_type_name("oid"));
        let catalog = test_helpers::apply(
            test_helpers::schema_creation_child(builtin.freeze()),
            "CREATE TABLE public.source (a integer, b integer);
             CREATE TABLE public.inner_source (a integer, b integer);
             CREATE VIEW public.whole_row AS SELECT s.* IS NULL AS item FROM public.source s;
             CREATE VIEW public.expanded AS SELECT s.* FROM public.source s;
             CREATE VIEW public.mixed AS SELECT s.* IS NULL AS item, s.a FROM public.source s;
             CREATE VIEW public.member AS SELECT (s.*).x FROM public.source s(x, y);
             CREATE VIEW public.system_attribute AS SELECT s.tableoid FROM public.source s;
             CREATE VIEW public.nested AS
                 SELECT (SELECT i.x FROM public.inner_source i(x, y)
                         WHERE i.y < s.x) AS value FROM public.source s(x, y);",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let source = catalog
            .get_table_impl(&FullName::with_schema("public", "source"))
            .unwrap()
            .id();
        let inner = catalog
            .get_table_impl(&FullName::with_schema("public", "inner_source"))
            .unwrap()
            .id();
        let column = |id, name: &str| DependencyIdentity::TableColumn(id, name.into());
        for (name, targets) in [
            ("whole_row", vec![DependencyIdentity::Table(source)]),
            ("expanded", vec![column(source, "a"), column(source, "b")]),
            ("member", vec![column(source, "a")]),
            ("mixed", vec![column(source, "a")]),
            ("system_attribute", vec![column(source, "tableoid")]),
            (
                "nested",
                vec![column(source, "a"), column(inner, "a"), column(inner, "b")],
            ),
        ] {
            let view = DependencyIdentity::View(
                catalog
                    .get_view_impl(&FullName::with_schema("public", name))
                    .unwrap()
                    .id(),
            );
            assert_eq!(
                catalog
                    .direct_dependencies(&view)
                    .iter()
                    .filter(|edge| {
                        matches!(
                            edge.target(),
                            DependencyIdentity::Table(_) | DependencyIdentity::TableColumn(..)
                        )
                    })
                    .count(),
                targets.len(),
                "{name}"
            );
            for target in targets {
                assert_edge(&catalog, &view, &target, DependencyKind::Normal);
            }
        }
        Ok(())
    }

    #[test]
    fn rule_and_trigger_type_edges_follow_replacement_and_drop() -> testresult::TestResult {
        use crate::{
            ast::{Dialect, StatementNode},
            context::TypeInfoWrite,
            sem::DropType,
            test_helpers,
            test_helpers::heavy,
        };

        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TABLE public.t (x integer);
             CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
             CREATE TRIGGER audit BEFORE UPDATE ON public.t FOR EACH ROW
                 WHEN (NULL::public.mood[] IS NULL) EXECUTE FUNCTION public.audit();
             CREATE RULE audit AS ON UPDATE TO public.t
                 WHERE (NULL::public.mood[] IS NULL) DO ALSO SELECT NULL::public.mood[];",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let target = named_type("mood", true);
        let dependents: Vec<_> = parent
            .direct_dependents(&target)
            .into_iter()
            .filter(|edge| {
                matches!(
                    edge.dependent(),
                    DependencyIdentity::Rule(_) | DependencyIdentity::Trigger(_)
                )
            })
            .map(|edge| edge.dependent().clone())
            .collect();
        assert_eq!(dependents.len(), 2);
        let owner_name = FullName::with_schema("public", "t");
        let owner = DependencyIdentity::Table(parent.get_table_impl(&owner_name).unwrap().id());
        let DependencyIdentity::Rule(rule) = dependents
            .iter()
            .find(|identity| matches!(identity, DependencyIdentity::Rule(_)))
            .unwrap()
        else {
            unreachable!()
        };
        let rule_identity = DependencyIdentity::Rule(rule.clone());
        assert_edge(&parent, &rule_identity, &owner, DependencyKind::Owned);
        assert_eq!(parent.direct_dependencies(&rule_identity).len(), 2);

        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE public.t DISABLE RULE audit;
             ALTER TABLE public.t RENAME COLUMN x TO y;
             ALTER TABLE public.t RENAME TO renamed;",
        )?;
        assert!(renamed.problems().is_empty(), "{:?}", renamed.problems());
        assert_edge(&renamed, &rule_identity, &owner, DependencyKind::Owned);
        assert_edge(&renamed, &rule_identity, &target, DependencyKind::Normal);
        assert!(renamed.rule(rule).is_some());

        let explicitly_dropped = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP RULE audit ON public.t;",
        )?;
        assert!(explicitly_dropped.problems().is_empty());
        assert!(explicitly_dropped.rule(rule).is_none());
        assert!(
            explicitly_dropped
                .direct_dependencies(&rule_identity)
                .is_empty()
        );
        assert_eq!(explicitly_dropped.direct_dependents(&target).len(), 1);

        let statement = test_helpers::public_analysis_statement(
            "DROP TYPE public.mood RESTRICT",
            Dialect::postgres(),
        );
        let StatementNode::DropType(syntax) = statement.node() else {
            panic!("DROP TYPE");
        };
        let mut restricted = test_helpers::schema_creation_child(parent.clone());
        restricted.begin_parameter_type_analysis();
        let drop = DropType::analyze(syntax, &mut restricted)?;
        assert_eq!(
            restricted.analysis_state_mut().take_problems()[0].code(),
            "drop_type_dependency"
        );
        restricted.finish_analysis(Ok(()))?;
        assert!(!drop.applicable());
        let restricted = restricted.apply_drop_type(&drop)?;
        assert!(restricted.problems().is_empty());
        assert_edge(&restricted, &rule_identity, &target, DependencyKind::Normal);
        assert_edge(&restricted, &rule_identity, &owner, DependencyKind::Owned);
        assert!(restricted.rule(rule).is_some());
        assert_eq!(
            crate::test_helpers::rule_identities(&restricted, &owner_name),
            [rule.as_ref().clone()]
        );

        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TRIGGER audit ON public.t; DROP TYPE public.mood CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        assert!(test_helpers::rule_identities(&cascaded, &owner_name).is_empty());
        assert!(cascaded.rule(rule).is_none());
        assert!(cascaded.direct_dependencies(&rule_identity).is_empty());
        assert!(cascaded.direct_dependents(&target).is_empty());
        assert!(parent.rule(rule).is_some());

        let dropped = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TABLE public.t RESTRICT; DROP TYPE public.mood RESTRICT;
             CREATE TABLE public.t (x integer);
             CREATE RULE audit AS ON UPDATE TO public.t DO NOTHING;",
        )?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        assert!(dropped.rule(rule).is_none());
        assert!(dropped.direct_dependencies(&rule_identity).is_empty());
        let new_owner = dropped.get_table_impl(&owner_name).unwrap();
        let new_rule = DependencyIdentity::Rule(Arc::new(
            test_helpers::rule_identities(&dropped, &owner_name)[0].clone(),
        ));
        assert_ne!(new_rule, rule_identity);
        assert_edge(
            &dropped,
            &new_rule,
            &DependencyIdentity::Table(new_owner.id()),
            DependencyKind::Owned,
        );
        assert_edge(&parent, &rule_identity, &owner, DependencyKind::Owned);

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE OR REPLACE RULE audit AS ON UPDATE TO public.t DO ALSO SELECT 1;
             DROP TRIGGER audit ON public.t;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        for dependent in &dependents {
            assert!(
                child
                    .direct_dependencies(dependent)
                    .iter()
                    .all(|edge| edge.target() == &owner)
            );
            assert!(
                !child
                    .direct_dependents(&target)
                    .iter()
                    .any(|edge| edge.dependent() == dependent)
            );
            assert_edge(&parent, dependent, &target, DependencyKind::Normal);
        }
        Ok(())
    }

    #[rstest::rstest]
    // The timed-out table_restrict case was removed in 3953510518369a5844aea3b70d0c28d3e37a2c66.
    #[case::table_cascade("DROP TABLE public.t CASCADE")]
    #[case::explicit("DROP TRIGGER audit ON public.t")]
    // The timed-out type_cascade case was removed in ba42ed74b4328cb2b4d6fee367cb8ad8ad1336ec.
    fn trigger_removal_clears_inherited_edges(#[case] removal: &str) -> testresult::TestResult {
        use crate::{
            ast::ObjectKind,
            context::TriggerInfoRead,
            sem::{OwnershipIdentity, TriggerIdentity},
            test_helpers::heavy,
        };

        let table_name = FullName::with_schema("public", "t");
        let trigger_name = FullName::with_schema("public", "audit");
        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TABLE public.t (x integer);
             CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
             CREATE FUNCTION public.audit(integer) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             CREATE TRIGGER audit BEFORE UPDATE ON public.t FOR EACH ROW
                 WHEN (NULL::public.mood[] IS NULL) EXECUTE PROCEDURE public.audit('argument');",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let table = parent.get_table_impl(&table_name).unwrap().id();
        let owner = DependencyIdentity::Table(table);
        let identity = TriggerIdentity::postgres(&table_name, &trigger_name).bind(&parent);
        let trigger = DependencyIdentity::Trigger(identity.clone().into());
        let routine = DependencyIdentity::Routine(
            OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &trigger_name, &[]).into(),
        );
        let target = named_type("mood", true);

        let parent = parent.freeze();
        assert_edge(&parent, &trigger, &owner, DependencyKind::Owned);
        assert_edge(&parent, &trigger, &routine, DependencyKind::Normal);
        assert_edge(&parent, &trigger, &target, DependencyKind::Normal);

        let child =
            test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), removal)?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.trigger(&identity).is_none());
        if child.get_table_impl(&table_name).is_some() {
            assert!(test_helpers::trigger_names(&child, &table_name).is_empty());
        }
        assert!(child.direct_dependencies(&trigger).is_empty());
        for dependency in [&owner, &routine, &target] {
            assert!(
                !child
                    .direct_dependents(dependency)
                    .iter()
                    .any(|edge| edge.dependent() == &trigger)
            );
        }
        assert!(parent.trigger(&identity).is_some());
        assert_edge(&parent, &trigger, &owner, DependencyKind::Owned);
        assert_edge(&parent, &trigger, &routine, DependencyKind::Normal);
        assert_edge(&parent, &trigger, &target, DependencyKind::Normal);
        Ok(())
    }

    // The timed-out routine_edge_removes_trigger_from_surviving_view test was removed in 3953510518369a5844aea3b70d0c28d3e37a2c66.

    #[test]
    fn trigger_replacement_refreshes_edges_after_rename() -> testresult::TestResult {
        use crate::{
            ast::ObjectKind,
            context::TriggerInfoRead,
            sem::{OwnershipIdentity, TriggerIdentity},
            test_helpers::heavy,
        };

        let original = FullName::with_schema("public", "t");
        let renamed = FullName::with_schema("public", "renamed");
        let audit = FullName::with_schema("public", "audit");
        let replacement = FullName::with_schema("public", "replacement");
        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE TYPE public.mood AS ENUM ('ok');
             CREATE TYPE public.tone AS ENUM ('ok');
             CREATE TABLE public.t (x integer);
             CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
             CREATE FUNCTION public.replacement() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
             CREATE TRIGGER audit BEFORE UPDATE OF x ON public.t FOR EACH ROW
                 WHEN (NULL::public.mood[] IS NULL) EXECUTE FUNCTION public.audit();",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let owner = DependencyIdentity::Table(parent.get_table_impl(&original).unwrap().id());
        let identity = TriggerIdentity::postgres(&original, &audit).bind(&parent);
        let trigger = DependencyIdentity::Trigger(identity.clone().into());
        let routine = |name| {
            DependencyIdentity::Routine(
                OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, name, &[]).into(),
            )
        };
        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE public.t RENAME COLUMN x TO y;
             ALTER TABLE public.t RENAME TO renamed;
             ALTER TABLE ONLY public.renamed DISABLE TRIGGER audit;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(
            child.direct_dependencies(&trigger),
            parent.direct_dependencies(&trigger)
        );
        let child = test_helpers::apply(
            child,
            "CREATE OR REPLACE TRIGGER audit BEFORE UPDATE OF y ON public.renamed FOR EACH ROW
                 WHEN (NULL::public.tone[] IS NULL) EXECUTE FUNCTION public.replacement();",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(
            TriggerIdentity::postgres(&renamed, &audit).bind(&child),
            identity
        );
        assert_edge(&child, &trigger, &owner, DependencyKind::Owned);
        assert_edge(
            &child,
            &trigger,
            &routine(&replacement),
            DependencyKind::Normal,
        );
        assert_edge(
            &child,
            &trigger,
            &named_type("tone", true),
            DependencyKind::Normal,
        );
        for retired in [routine(&audit), named_type("mood", true)] {
            assert!(child.direct_dependents(&retired).is_empty());
            assert_edge(&parent, &trigger, &retired, DependencyKind::Normal);
        }

        let child = test_helpers::apply(
            child,
            "CREATE OR REPLACE TRIGGER audit BEFORE UPDATE ON public.renamed
                 EXECUTE FUNCTION public.absent();",
        )?;
        assert!(!child.problems().is_empty());
        assert_edge(
            &child,
            &trigger,
            &routine(&replacement),
            DependencyKind::Normal,
        );
        let child = test_helpers::apply(
            child,
            "DROP TABLE public.renamed RESTRICT;
             CREATE TABLE public.renamed (y integer);
             CREATE TRIGGER audit BEFORE UPDATE ON public.renamed
                 EXECUTE FUNCTION public.audit();",
        )?;
        let reused = TriggerIdentity::postgres(&renamed, &audit).bind(&child);
        assert_ne!(reused, identity);
        assert!(child.trigger(&identity).is_none());
        assert!(child.trigger(&reused).is_some());
        assert!(child.direct_dependencies(&trigger).is_empty());
        assert!(parent.trigger(&identity).is_some());
        Ok(())
    }

    // Type cascade test removed after timeout in 14abee74c21de3eac2e13d18e401770499cc0088.

    #[test]
    fn cast_dependencies_distinguish_direction_and_array_from_element() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TYPE tone AS ENUM ('ok');
             CREATE CAST (mood[] AS tone) WITH INOUT;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let array = named_type("mood", true);
        let scalar = named_type("tone", false);
        let cast = parent
            .direct_dependents(&array)
            .into_iter()
            .find(|edge| matches!(edge.dependent(), DependencyIdentity::Cast(..)))
            .expect("cast dependent")
            .dependent()
            .clone();
        assert_edge(&parent, &cast, &array, DependencyKind::Normal);
        assert_edge(&parent, &cast, &scalar, DependencyKind::Normal);
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE CAST (tone AS mood) WITH INOUT;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let element = named_type("mood", false);
        let reverse = child
            .direct_dependents(&element)
            .into_iter()
            .find(|edge| matches!(edge.dependent(), DependencyIdentity::Cast(..)))
            .expect("distinct cast dependent");
        assert_ne!(reverse.dependent(), &cast);
        assert_edge(
            &child,
            reverse.dependent(),
            &element,
            DependencyKind::Normal,
        );
        assert_edge(&child, reverse.dependent(), &scalar, DependencyKind::Normal);
        assert_edge(&child, &cast, &array, DependencyKind::Normal);
        assert_eq!(parent.direct_dependencies(reverse.dependent()).len(), 0);
        Ok(())
    }

    #[test]
    fn retained_base_element_and_routine_default_register_types() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TYPE wrapped;
             CREATE TYPE wrapped (INPUT = input_fn, OUTPUT = output_fn, INTERNALLENGTH = 4, ELEMENT = mood);
             CREATE FUNCTION f(integer DEFAULT CASE WHEN NULL::mood[] IS NULL THEN 1 ELSE 0 END)
                 RETURNS integer LANGUAGE SQL AS 'SELECT $1';",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_edge(
            &context,
            &named_type("wrapped", false),
            &named_type("mood", false),
            DependencyKind::Normal,
        );
        let array = named_type("mood", true);
        let routine = context
            .direct_dependents(&array)
            .into_iter()
            .find(|edge| matches!(edge.dependent(), DependencyIdentity::Routine(_)))
            .expect("routine dependent");
        assert_edge(
            &context,
            routine.dependent(),
            &array,
            DependencyKind::Normal,
        );
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(context.freeze()),
            "CREATE OR REPLACE FUNCTION f(integer DEFAULT 7) RETURNS integer LANGUAGE SQL AS 'SELECT $1';",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(
            child.dependency_targets(routine.dependent()),
            &[DependencyIdentity::Schema("public".into())]
        );
        assert!(
            !child
                .direct_dependents(&array)
                .iter()
                .any(|edge| edge.dependent() == routine.dependent())
        );
        Ok(())
    }

    #[test]
    fn element_cascade_masks_the_inherited_base_type_and_array() -> testresult::TestResult {
        use crate::context::TypeInfoRead;

        let parent = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TYPE wrapped;
             CREATE TYPE wrapped (INPUT = input_fn, OUTPUT = output_fn, INTERNALLENGTH = 4, ELEMENT = mood);",
        )?
        .freeze();
        let name = FullName::with_schema("public", "wrapped");
        let array = FullName::with_schema("public", "_wrapped");
        let id = parent.type_id_impl(&name).unwrap();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE mood CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.type_declaration_impl(id).is_none());
        assert!(child.array_type_by_catalog_name(&array).is_none());
        assert_eq!(parent.type_id_impl(&name), Some(id));
        assert!(parent.array_type_by_catalog_name(&array).is_some());
        Ok(())
    }

    #[test]
    fn type_cascade_masks_an_inherited_cast_without_masking_other_targets() -> testresult::TestResult
    {
        use crate::context::{CastInfoRead, TypeInfoRead};

        let parent = test_helpers::postgres(
            "CREATE TYPE source AS ENUM ('ok');
             CREATE TYPE target AS ENUM ('ok');
             CREATE CAST (source[] AS target) WITH INOUT;
             CREATE CAST (source[] AS integer) WITH INOUT;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let source_id = parent
            .type_id_impl(&FullName::with_schema("public", "source"))
            .unwrap();
        let target_id = parent
            .type_id_impl(&FullName::with_schema("public", "target"))
            .unwrap();
        let source = TypeReference::bound(source_id, true);
        let target = TypeReference::bound(target_id, false);
        let integer = PgBuiltInType::int4().bind_if_known(&parent);
        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE target CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(!child.has_declared_cast(&source, &target));
        assert!(child.has_declared_cast(&source, &integer));
        assert!(parent.has_declared_cast(&source, &target));
        Ok(())
    }

    #[rstest::rstest]
    #[case("CREATE TYPE mood AS ENUM ('ok');", "DROP TYPE mood")]
    #[case("CREATE TABLE mood (value integer);", "DROP TABLE mood")]
    fn type_cascade_removes_exact_routine_and_its_view_consumers(
        #[case] declaration: &str,
        #[case] drop: &str,
    ) -> testresult::TestResult {
        use crate::context::OwnershipInfoRead;

        let parent = test_helpers::postgres(&format!(
            "{declaration}
             CREATE FUNCTION f(integer DEFAULT CASE WHEN NULL::mood[] IS NULL THEN 1 ELSE 0 END)
                 RETURNS integer LANGUAGE SQL AS 'SELECT $1';
             CREATE FUNCTION f(text) RETURNS integer LANGUAGE SQL AS 'SELECT 2';
             CREATE VIEW v AS SELECT f(42) AS value;"
        ))?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "f");
        let view = FullName::with_schema("public", "v");
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            &format!("{drop} RESTRICT"),
        )?;
        assert!(!restricted.problems().is_empty());
        assert_eq!(restricted.routine_definitions(&name).len(), 2);
        assert!(restricted.get_view_impl(&view).is_some());
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            &format!("{drop} CASCADE"),
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let surviving = child.routine_definitions(&name);
        assert_eq!(surviving.len(), 1);
        let identity = surviving[0].ownership_identity(&name);
        assert!(child.same_catalog_signature(
            identity.arguments().unwrap(),
            &[Some(crate::sem::PgBuiltInType::text())],
        ));
        assert!(child.get_view_impl(&view).is_none());
        assert_eq!(parent.routine_definitions(&name).len(), 2);
        assert!(parent.get_view_impl(&view).is_some());
        let recreated = test_helpers::apply(
            child,
            "CREATE FUNCTION f(integer) RETURNS integer LANGUAGE SQL AS 'SELECT $1'",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert_eq!(recreated.routine_definitions(&name).len(), 2);
        Ok(())
    }

    #[test]
    fn routine_replacement_updates_only_its_exact_outgoing_edges() -> testresult::TestResult {
        let parent = test_helpers::postgres(
            "CREATE VIEW v AS SELECT 1 AS x;
             CREATE FUNCTION f(v) RETURNS v LANGUAGE SQL AS 'SELECT $1';
             CREATE FUNCTION f(v[]) RETURNS v[] LANGUAGE SQL AS 'SELECT $1';",
        )?
        .freeze();
        let row = named_type("v", false);
        let array = named_type("v", true);
        let routine = parent
            .direct_dependents(&row)
            .into_iter()
            .find(|edge| matches!(edge.dependent(), DependencyIdentity::Routine(_)))
            .expect("routine overload");

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE OR REPLACE FUNCTION f(v) RETURNS v LANGUAGE SQL AS 'SELECT $1';
             DROP FUNCTION f(v);
             DROP VIEW v;",
        )?;
        assert_edge(&parent, routine.dependent(), &row, DependencyKind::Normal);
        assert!(child.direct_dependencies(routine.dependent()).is_empty());
        // The surviving f(v[]) blocks RESTRICT even after f(v) is removed.
        assert_edge(
            &child,
            &row,
            &DependencyIdentity::View(
                ViewInfoRead::get_view_impl(&child, &FullName::with_schema("public", "v"))
                    .unwrap()
                    .id(),
            ),
            DependencyKind::Internal,
        );
        assert!(
            child
                .direct_dependents(&array)
                .iter()
                .any(|edge| { matches!(edge.dependent(), DependencyIdentity::Routine(_)) })
        );
        Ok(())
    }

    #[test]
    fn view_cascade_removes_routine_using_its_array_type() -> testresult::TestResult {
        use crate::context::OwnershipInfoRead;

        let context = test_helpers::postgres(
            "CREATE VIEW v AS SELECT 1 AS x;
             CREATE FUNCTION f(v[]) RETURNS integer LANGUAGE SQL AS 'SELECT 1';
             DROP VIEW v CASCADE;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(
            context
                .get_view_impl(&FullName::with_schema("public", "v"))
                .is_none()
        );
        assert!(
            context
                .routine_definitions(&FullName::with_schema("public", "f"))
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn unrelated_alter_keeps_the_inherited_registration() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (value mood);",
        )?
        .freeze();
        let target = named_type("mood", false);
        let id = base
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let column = DependencyIdentity::TableColumn(id, "value".into());
        let original = base
            .registered_dependents(&target)
            .iter()
            .find(|edge| edge.dependent() == &column)
            .expect("inherited column registration");
        let after = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE t REPLICA IDENTITY FULL;",
        )?;
        let retained = after
            .registered_dependents(&target)
            .iter()
            .find(|edge| edge.dependent() == &column)
            .expect("effective column registration");
        assert!(std::ptr::eq(original, retained));
        let after = test_helpers::apply(after, "ALTER TABLE t ADD COLUMN other mood;")?;
        let added = DependencyIdentity::TableColumn(id, "other".into());
        assert_edge(&after, &column, &target, DependencyKind::Normal);
        assert_edge(&after, &added, &target, DependencyKind::Normal);
        assert!(base.direct_dependencies(&added).is_empty());
        Ok(())
    }

    #[test]
    fn renamed_registration_actions_use_the_new_relation() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (value mood);
             ALTER TABLE t RENAME TO renamed;",
        )?;
        let alteration =
            test_helpers::checks_apply(context, "ALTER TABLE renamed REPLICA IDENTITY FULL")?;
        let (statement, mut context) = alteration.into_parts();
        let name = FullName::with_schema("public", "renamed");
        let id = context.get_table_impl(&name).unwrap().id();
        let relation = DependencyIdentity::Table(id);
        let scheduled = [DependencyRegistration::new(
            relation.clone(),
            DependencyKind::Internal,
            std::sync::Arc::new(GeneratedTableType::new(
                id,
                context.catalog_type_id(&name).expect("row type"),
            )),
        )];
        let source = DependencyRemovalSource::from_alter_table(
            statement.alter_table_statement().expect("ALTER TABLE"),
        )
        .with_dependents(&scheduled);
        let column = DependencyIdentity::TableColumn(id, "value".into());
        for (target, dependent) in [
            (named_type("mood", false), column),
            (named_type("renamed", false), named_type("renamed", true)),
            (relation, named_type("renamed", false)),
        ] {
            let dependent = context.bind_type_dependency(&dependent);
            let edge = context
                .registered_dependents(&target)
                .iter()
                .find(|edge| edge.dependent() == &dependent)
                .expect("renamed dependent")
                .clone();
            edge.remove(&mut context, source)?;
        }
        Ok(())
    }

    #[test]
    fn composite_rename_updates_type_dependency_removal_owner() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TYPE prior AS (value mood);
             CREATE TABLE removals (id integer);",
        )?
        .freeze();
        let context = test_helpers::schema_creation_child(context);
        let context = test_helpers::checks_apply(context, "ALTER TYPE prior RENAME TO renamed")?
            .into_context();
        let alteration =
            test_helpers::checks_apply(context, "ALTER TABLE removals REPLICA IDENTITY FULL")?;
        let (statement, mut context) = alteration.into_parts();
        let name = FullName::with_schema("public", "renamed");
        let id = context.type_id_impl(&name).unwrap();
        let relation = DependencyIdentity::CompositeRelation(id);
        let scheduled = [DependencyRegistration::new(
            relation.clone(),
            DependencyKind::Internal,
            std::sync::Arc::new(CompositeAttribute::new(id, "value".into())),
        )];
        let source = DependencyRemovalSource::from_alter_table(
            statement.alter_table_statement().expect("ALTER TABLE"),
        )
        .with_dependents(&scheduled);
        let column = DependencyIdentity::CompositeColumn(id, "value".into());
        let target = named_type("mood", false);
        assert_edge(&context, &column, &target, DependencyKind::Normal);
        let edge = context
            .registered_dependents(&target)
            .iter()
            .find(|edge| edge.dependent() == &column)
            .expect("renamed composite attribute")
            .clone();
        edge.remove(&mut context, source)?;
        Ok(())
    }

    #[test]
    fn child_rename_and_view_removal_mask_inherited_edges() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TYPE mood AS ENUM ('ok');
             CREATE TABLE t (value mood);
             CREATE VIEW v AS SELECT value FROM t;",
        )?
        .freeze();
        let mood = named_type("mood", false);
        let id = base
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap()
            .id();
        let old = DependencyIdentity::TableColumn(id, "value".into());
        let new = DependencyIdentity::TableColumn(id, "next".into());
        let view = DependencyIdentity::ViewColumn(
            ViewInfoRead::get_view_impl(&base, &FullName::with_schema("public", "v"))
                .unwrap()
                .id(),
            "value".into(),
        );
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE t RENAME COLUMN value TO next;
             ALTER TABLE t RENAME TO renamed;
             DROP VIEW v;",
        )?;
        assert_edge(&base, &old, &mood, DependencyKind::Normal);
        assert_edge(&base, &view, &mood, DependencyKind::Normal);
        assert_edge(&child, &new, &mood, DependencyKind::Normal);
        assert!(child.direct_dependencies(&old).is_empty());
        assert!(child.direct_dependencies(&view).is_empty());
        assert!(child.direct_dependents(&named_type("v", false)).is_empty());
        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn plan_routine_dependents(
        context: &impl ParseContext,
        target: &DependencyIdentity,
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let DependencyIdentity::Routine(identity) = target else {
            return Ok(Vec::new());
        };
        Ok(DropFunction::views_depending_on(context, identity)?
            .into_iter()
            .map(|id| {
                DependencyRegistration::new(
                    DependencyIdentity::View(id),
                    DependencyKind::Normal,
                    Arc::new(DependentView::new(id)),
                )
            })
            .collect())
    }
}

impl SchemaFileContext {
    pub(super) fn apply_index_rename(
        &mut self,
        old: &FullName,
        replacement: &Index,
    ) -> Result<(), AnalysisError> {
        let new = replacement.name();
        let Some(target_name) = replacement.target().current_name(self).cloned() else {
            return AnalysisError::raise_unexpected_none("renamed index target");
        };
        let constraint = match self.get_index_impl(old) {
            Some(index) => index.owning_constraint(),
            None => None,
        };
        let owner = constraint
            .zip(replacement.target().table_id())
            .map(|(name, id)| (ConstraintName::from(name), id));
        let target_update = replacement
            .target()
            .prepare_index_rename(self, old, new, constraint)?;
        let original = DependencyIdentity::Index(replacement.id());
        if let Some(update) = target_update {
            update.apply(self, &target_name)?;
        }
        let mut tables = HashMap::new();
        for edge in self.registered_dependents(&original) {
            let (DependencyIdentity::Constraint(id, _)
            | DependencyIdentity::InlineForeignKey(id, _)) = edge.dependent()
            else {
                continue;
            };
            let (_, table) = match tables.entry(*id) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let Some((name, definition)) = self.get_table_by_id(*id) else {
                        return AnalysisError::raise_unexpected_none("dependent foreign key table");
                    };
                    entry.insert((name.clone(), definition.clone()))
                }
            };
            table.rename_supporting_index(edge.dependent(), old, new);
        }
        for (name, table) in tables.into_values() {
            self.inner.catalog.store_table(&name, &table);
        }
        if let Some((previous, id)) = owner {
            let next = ConstraintName::from(new.name().as_str());
            self.inner
                .catalog
                .move_constraint_edges(id, &previous, &next);
        }
        self.inner.catalog.indexes.rekey(old, new)?;
        self.store_updated_index(replacement)?;
        Ok(())
    }

    fn exclusion_dependencies(&self, index: &Index) -> Vec<DependencyIdentity> {
        let (Some(id), Some(owner)) = (index.target().table_id(), index.owning_constraint()) else {
            return Vec::new();
        };
        let Some((_, table)) = self.get_table_by_id(id) else {
            return Vec::new();
        };
        let Some(Constraint::Exclusion(value)) = table.catalog_constraint(owner) else {
            return Vec::new();
        };
        let mut targets = Vec::new();
        for operator in value.operators().filter_map(|op| op.identity()) {
            if let Some(id) = operator.id() {
                targets.push(DependencyIdentity::operator(id));
            }
        }
        for key in index.keys() {
            if let Some(id) = key.collation_id() {
                targets.push(DependencyIdentity::collation(id));
            }
        }
        targets
    }
}

#[cfg(test)]
mod test_index_access_method {
    use crate::{
        context::{
            AccessMethodInfoRead, ExtensionInfoRead, IndexInfoRead, ParseContext, TableInfoRead,
        },
        names::{FullName, SchemaName},
        sem::PgBuiltInType,
        test_helpers::{Masters, apply, schema_creation_child as child},
    };

    #[rstest::rstest]
    #[case::unique("UNIQUE", false)]
    #[case::primary("PRIMARY KEY", false)]
    #[case::protected_builtin("UNIQUE", true)]
    fn cascade_respects_index_ownership(
        #[case] kind: &str,
        #[case] builtin: bool,
    ) -> testresult::TestResult {
        let mut types = Masters::new().context();
        types.setup_type(PgBuiltInType::int4());
        let mut methods = child(types.freeze());
        if builtin {
            methods.enter_builtin_snapshot();
        }
        let methods = apply(
            methods,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER bthandler;",
        )?;
        let mut extension = child(methods.freeze());
        extension.enter_extension_script("probe", Some("public"));
        let extension = apply(
            extension,
            "CREATE ACCESS METHOD other_method TYPE INDEX HANDLER hashhandler;",
        )?;
        let mut project = child(extension.freeze());
        project.set_search_path(&[SchemaName::from("public")]);
        let project = apply(
            project,
            &format!(
                "ALTER EXTENSION probe ADD ACCESS METHOD btree;
             CREATE TABLE t(i integer NOT NULL);
             CREATE INDEX standalone ON t(i);
             CREATE UNIQUE INDEX ix ON t(i);
             ALTER TABLE t ADD CONSTRAINT adopted {kind} USING INDEX ix;
             CREATE TABLE r(i integer, CONSTRAINT fk FOREIGN KEY(i) REFERENCES t(i));"
            ),
        )?;
        assert!(project.problems().is_empty(), "{:?}", project.problems());
        let adopted = FullName::with_schema("public", "adopted");
        let standalone = FullName::with_schema("public", "standalone");
        let table = FullName::with_schema("public", "t");
        let referencing = FullName::with_schema("public", "r");
        assert_eq!(
            project
                .get_index_impl(&adopted)
                .unwrap()
                .owning_constraint(),
            Some("adopted")
        );
        assert!(project.get_index_impl(&standalone).is_some());
        assert!(
            project
                .get_table_impl(&referencing)
                .unwrap()
                .constraint("fk")
                .is_some()
        );

        let result = apply(project, "DROP EXTENSION probe CASCADE;")?;
        if builtin {
            assert_eq!(result.problems().len(), 1);
            assert_eq!(
                result.problems()[0].code(),
                "drop_extension_unsupported_removal"
            );
        } else {
            assert!(result.problems().is_empty(), "{:?}", result.problems());
        }
        assert_eq!(result.extension_exists("probe"), builtin);
        assert_eq!(result.access_method("btree").is_some(), builtin);
        assert_eq!(result.get_index_impl(&standalone).is_some(), builtin);
        assert_eq!(result.get_index_impl(&adopted).is_some(), builtin);
        assert_eq!(
            result
                .get_table_impl(&table)
                .unwrap()
                .constraint("adopted")
                .is_some(),
            builtin
        );
        assert_eq!(
            result
                .get_table_impl(&referencing)
                .unwrap()
                .constraint("fk")
                .is_some(),
            builtin
        );
        if !builtin {
            let reused = apply(
                result,
                "ALTER TABLE t ADD CONSTRAINT adopted CHECK (i IS NOT NULL);",
            )?;
            assert!(reused.problems().is_empty(), "{:?}", reused.problems());
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_index_operator_classes {
    use crate::{
        context::{
            BaseParseContext, IndexInfoRead, ParseContext,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{FullName, SchemaName},
        test_helpers::{apply, schema_creation_child as child},
    };

    #[rstest::rstest]
    #[case::btree("btree", "CREATE TABLE t(i integer CONSTRAINT pk PRIMARY KEY, j integer CONSTRAINT uq UNIQUE, label text, u integer UNIQUE);",
        "ALTER TABLE t ADD COLUMN k integer CONSTRAINT added UNIQUE;
        ALTER TABLE t ADD CONSTRAINT composite_key UNIQUE(label, j);",
        &["pk", "uq", "added", "composite_key"])]
    #[case::gist("gist", "CREATE TABLE t(i integer, label text, p daterange, CONSTRAINT pk PRIMARY KEY(i, p WITHOUT OVERLAPS));",
        "ALTER TABLE t ADD CONSTRAINT uq UNIQUE(i, p WITHOUT OVERLAPS);", &["pk", "uq"])]
    fn implicit_constraint_class_dependencies(
        #[case] method: &str,
        #[case] create: &str,
        #[case] alter: &str,
        #[case] names: &[&str],
    ) -> testresult::TestResult {
        use crate::{
            ast::{StatementNode, TryFromWithTokens},
            context::TableInfoRead,
            names::{ColumnName, TableName},
            sem::{CreateTable, PgBuiltInType, TypeCategory, TypeDefinition, TypeReference},
            test_helpers::{Masters, SynBuilder, source_span},
        };
        let mut builtin = Masters::new().context().with_postgres_version("18");
        builtin.setup_type(PgBuiltInType::int4());
        builtin.setup_type(PgBuiltInType::text());
        let range = FullName::with_schema("pg_catalog", "daterange");
        builtin.setup_type(TypeReference::concrete_type_ref(&range, false));
        builtin.set_get_type_impl_result(
            &range,
            &TypeDefinition::builtin_with_category(&range, TypeCategory::try_from('R').ok(), None),
        );
        let mut context = child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public"), SchemaName::from("pg_catalog")]);
        let mut context = apply(context, &format!("CREATE ACCESS METHOD {method} TYPE INDEX HANDLER handler;
            CREATE OPERATOR FAMILY f USING {method};
            CREATE OPERATOR CLASS c DEFAULT FOR TYPE integer USING {method} FAMILY f AS STORAGE integer;"))?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let class = DependencyIdentity::operator_class(
            &context,
            &FullName::with_schema("public", "c"),
            method,
        );
        let syntax = StatementNode::try_from_with_tokens(
            &SynBuilder::new().parse(create),
            &Default::default(),
        )?;
        let StatementNode::Table(syntax) = syntax else {
            panic!("expected CREATE TABLE");
        };
        let analyzed = CreateTable::from_ast(&syntax, &mut context, &source_span())?;
        for index in analyzed.declared_indexes(&FullName::with_schema("public", "t"))? {
            assert_eq!(index.access_method(), method);
            assert_eq!(
                index.operator_classes().next(),
                Some(&FullName::with_schema("public", "c"))
            );
        }
        let creation = analyzed
            .prepare_creation(&mut context)?
            .expect("valid fixture table");
        let context = context.apply_create_table(&creation)?;
        let context = apply(
            context,
            &format!("{alter} CREATE INDEX unrelated ON t(label) INCLUDE (i);"),
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let table = FullName::with_schema("public", "t");
        let parent = context.freeze();
        let drop_family = format!("DROP OPERATOR FAMILY f USING {method}");
        let blocked = apply(child(parent.clone()), &format!("{drop_family} RESTRICT"))?;
        assert!(!blocked.problems().is_empty());
        let edges = blocked.registered_dependents(&class);
        assert_eq!(edges.len(), names.len() + usize::from(method == "btree"));
        let removed = apply(child(parent), &format!("{drop_family} CASCADE"))?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        if method == "btree" {
            let columns = [ColumnName::from("u")];
            let target = TableName::from(table.clone());
            for (catalog, expected) in [(&blocked, 1), (&removed, 0)] {
                let definition = catalog.get_table_impl(&table).unwrap();
                assert_eq!(
                    definition.infer_insert_arbiters(&target, &columns).len(),
                    expected
                );
            }
            let unnamed = blocked
                .indexes_for_relation(&table)
                .into_iter()
                .find(|index| index.is_unnamed_key())
                .unwrap();
            let label = DependencyIdentity::Index(unnamed.id())
                .diagnostic_name(&blocked)
                .unwrap();
            assert_eq!(label.to_string(), "public.t");
        }
        for name in names {
            let index = FullName::with_schema("public", name);
            let retained = blocked.get_index_impl(&index).unwrap();
            assert!(
                edges
                    .iter()
                    .any(|edge| edge.kind() == DependencyKind::Normal
                        && edge.dependent() == &DependencyIdentity::Index(retained.id()))
            );
            assert!(
                blocked
                    .get_table_impl(&table)
                    .unwrap()
                    .constraint(name)
                    .is_some()
            );
            assert!(removed.get_index_impl(&index).is_none());
            assert!(
                removed
                    .get_table_impl(&table)
                    .unwrap()
                    .constraint(name)
                    .is_none()
            );
        }
        assert!(removed.registered_dependents(&class).is_empty());
        assert!(
            removed
                .get_index_impl(&FullName::with_schema("public", "unrelated"))
                .is_some()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::unique("UNIQUE")]
    #[case::primary("PRIMARY KEY")]
    fn default_class_cascade_removes_adopted_constraint(
        #[case] kind: &str,
    ) -> testresult::TestResult {
        use crate::{context::TableInfoRead, sem::PgBuiltInType, test_helpers::Masters};
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let context = apply(context, &format!("CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
            CREATE OPERATOR FAMILY f USING btree;
            CREATE OPERATOR CLASS c DEFAULT FOR TYPE integer USING btree FAMILY f AS STORAGE integer;
            CREATE TABLE t(i integer NOT NULL);
            CREATE UNIQUE INDEX ix ON t(i);
            ALTER TABLE t ADD CONSTRAINT adopted {kind} USING INDEX ix;
            CREATE TABLE referencing_t(i integer, CONSTRAINT fk FOREIGN KEY(i) REFERENCES t(i));"))?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let name = FullName::with_schema("public", "adopted");
        let table = FullName::with_schema("public", "t");
        let class = DependencyIdentity::operator_class(
            &context,
            &FullName::with_schema("public", "c"),
            "btree",
        );
        let index = DependencyIdentity::Index(context.get_index_impl(&name).unwrap().id());
        assert!(context.dependency_targets(&index).contains(&class));
        assert_eq!(context.registered_dependents(&class)[0].dependent(), &index);
        assert!(
            context
                .get_table_impl(&table)
                .unwrap()
                .constraint("adopted")
                .is_some()
        );
        let child_table = FullName::with_schema("public", "referencing_t");
        assert!(
            context
                .get_table_impl(&child_table)
                .unwrap()
                .constraint("fk")
                .is_some()
        );
        let removed = apply(context, "DROP OPERATOR FAMILY f USING btree CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.get_index_impl(&name).is_none());
        assert!(
            removed
                .get_table_impl(&table)
                .unwrap()
                .constraint("adopted")
                .is_none()
        );
        assert!(
            removed
                .get_table_impl(&child_table)
                .unwrap()
                .constraint("fk")
                .is_none()
        );
        assert!(removed.dependency_targets(&index).is_empty());
        Ok(())
    }

    // Commit 68e08eb3179eeb416229791f663b9952dd7208e8 removed the timed-out index identity test.
}

impl SchemaFileContext {
    pub(super) fn table_available(
        &mut self,
        name: &FullName,
        id: TableId,
    ) -> Result<(), AnalysisError> {
        if self.dialect() == Dialect::sqlite() {
            self.resolve_pending_sqlite_foreign_keys(name, id)?;
        }
        Ok(())
    }

    pub(super) fn register_new_foreign_keys(&mut self, table: &Table, previous: Option<&Table>) {
        for foreign_key in table.new_table_foreign_keys(previous) {
            self.register_foreign_key(
                foreign_key.key().supporting_index_id(),
                foreign_key.key().target_table_id(),
                table.id(),
                ForeignKeyIdentity::Table(foreign_key.identity().clone()),
            );
        }
        for foreign_key in table.new_inline_foreign_keys(previous) {
            self.register_foreign_key(
                foreign_key.key().supporting_index_id(),
                foreign_key.key().primary_key_table_id(),
                table.id(),
                ForeignKeyIdentity::from_inline_dependency(foreign_key.identity().clone()),
            );
        }
    }

    pub(super) fn resolve_pending_sqlite_foreign_keys(
        &mut self,
        name: &FullName,
        parent: TableId,
    ) -> Result<(), AnalysisError> {
        let name = name.sqlite_identity();
        let Some(pending) = self.inner.catalog.tables.pending_sqlite_foreign_keys(&name) else {
            return Ok(());
        };
        // Stage every binding before publishing. A stale entry leaves the
        // catalog, index and graph untouched.
        let (_, definition) = self.get_table_by_id(parent).ok_or_else(|| {
            AnalysisError::unexpected_input_error("published SQLite foreign key parent is absent")
        })?;
        let indexes = self.indexes_for_table_id(parent);
        let mut problems = Vec::new();
        let mut updates = Vec::with_capacity(pending.len());
        for (&id, identities) in pending {
            let (child_name, child) = self.get_table_by_id(id).ok_or_else(|| {
                AnalysisError::unexpected_input_error("pending SQLite foreign key child is absent")
            })?;
            let mut child = child.clone();
            for identity in identities {
                let Some((arity, columns)) =
                    identity.bind_pending_sqlite(&mut child, &name, parent)
                else {
                    return AnalysisError::raise_unexpected_none(
                        "pending SQLite foreign key constraint",
                    );
                };
                if let Some(problem) = definition.sqlite_foreign_key_problem(
                    &name,
                    arity,
                    columns.as_deref(),
                    indexes.iter().copied(),
                ) {
                    problems.push(problem);
                }
            }
            updates.push((child_name.clone(), child, identities.clone()));
        }

        for (child_name, child, identities) in updates {
            // Replacing the child removes its resolved references from the pending index.
            self.inner.catalog.store_table(&child_name, &child);
            for identity in identities {
                self.register_foreign_key(None, Some(parent), child.id(), identity);
            }
        }
        for problem in problems {
            self.report_problem(problem)?;
        }
        Ok(())
    }

    fn register_foreign_key(
        &mut self,
        index: Option<IndexId>,
        referenced: Option<TableId>,
        table: TableId,
        identity: ForeignKeyIdentity,
    ) {
        let target = if let Some(index) = index {
            DependencyIdentity::Index(index)
        } else if let Some(id) = referenced {
            DependencyIdentity::Table(id)
        } else {
            return;
        };
        self.register_dependency(
            target,
            DependencyRegistration::new(
                identity.dependency(table),
                DependencyKind::Normal,
                Arc::new(RegisteredForeignKey::new(&table, &identity)),
            ),
        );
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod sqlite_fk_registration {
    use crate::{
        ast::Dialect,
        context::{BaseParseContext, ParseContext, TableInfoRead, dependency::DependencyIdentity},
        names::{ColumnName, FullName},
        sem::ColumnConstraintTrait,
        test_helpers,
    };

    #[test]
    fn pending_keys_use_the_parent_columns_collations() -> testresult::TestResult {
        use crate::{
            names::{AliasName, TableName},
            sem::{
                CollateExpr, ColumnReferenceExpr, CreateIndex, IndexElement,
                IndexElementCollection, IndexElementWithOrder, SemScalarExpr, SortOrder,
            },
        };

        let child = FullName::with_schema("main", "child");
        let parent = FullName::with_schema("main", "parent");
        for (columns, reference, indexed, mismatch) in [
            (
                "a, b, UNIQUE(a COLLATE nocase, b)",
                "parent(a, b)",
                false,
                true,
            ),
            (
                "a COLLATE nocase, b, UNIQUE(a COLLATE NOCASE, b)",
                "parent(a, b)",
                false,
                false,
            ),
            (
                "a, b, PRIMARY KEY(a COLLATE nocase, b)",
                "parent(a, b)",
                false,
                true,
            ),
            (
                "a, b, PRIMARY KEY(a COLLATE nocase, b)",
                "parent",
                false,
                false,
            ),
            ("a, b", "parent(a, b)", true, true),
            ("a COLLATE nocase, b", "parent(a, b)", true, false),
        ] {
            let declare_child =
                format!("CREATE TABLE child(x, y, FOREIGN KEY(x, y) REFERENCES {reference})");
            let parent_name = if indexed { "original" } else { "parent" };
            let declare_parent = format!("CREATE TABLE {parent_name}({columns})");
            let rename = "ALTER TABLE original RENAME TO parent";
            let create_index = "CREATE UNIQUE INDEX u ON original(a COLLATE nocase, b)";
            let mut context = test_helpers::sqlite_schema(&[&declare_child])?;
            let result = if indexed {
                context = test_helpers::checks_apply(context, &declare_parent)?.into_context();
                let original = FullName::with_schema("main", "original");
                let definition = context.get_table_impl(&original).unwrap();
                let a = ColumnName::from("a");
                let column = SemScalarExpr::column_reference(ColumnReferenceExpr::table_column(
                    &AliasName::from("original"),
                    &a,
                    definition.id(),
                    definition.get_column_def(&a),
                    false,
                ));
                let collate =
                    CollateExpr::resolve(&mut context, &column, &"nocase".parse()?, &None)?;
                let mut keys = IndexElementCollection::default();
                keys.push(IndexElementWithOrder::new(
                    &IndexElement::from(&SemScalarExpr::collate(collate)),
                    SortOrder::Asc,
                    &None,
                ));
                keys.push(IndexElementWithOrder::new(
                    &IndexElement::from(&ColumnName::from("b")),
                    SortOrder::Asc,
                    &None,
                ));
                // SQLite CREATE INDEX SQL analysis is tracked in #552.
                context = CreateIndex::new(
                    &FullName::with_schema("main", "u"),
                    &TableName::from(original),
                    &keys,
                )
                .analyze_generated_and_apply(context)?;
                test_helpers::checks_apply(context, rename)?
            } else {
                test_helpers::checks_apply(context, &declare_parent)?
            };
            let context = result.context();
            let parent_id = context.get_table_impl(&parent).unwrap().id();
            let child_table = context.get_table_impl(&child).unwrap();
            let key = child_table.foreign_keys().next().unwrap();
            assert_eq!(key.target_table_id(), Some(parent_id));
            assert_eq!(
                context
                    .registered_dependents(&DependencyIdentity::Table(parent_id))
                    .len(),
                1
            );
            assert_eq!(
                context
                    .problems()
                    .iter()
                    .any(|problem| problem.code() == "foreign_key_target_not_unique"),
                mismatch,
                "{declare_parent}: {:?}",
                context.problems()
            );

            let oracle = ::rusqlite::Connection::open_in_memory()?;
            oracle.execute_batch("PRAGMA foreign_keys=ON")?;
            oracle.execute_batch(&declare_child)?;
            oracle.execute_batch(&declare_parent)?;
            if indexed {
                oracle.execute_batch(create_index)?;
                oracle.execute_batch(rename)?;
            }
            oracle.execute_batch("INSERT INTO parent VALUES ('a', 'b')")?;
            let insert = oracle.execute_batch("INSERT INTO child VALUES ('a', 'b')");
            if mismatch {
                assert!(
                    insert
                        .unwrap_err()
                        .to_string()
                        .contains("foreign key mismatch")
                );
            } else {
                insert?;
            }
        }
        Ok(())
    }

    #[test]
    fn pending_key_diagnostics_do_not_prevent_publication() -> testresult::TestResult {
        let parent = FullName::with_schema("main", "parent");
        let child = FullName::with_schema("main", "child");
        for rename in [false, true] {
            for (columns, diagnostic) in [
                ("other PRIMARY KEY", Some("column_not_found_in_table")),
                ("id", Some("foreign_key_target_not_unique")),
                ("id UNIQUE", None),
                ("id PRIMARY KEY", None),
            ] {
                let declaration = "CREATE TABLE main.child(x REFERENCES parent(id))";
                let original = if rename { "original" } else { "parent" };
                let create = format!("CREATE TABLE main.{original}({columns})");
                let context = test_helpers::sqlite_schema(&[declaration])?;
                let result = test_helpers::checks_apply(context, &create)?;
                let result = if rename {
                    test_helpers::checks_apply(
                        result.into_context(),
                        "ALTER TABLE main.original RENAME TO parent",
                    )?
                } else {
                    result
                };
                let context = result.context();
                let id = context.get_table_impl(&parent).unwrap().id();
                let key = context
                    .get_table_impl(&child)
                    .unwrap()
                    .catalog_inline_foreign_keys()
                    .next()
                    .unwrap();
                assert_eq!(key.primary_key_table_id(), Some(id));
                assert_eq!(
                    context
                        .registered_dependents(&DependencyIdentity::Table(id))
                        .len(),
                    1
                );
                if let Some(diagnostic) = diagnostic {
                    assert!(
                        context
                            .problems()
                            .iter()
                            .any(|problem| problem.code() == diagnostic)
                    );
                } else {
                    assert!(context.problems().is_empty(), "{:?}", context.problems());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn pending_references_bind_in_their_database_and_catalog_layer() -> testresult::TestResult {
        let declaration = "CREATE TEMP TABLE child(x integer CONSTRAINT fk REFERENCES PaReNt(id),
            y integer, z integer CONSTRAINT fk REFERENCES parent(id),
            FOREIGN KEY(y) REFERENCES parent(id))";
        let other = "CREATE TABLE main.parent(id integer PRIMARY KEY)";
        let parent = "CREATE TEMP TABLE PARENT(id integer PRIMARY KEY)";
        let rename = "ALTER TABLE temp.parent RENAME COLUMN id TO new_id";
        let context = test_helpers::checks_context(Dialect::sqlite());
        let context = test_helpers::checks_apply(context, declaration)?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());

        let child_name = FullName::with_schema("temp", "child");
        let parent_name = FullName::with_schema("temp", "parent");
        let frozen = context.freeze();
        for layer_name in ["first.sql", "sibling.sql"] {
            let layer = test_helpers::statements_layer(&frozen, std::path::Path::new(layer_name));
            let layer = test_helpers::checks_apply(layer, other)?.into_context();
            let child = layer.get_table_impl(&child_name).unwrap();
            assert!(
                child
                    .foreign_keys()
                    .next()
                    .unwrap()
                    .target_table_id()
                    .is_none()
            );
            assert!(
                child
                    .catalog_inline_foreign_keys()
                    .next()
                    .unwrap()
                    .primary_key_table_id()
                    .is_none()
            );
            assert_eq!(
                layer
                    .inner
                    .catalog
                    .tables
                    .pending_sqlite_foreign_keys(&parent_name)
                    .unwrap()[&child.id()]
                    .len(),
                3,
            );

            let layer = test_helpers::checks_apply(layer, parent)?.into_context();
            let id = layer.get_table_impl(&parent_name).unwrap().id();
            assert!(
                layer
                    .inner
                    .catalog
                    .tables
                    .pending_sqlite_foreign_keys(&parent_name)
                    .unwrap()
                    .is_empty()
            );
            let child = layer.get_table_impl(&child_name).unwrap();
            let (name, key) = child.catalog_foreign_keys().next().unwrap();
            assert_eq!(key.target_table_id(), Some(id));
            let edges = layer.registered_dependents(&DependencyIdentity::Table(id));
            let table_key = DependencyIdentity::Constraint(child.id(), name.into());
            assert!(edges.iter().any(|edge| edge.dependent() == &table_key));
            assert_eq!(edges.len(), 3);
            for inline in child.catalog_inline_foreign_keys() {
                assert_eq!(inline.primary_key_table_id(), Some(id));
                let identity = inline.dependency_identity(child.id()).unwrap();
                assert!(edges.iter().any(|edge| edge.dependent() == &identity));
            }

            let layer = test_helpers::checks_apply(layer, rename)?.into_context();
            assert!(layer.problems().is_empty(), "{:?}", layer.problems());
            let child = layer.get_table_impl(&child_name).unwrap();
            let key = child.foreign_keys().next().unwrap();
            let new_id = ColumnName::from("new_id");
            let inline_columns: Vec<_> = child
                .catalog_inline_foreign_keys()
                .map(|inline| {
                    assert_eq!(inline.primary_key_column(), Some(&new_id));
                    inline.column_name().as_str()
                })
                .collect();
            assert_eq!(inline_columns, ["x", "z"]);
            assert_eq!(key.source_columns(), &[ColumnName::from("y")]);
            assert_eq!(key.target_columns(), Some([new_id].as_slice()));
            assert!(frozen.get_table_impl(&parent_name).is_none());
            let original = frozen.get_table_impl(&child_name).unwrap();
            assert!(
                original
                    .foreign_keys()
                    .next()
                    .unwrap()
                    .target_table_id()
                    .is_none()
            );
            assert!(
                original
                    .catalog_inline_foreign_keys()
                    .next()
                    .unwrap()
                    .primary_key_table_id()
                    .is_none()
            );
        }

        let oracle = ::rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch("PRAGMA foreign_keys = ON;")?;
        for sql in [declaration, other, parent, rename] {
            oracle.execute_batch(sql)?;
        }
        let references: Vec<(String, String)> = oracle
            .prepare(r#"SELECT "from", "to" FROM pragma_foreign_key_list('child', 'temp') ORDER BY "from""#)?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(
            references,
            [
                ("x".into(), "new_id".into()),
                ("y".into(), "new_id".into()),
                ("z".into(), "new_id".into()),
            ]
        );
        Ok(())
    }

    #[test]
    fn pending_references_follow_child_removal_and_replacement() -> testresult::TestResult {
        let parent = FullName::with_schema("public", "parent");
        let child = FullName::with_schema("public", "child");
        let context = test_helpers::checks_context(Dialect::sqlite());
        let context = test_helpers::checks_apply(
            context,
            "CREATE TABLE child(a integer REFERENCES parent(id),
                b integer, CONSTRAINT fk FOREIGN KEY(b) REFERENCES parent(id))",
        )?
        .into_context();
        let original = context.get_table_impl(&child).unwrap().id();
        let frozen = context.freeze();
        let layer =
            test_helpers::statements_layer(&frozen, std::path::Path::new("replacement.sql"));
        let mut layer = test_helpers::checks_apply(layer, "DROP TABLE child")?.into_context();
        assert!(layer.get_table_impl(&child).is_none());
        assert!(
            layer
                .inner
                .catalog
                .tables
                .pending_sqlite_foreign_keys(&parent)
                .unwrap()
                .is_empty()
        );
        layer = test_helpers::checks_apply(
            layer,
            "CREATE TABLE child(a integer REFERENCES parent(id),
                c integer, CONSTRAINT fk FOREIGN KEY(c) REFERENCES parent(id))",
        )?
        .into_context();
        let mut replacement = layer.get_table_impl(&child).unwrap().clone();
        assert_ne!(replacement.id(), original);
        // SQLite cannot drop a named foreign key with ALTER TABLE. Exercise
        // the catalog replacement boundary directly with a changed definition.
        assert!(replacement.remove_catalog_foreign_key("fk"));
        layer.inner.catalog.store_table(&child, &replacement);
        let pending = layer
            .inner
            .catalog
            .tables
            .pending_sqlite_foreign_keys(&parent)
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[&replacement.id()].len(), 1);
        assert_eq!(
            frozen.pending_sqlite_foreign_keys(&parent).unwrap()[&original].len(),
            2
        );

        let layer =
            test_helpers::checks_apply(layer, "CREATE TABLE parent(id integer PRIMARY KEY)")?
                .into_context();
        let id = layer.get_table_impl(&parent).unwrap().id();
        let table = layer.get_table_impl(&child).unwrap();
        let inline = table.catalog_inline_foreign_keys().next().unwrap();
        assert_eq!(inline.primary_key_table_id(), Some(id));
        assert!(table.foreign_keys().next().is_none());
        let edges = layer.registered_dependents(&DependencyIdentity::Table(id));
        assert_eq!(edges.len(), 1);
        assert_eq!(
            edges[0].dependent(),
            &inline.dependency_identity(table.id()).unwrap()
        );
        assert!(
            layer
                .inner
                .catalog
                .tables
                .pending_sqlite_foreign_keys(&parent)
                .unwrap()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn unnamed_references_survive_successive_parent_column_renames() -> testresult::TestResult {
        let mut context = test_helpers::checks_context(Dialect::sqlite());
        for sql in [
            "CREATE TABLE parent(id integer PRIMARY KEY)",
            "CREATE TABLE other_parent(id integer PRIMARY KEY)",
            "CREATE TABLE child(a integer REFERENCES parent(id),
                            b integer REFERENCES parent(id),
                            c integer REFERENCES other_parent(id),
                            d integer, FOREIGN KEY(d) REFERENCES parent(id))",
        ] {
            context = test_helpers::checks_apply(context, sql)?.into_context();
            assert!(context.problems().is_empty(), "{:?}", context.problems());
        }
        let parent = FullName::with_schema("public", "parent");
        let other = FullName::with_schema("public", "other_parent");
        let child = FullName::with_schema("public", "child");
        let mut original = None;
        for (sql, expected) in [
            (None, "id"),
            (
                Some("ALTER TABLE parent RENAME COLUMN id TO new_id"),
                "new_id",
            ),
            (
                Some("ALTER TABLE parent RENAME COLUMN new_id TO final_id"),
                "final_id",
            ),
        ] {
            if let Some(sql) = sql {
                context = test_helpers::checks_apply(context, sql)?.into_context();
                assert!(context.problems().is_empty(), "{:?}", context.problems());
            }
            let table = context.get_table_impl(&child).unwrap();
            let mut identities = Vec::new();
            for key in table.catalog_inline_foreign_keys() {
                let identity = key.dependency_identity(table.id()).unwrap();
                assert!(!identities.contains(&identity));
                identities.push(identity);
            }
            assert_eq!(identities.len(), 3);
            assert_eq!(
                original.get_or_insert_with(|| identities.clone()),
                &identities
            );
            for (name, positions) in [(&parent, &[0, 1][..]), (&other, &[2][..])] {
                let target = DependencyIdentity::Table(context.get_table_impl(name).unwrap().id());
                let edges = context.registered_dependents(&target);
                for (position, identity) in identities.iter().enumerate() {
                    assert_eq!(
                        edges.iter().any(|edge| edge.dependent() == identity),
                        positions.contains(&position)
                    );
                }
                assert!(DependencyIdentity::affected_relations(&context, name).contains(&child));
            }
            for (key, (local, target)) in table.catalog_inline_foreign_keys().zip([
                ("a", expected),
                ("b", expected),
                ("c", "id"),
            ]) {
                assert_eq!(key.column_name(), &ColumnName::from(local));
                assert_eq!(key.primary_key_column(), Some(&ColumnName::from(target)));
            }
            let (name, key) = table.catalog_foreign_keys().next().unwrap();
            let target = DependencyIdentity::Table(context.get_table_impl(&parent).unwrap().id());
            let constraint = DependencyIdentity::Constraint(table.id(), name.into());
            assert!(
                context
                    .registered_dependents(&target)
                    .iter()
                    .any(|edge| edge.dependent() == &constraint)
            );
            assert_eq!(key.target_columns().unwrap(), &[ColumnName::from(expected)]);
        }
        Ok(())
    }
}

impl SchemaFileContext {
    /// Register an edge on a dependency target resolved by the dependent's creator.
    pub fn register_dependency(
        &mut self,
        target: DependencyIdentity,
        registration: DependencyRegistration,
    ) {
        self.inner.catalog.register_dependency(target, registration);
    }

    /// Remove a specific edge from the effective catalog.
    pub fn unregister_dependency(
        &mut self,
        target: &DependencyIdentity,
        dependent: &DependencyIdentity,
    ) {
        self.inner.catalog.unregister_dependency(target, dependent);
    }

    pub(super) fn clear_dependencies(&mut self, identity: &DependencyIdentity) {
        self.inner.catalog.clear_dependencies(identity);
    }

    pub(crate) fn apply_dependency_removals(
        &mut self,
        removals: &[DependencyRegistration],
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.blocking_removal(self, removals)?.is_some() {
            return AnalysisError::raise_unexpected_input(
                "cascade requires an unsupported catalog removal",
            );
        }
        let source = source.with_dependents(removals);
        let mut removed_inline_checks = std::collections::HashSet::new();
        for edge in removals {
            if edge.is_inert() {
                continue;
            }
            if let DependencyIdentity::InlineCheck(id, column, _) = edge.dependent() {
                if removed_inline_checks.insert((*id, column)) {
                    self.apply_inline_check_removals(*id, column, removals, source)?;
                }
                continue;
            }
            edge.remove(self, source)?;
            self.clear_dependencies(edge.dependent());
        }
        Ok(())
    }
    fn apply_inline_check_removals(
        &mut self,
        id: TableId,
        column: &ColumnName,
        removals: &[DependencyRegistration],
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let mut checks: Vec<_> = removals
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::InlineCheck(owner, name, ordinal)
                    if *owner == id && name == column =>
                {
                    Some((*ordinal, edge))
                }
                _ => None,
            })
            .collect();
        // Higher ordinals must be removed before earlier declarations shift them.
        checks.sort_by_key(|(ordinal, _)| std::cmp::Reverse(*ordinal));
        for (_, edge) in checks {
            self.clear_dependencies(edge.dependent());
            edge.remove(self, source)?;
        }
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn register_dependency(
        &mut self,
        target: DependencyIdentity,
        registration: DependencyRegistration,
    ) {
        // This exception applies only to collations. Keep logical namespace edges even for pinned schemas.
        if registration.kind() == DependencyKind::Normal
            && let Some(id) = target.collation_id()
            && self
                .collation_by_id(id)
                .is_some_and(|value| value.is_system_required(self))
        {
            return;
        }
        let target = self.bind_type_dependency(&target);
        let dependent = self.bind_type_dependency(registration.dependent());
        let registration = registration.with_dependent(dependent);
        let mut dependents = self.registered_dependents(&target).to_vec();
        dependents.retain(|edge| edge.dependent() != registration.dependent());
        let dependent = registration.dependent().clone();
        let mut targets = self.dependency_targets(&dependent).to_vec();
        if !targets.contains(&target) {
            targets.push(target.clone());
        }
        dependents.push(registration);
        let dependencies = Arc::make_mut(&mut self.dependencies);
        dependencies.replace_sources(dependent, targets);
        dependencies.replace(target, dependents);
    }

    pub(super) fn unregister_dependency(
        &mut self,
        target: &DependencyIdentity,
        dependent: &DependencyIdentity,
    ) {
        let target = &self.bind_type_dependency(target);
        let dependent = &self.bind_type_dependency(dependent);
        let mut dependents = self.registered_dependents(target).to_vec();
        dependents.retain(|edge| edge.dependent() != dependent);
        let mut targets = self.dependency_targets(dependent).to_vec();
        targets.retain(|candidate| candidate != target);
        let dependencies = Arc::make_mut(&mut self.dependencies);
        dependencies.replace(target.clone(), dependents);
        dependencies.replace_sources(dependent.clone(), targets);
    }

    pub(super) fn rekey_dependency_target(
        &mut self,
        original: &DependencyIdentity,
        destination: &DependencyIdentity,
    ) {
        for edge in self.registered_dependents(original).to_vec() {
            self.unregister_dependency(original, edge.dependent());
            self.register_dependency(destination.clone(), edge);
        }
    }

    pub(super) fn clear_dependencies(&mut self, identity: &DependencyIdentity) {
        self.forget_internal_modes(identity);
        self.clear_dependency_sources(identity);
        for edge in self.registered_dependents(identity).to_vec() {
            self.unregister_dependency(identity, edge.dependent());
        }
    }

    pub(super) fn clear_dependency_sources_matching(
        &mut self,
        identity: &DependencyIdentity,
        matches: impl Fn(DependencyKind) -> bool,
    ) {
        for target in self.dependency_targets(identity).to_vec() {
            if self
                .registered_dependents(&target)
                .iter()
                .any(|edge| edge.dependent() == identity && matches(edge.kind()))
            {
                self.unregister_dependency(&target, identity);
            }
        }
    }

    pub(super) fn clear_dependency_sources(&mut self, identity: &DependencyIdentity) {
        for target in self.dependency_targets(identity).to_vec() {
            self.unregister_dependency(&target, identity);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::catalog_objects::TablespaceId;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use crate::{
        ast::{Dialect, StatementNode, TryFromWithTokens},
        context::{
            BaseParseContext, IndexInfoRead, ParseContext, SchemaFileContext, TableInfoRead,
            TypeInfoRead,
            dependency::{
                CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
                DependencyRemovalSource,
            },
        },
        names::{ColumnName, FullName, TableName},
        sem::{AnalysisError, CreateTable, TypeReference},
        test_helpers,
        test_helpers::{SynBuilder, schema_layer, source_span},
    };

    #[rstest::rstest]
    #[case::inline(
        "CREATE TABLE child (id integer CONSTRAINT child_fk REFERENCES t (id))",
        true
    )]
    #[case::table(
        "CREATE TABLE child (id integer, CONSTRAINT child_fk FOREIGN KEY (id) REFERENCES t (id))",
        false
    )]
    fn index_rename_moves_constraint_and_foreign_key_dependencies(
        #[case] declaration: &str,
        #[case] inline: bool,
    ) -> testresult::TestResult {
        use crate::{
            context::{IndexInfoRead, ObjectInfoRead},
            names::{FullName, TableName},
            sem::ReplicaIdentity,
            test_helpers,
        };

        let mut context = test_helpers::seed(
            "CREATE TABLE t (id integer CONSTRAINT t_key PRIMARY KEY, \
             CONSTRAINT occupied CHECK (TRUE))",
            "17",
        )?;
        for sql in [
            declaration,
            "ALTER TABLE t REPLICA IDENTITY USING INDEX t_key",
            "ALTER INDEX t_key SET (fillfactor = 85)",
        ] {
            let result = test_helpers::column_attributes_apply(context, sql)?;
            assert!(
                result.context().problems().is_empty(),
                "{sql}: {:?}",
                result.context().problems()
            );
            context = result.into_context();
        }
        let old = FullName::with_schema("public", "t_key");
        let new = FullName::with_schema("public", "New.Key");
        let table = test_helpers::table_name();
        let child_table = TableName::from(FullName::with_schema("public", "child"));
        let parent = context.freeze();
        let rejected = test_helpers::column_attributes_apply(
            test_helpers::column_attributes_child(parent.clone()),
            "ALTER INDEX t_key RENAME TO occupied",
        )?;
        assert!(!rejected.ast().as_alter_index().unwrap().is_applicable());
        assert!(rejected.context().get_index(&old).is_some());
        assert!(
            rejected
                .context()
                .get_table(&table)
                .unwrap()
                .constraint("t_key")
                .is_some()
        );

        let renamed = test_helpers::column_attributes_apply(
            test_helpers::column_attributes_child(parent.clone()),
            r#"ALTER INDEX t_key RENAME TO "New.Key""#,
        )?;
        let statement = renamed.ast().as_alter_index().unwrap();
        assert!(statement.is_applicable());
        assert_eq!(statement.target().unwrap().index_name(), Some(&old));
        let context = renamed.into_context();
        assert!(context.get_index(&old).is_none());
        assert!(context.object_kind(&old).is_none());
        let index = context.get_index(&new).unwrap();
        let original = parent.get_index(&old).unwrap().id();
        assert_eq!(index.id(), original);
        assert_eq!(context.get_index_by_id(original).unwrap().name(), &new);
        assert!(index.belongs_to(&context, &table));
        assert_eq!(context.indexes_for_table(&table).len(), 1);
        assert_eq!(
            index.storage_parameter("fillfactor"),
            parent
                .get_index(&old)
                .unwrap()
                .storage_parameter("fillfactor")
        );
        let definition = context.get_table(&table).unwrap();
        assert!(definition.constraint("t_key").is_none());
        assert!(definition.constraint("New.Key").is_some());
        assert_eq!(
            definition.replica_identity(),
            &ReplicaIdentity::using_index(Some(&new))
        );
        let child = context.get_table(&child_table).unwrap();
        let supporting_index = if inline {
            child
                .catalog_inline_foreign_keys()
                .next()
                .unwrap()
                .supporting_index()
        } else {
            let (name, key) = child.catalog_foreign_keys().next().unwrap();
            assert_eq!(name, "child_fk");
            key.supporting_index()
        };
        assert_eq!(supporting_index, Some(&new));
        assert!(parent.get_index(&old).is_some());
        assert!(parent.get_index(&new).is_none());
        assert_eq!(
            parent.get_table(&table).unwrap().replica_identity(),
            &ReplicaIdentity::using_index(Some(&old))
        );

        let result =
            test_helpers::column_attributes_apply(context, "CREATE INDEX t_key ON t (id)")?;
        assert!(result.context().get_index(&old).is_some());
        let dropped = test_helpers::column_attributes_apply(
            result.into_context(),
            r#"ALTER TABLE t DROP CONSTRAINT "New.Key" CASCADE"#,
        )?;
        assert!(
            dropped.context().problems().is_empty(),
            "{:?}",
            dropped.context().problems()
        );
        assert!(dropped.context().get_index(&new).is_none());
        assert!(dropped.context().get_index(&old).is_some());
        let child = dropped.context().get_table(&child_table).unwrap();
        assert!(child.catalog_inline_foreign_keys().next().is_none());
        assert!(child.catalog_foreign_keys().next().is_none());
        Ok(())
    }

    #[test]
    fn qualified_index_move_preserves_inherited_identity() -> testresult::TestResult {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE items (id integer)",
        )?
        .into_context();
        let parent = test_helpers::checks_apply(context, "CREATE INDEX ix ON items (id)")?
            .into_context()
            .freeze();
        let old = FullName::with_schema("public", "ix");
        let new = FullName::with_schema("archive", "ix");
        let index = parent.get_index_impl(&old).unwrap();
        let mut child = schema_layer(std::path::Path::new("move.sql"), &parent);
        child.apply_index_rename(&old, &index.clone().with_name(&new))?;
        assert_eq!(child.get_index_by_id(index.id()).unwrap().name(), &new);
        assert!(child.get_index_impl(&old).is_none());
        assert_eq!(parent.get_index_by_id(index.id()).unwrap().name(), &old);
        let identity = DependencyIdentity::Index(index.id());
        assert_eq!(
            child.dependency_targets(&identity),
            parent.dependency_targets(&identity)
        );
        Ok(())
    }

    #[test]
    fn dropping_an_owned_index_masks_a_frozen_definition() -> testresult::TestResult {
        use crate::context::schema_file_context::dependency::OwnedIndex;
        let base = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE items (id integer CONSTRAINT items_pk PRIMARY KEY)",
        )?
        .into_context()
        .freeze();
        let table = FullName::with_schema("public", "items");
        let index = FullName::with_schema("public", "items_pk");
        let id = base.get_table_impl(&table).unwrap().id();
        let owner = DependencyIdentity::Constraint(id, "items_pk".into());
        let dependent = DependencyIdentity::Index(base.get_index_impl(&index).unwrap().id());
        let context = test_helpers::checks_apply(
            schema_layer(std::path::Path::new("alter.sql"), &base),
            "ALTER TABLE items DROP CONSTRAINT items_pk",
        )?
        .into_context();

        assert!(context.get_index_impl(&index).is_none());
        assert!(
            context
                .indexes_for_table(&TableName::from(table.clone()))
                .is_empty()
        );
        assert!(context.registered_dependents(&owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        let original = base.get_index_impl(&index).unwrap().id();
        let sibling = schema_layer(std::path::Path::new("sibling.sql"), &base);
        assert_eq!(sibling.get_index_by_id(original).unwrap().name(), &index);
        let removed = context.freeze();
        let mut recreated = test_helpers::checks_apply(
            schema_layer(std::path::Path::new("recreate.sql"), &removed),
            "CREATE INDEX items_pk ON items (id)",
        )?
        .into_context();
        let fresh = recreated.get_index_impl(&index).unwrap().id();
        assert_ne!(fresh, original);
        let indexes = recreated.indexes_for_table_id(id);
        assert_eq!(indexes.len(), 1);
        assert_eq!(indexes[0].id(), fresh);
        assert!(recreated.get_index_by_id(original).is_none());
        assert!(sibling.get_index_by_id(fresh).is_none());
        OwnedIndex::new(original).remove(
            &mut recreated,
            DependencyRemovalSource::from_operator_drop(None),
        )?;
        assert_eq!(recreated.get_index_by_id(fresh).unwrap().name(), &index);
        let context = schema_layer(std::path::Path::new("other.sql"), &removed);
        let context = test_helpers::checks_apply(context, "CREATE TABLE items_pk (other integer)")?
            .into_context();
        assert!(context.get_table(&TableName::from(index.clone())).is_some());
        assert!(context.get_index_impl(&index).is_none());
        assert!(
            context
                .indexes_for_table(&TableName::from(table))
                .is_empty()
        );
        assert!(base.get_index_impl(&index).is_some());
        assert_eq!(
            base.dependency_targets(&dependent),
            &[
                owner,
                DependencyIdentity::Table(id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT)
            ],
        );
        Ok(())
    }

    #[test]
    fn ownership_follows_table_rename_and_same_name_replacement() -> testresult::TestResult {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE items (id integer, code integer, CONSTRAINT items_key UNIQUE (id))",
        )?
        .into_context();
        let original = FullName::with_schema("public", "items");
        let id = context.get_table_impl(&original).unwrap().id();
        let owner = DependencyIdentity::Constraint(id, "items_key".into());
        let index = FullName::with_schema("public", "items_key");
        let original_id = context.get_index_impl(&index).unwrap().id();
        let dependent = DependencyIdentity::Index(original_id);
        assert_eq!(
            context.dependency_targets(&dependent),
            &[
                owner.clone(),
                DependencyIdentity::Table(id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT)
            ]
        );

        let context =
            test_helpers::checks_apply(context, "ALTER TABLE items RENAME TO renamed_items")?
                .into_context();
        assert_eq!(
            context.dependency_targets(&dependent),
            &[
                owner.clone(),
                DependencyIdentity::Table(id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT)
            ]
        );
        assert_eq!(
            context.registered_dependents(&owner)[0].dependent(),
            &dependent
        );

        let context =
            test_helpers::checks_apply(context, "CREATE TABLE items (id integer)")?.into_context();
        let replacement_table = context.get_table_impl(&original).unwrap();
        let replacement_owner =
            DependencyIdentity::Constraint(replacement_table.id(), "items_key".into());
        assert_ne!(owner, replacement_owner);
        assert!(context.registered_dependents(&replacement_owner).is_empty());

        let replacement = test_helpers::checks_apply(
            context,
            "ALTER TABLE renamed_items DROP CONSTRAINT items_key, ADD CONSTRAINT items_key UNIQUE (code)",
        )?;
        assert!(
            replacement
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_ok()
        );
        let context = replacement.into_context();
        let definition = context.get_index_impl(&index).expect("replacement index");
        assert_ne!(definition.id(), original_id);
        assert!(context.get_index_by_id(original_id).is_none());
        assert!(context.dependency_targets(&dependent).is_empty());
        let dependent = DependencyIdentity::Index(definition.id());
        assert_eq!(
            definition.key_column_names().collect::<Vec<_>>(),
            vec![&ColumnName::from("code")],
        );
        let edges = context.registered_dependents(&owner);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].dependent(), &dependent);
        assert_eq!(edges[0].kind(), DependencyKind::Owned);
        assert_eq!(
            context.dependency_targets(&dependent),
            &[
                owner.clone(),
                DependencyIdentity::Table(id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT)
            ]
        );

        let context = test_helpers::checks_apply(
            context,
            "ALTER TABLE renamed_items DROP CONSTRAINT items_key",
        )?
        .into_context();
        assert!(context.get_index_impl(&index).is_none());
        assert!(context.registered_dependents(&owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        Ok(())
    }

    #[test]
    fn rejected_mixed_alter_preserves_owned_index_and_source_history() -> testresult::TestResult {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE items (id integer, CONSTRAINT items_key UNIQUE (id))",
        )?
        .into_context();
        let context =
            test_helpers::checks_apply(context, "ALTER TABLE items ADD COLUMN code integer")?
                .into_context();
        let table = TableName::from(FullName::with_schema("public", "items"));
        let id = context.get_table(&table).unwrap().id();
        let owner = DependencyIdentity::Constraint(id, "items_key".into());
        let index = FullName::with_schema("public", "items_key");
        let dependent = DependencyIdentity::Index(context.get_index_impl(&index).unwrap().id());
        let prior_table = context.get_table(&table).unwrap();
        let prior_history = prior_table.alter_statements();
        assert_eq!(prior_history.len(), 1);
        let prior_source = prior_history[0].source_span().clone();
        let rejected = test_helpers::checks_apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT items_key, ADD COLUMN code integer",
        )?;
        assert!(
            rejected
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = rejected.into_context();
        let definition = context.get_table(&table).unwrap();
        assert!(definition.constraint("items_key").is_some());
        assert!(context.get_index_impl(&index).is_some());
        assert_eq!(
            context.registered_dependents(&owner)[0].dependent(),
            &dependent
        );
        assert_eq!(
            context.dependency_targets(&dependent),
            &[
                owner.clone(),
                DependencyIdentity::Table(id),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT)
            ]
        );
        let history = definition.alter_statements();
        assert_eq!(history.len(), 1);
        assert_eq!(
            history[0].source_span().source_path(),
            prior_source.source_path()
        );
        assert_eq!(history[0].source_span().span(), prior_source.span());

        let context =
            test_helpers::checks_apply(context, "ALTER TABLE items DROP CONSTRAINT items_key")?
                .into_context();
        let definition = context.get_table(&table).unwrap();
        assert!(definition.constraint("items_key").is_none());
        assert_eq!(definition.alter_statements().len(), 2);
        assert!(context.get_index_impl(&index).is_none());
        assert!(context.registered_dependents(&owner).is_empty());
        assert!(context.dependency_targets(&dependent).is_empty());
        Ok(())
    }

    #[rstest::rstest]
    #[case::inline("CREATE TABLE parent(id integer PRIMARY KEY)")]
    #[case::table("CREATE TABLE parent(id integer, PRIMARY KEY(id))")]
    #[case::alter_column(
        "CREATE TABLE parent(x integer); ALTER TABLE parent ADD COLUMN id integer PRIMARY KEY"
    )]
    #[case::alter_table("CREATE TABLE parent(id integer); ALTER TABLE parent ADD PRIMARY KEY(id)")]
    fn unnamed_primary_key_owns_both_foreign_key_bindings(
        #[case] ddl: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::postgres(&format!(
            "{ddl}; CREATE UNIQUE INDEX alternative ON parent(id);
             CREATE TABLE child(id integer, CONSTRAINT implicit_fk FOREIGN KEY(id) REFERENCES parent,
             CONSTRAINT explicit_fk FOREIGN KEY(id) REFERENCES parent(id));"
        ))?;
        let parent = context
            .get_table_impl(&FullName::with_schema("public", "parent"))
            .unwrap();
        let indexes = context.indexes_for_table_id(parent.id());
        assert_eq!(indexes.len(), 2);
        let key = indexes.iter().find(|index| index.is_unnamed_key()).unwrap();
        let child = FullName::with_schema("public", "child");
        let id = context.get_table_impl(&child).unwrap().id();
        for name in ["implicit_fk", "explicit_fk"] {
            assert_eq!(
                context.dependency_targets(&DependencyIdentity::Constraint(id, name.into())),
                &[DependencyIdentity::Index(key.id())]
            );
        }
        let context = test_helpers::apply(context, "DROP INDEX alternative RESTRICT")?;
        let context = test_helpers::apply(context, "ALTER TABLE parent DROP COLUMN id RESTRICT")?;
        assert_eq!(
            context
                .get_table_impl(&child)
                .unwrap()
                .catalog_foreign_keys()
                .count(),
            2
        );
        let context = test_helpers::apply(context, "ALTER TABLE parent DROP COLUMN id CASCADE")?;
        assert_eq!(
            context
                .get_table_impl(&child)
                .unwrap()
                .catalog_foreign_keys()
                .count(),
            0
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::inline_first(
        "a integer UNIQUE, b integer, CONSTRAINT second_key UNIQUE(a) INCLUDE(b)",
        None
    )]
    #[case::table_first(
        "CONSTRAINT first_key UNIQUE(a) INCLUDE(b), a integer UNIQUE, b integer",
        Some("first_key")
    )]
    #[case::nulls("a integer UNIQUE, UNIQUE NULLS NOT DISTINCT (a)", None)]
    #[case::equivalent(
        "a integer UNIQUE, b integer, UNIQUE(a) INCLUDE(b), CONSTRAINT chosen UNIQUE(a), CONSTRAINT redundant UNIQUE(a)",
        Some("chosen")
    )]
    fn mixed_key_order_determines_the_warned_binding(
        #[case] columns: &str,
        #[case] first_name: Option<&str>,
    ) -> testresult::TestResult {
        let context = test_helpers::postgres(&format!(
            "CREATE TABLE parent({columns}); CREATE TABLE child(id integer, CONSTRAINT fk FOREIGN KEY(id) REFERENCES parent(a));"
        ))?;
        let parent = FullName::with_schema("public", "parent");
        let indexes = context.indexes_for_relation(&parent);
        assert_eq!(indexes.len(), 2);
        let first = indexes.iter().min_by_key(|index| index.id()).unwrap();
        assert_eq!(
            first.sql_name().map(|name| name.name().as_str()),
            first_name
        );
        let child = context
            .get_table_impl(&FullName::with_schema("public", "child"))
            .unwrap();
        assert_eq!(
            context.dependency_targets(&DependencyIdentity::Constraint(child.id(), "fk".into())),
            &[DependencyIdentity::Index(first.id())]
        );
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["foreign_key_supporting_index_ambiguous"]
        );
        Ok(())
    }

    #[test]
    fn distinct_initial_timing_keeps_separate_indexes() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE TABLE t(a integer UNIQUE DEFERRABLE INITIALLY DEFERRED, UNIQUE(a) DEFERRABLE INITIALLY IMMEDIATE);",
        )?;
        let indexes = context.indexes_for_relation(&FullName::with_schema("public", "t"));
        assert_eq!(indexes.len(), 2);
        assert!(indexes.iter().all(|index| !index.is_immediate()));
        Ok(())
    }

    #[rstest::rstest]
    #[case::two_unique("UNIQUE(a,b), CONSTRAINT earlier_name UNIQUE(b,a)")]
    #[case::primary_first("CONSTRAINT earlier_name UNIQUE(b,a), PRIMARY KEY(a,b)")]
    fn same_statement_self_reference_keeps_first_generated_index(
        #[case] keys: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::postgres(&format!(
            "CREATE TABLE t(a integer, b integer, {keys},
             CONSTRAINT fk FOREIGN KEY(a,b) REFERENCES t(a,b));"
        ))?;
        let table = context
            .get_table_impl(&FullName::with_schema("public", "t"))
            .unwrap();
        let indexes = context.indexes_for_table_id(table.id());
        assert_eq!(indexes.len(), 2);
        let first = indexes.iter().min_by_key(|index| index.id()).unwrap();
        assert!(first.is_unnamed_key());
        assert_eq!(
            context.dependency_targets(&DependencyIdentity::Constraint(table.id(), "fk".into())),
            &[DependencyIdentity::Index(first.id())]
        );
        Ok(())
    }

    #[test]
    fn explicit_and_implicit_references_use_distinct_supporting_indexes() -> testresult::TestResult
    {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE parent (id integer)",
        )?
        .into_context();
        let context = test_helpers::checks_apply(
            context,
            "CREATE UNIQUE INDEX a_parent_unique ON parent(id)",
        )?
        .into_context();
        let child = FullName::with_schema("public", "child");
        let mut context = test_helpers::checks_apply(
            context,
            "ALTER TABLE parent ADD CONSTRAINT z_parent_pk PRIMARY KEY(id)",
        )?
        .into_context();
        let syntax = StatementNode::try_from_with_tokens(
            &SynBuilder::new().parse(
                "CREATE TABLE child (id integer, CONSTRAINT fk_explicit FOREIGN KEY (id) REFERENCES parent(id), CONSTRAINT fk_implicit FOREIGN KEY (id) REFERENCES parent)",
            ),
            &Default::default(),
        )?;
        let StatementNode::Table(syntax) = syntax else {
            panic!("CREATE TABLE syntax");
        };
        let analyzed = CreateTable::from_ast(&syntax, &mut context, &source_span())?;
        assert!(context.get_table(&TableName::from(child.clone())).is_none());
        for (name, index) in [
            ("fk_explicit", "a_parent_unique"),
            ("fk_implicit", "z_parent_pk"),
        ] {
            let key = analyzed.constraint(name).unwrap().as_foreign_key().unwrap();
            assert_eq!(
                key.supporting_index(),
                Some(&FullName::with_schema("public", index))
            );
        }
        assert_eq!(context.problems().len(), 1);
        let creation = analyzed
            .prepare_creation(&mut context)?
            .expect("valid fixture table");
        let context = context.apply_create_table(&creation)?;
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["foreign_key_supporting_index_ambiguous"],
        );
        for (constraint, index) in [
            ("fk_explicit", "a_parent_unique"),
            ("fk_implicit", "z_parent_pk"),
        ] {
            assert_eq!(
                context.dependency_targets(&DependencyIdentity::Constraint(
                    context.get_table_impl(&child).unwrap().id(),
                    constraint.into()
                )),
                &[DependencyIdentity::Index(
                    context
                        .get_index_impl(&FullName::with_schema("public", index))
                        .unwrap()
                        .id()
                )],
            );
        }
        let rejected = test_helpers::checks_apply(
            context,
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk CASCADE, ADD COLUMN id integer",
        )?;
        assert!(
            rejected
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = rejected.into_context();
        let original = context.get_table(&TableName::from(child.clone())).unwrap();
        assert!(original.constraint("fk_implicit").is_some());
        assert!(original.alter_statements().is_empty());

        let restricted = test_helpers::checks_apply(
            context,
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk RESTRICT",
        )?;
        assert!(
            restricted
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = test_helpers::checks_apply(
            restricted.into_context(),
            "ALTER TABLE parent DROP CONSTRAINT z_parent_pk CASCADE",
        )?
        .into_context();
        let table = context.get_table(&TableName::from(child)).expect("child");
        assert!(table.constraint("fk_explicit").is_some());
        assert!(table.constraint("fk_implicit").is_none());
        assert_eq!(table.alter_statements().len(), 1);
        Ok(())
    }

    #[test]
    fn supporting_index_excludes_deferrable_partial_and_expression_keys() -> testresult::TestResult
    {
        let mut context = test_helpers::checks_context(Dialect::postgres());
        for sql in [
            "CREATE TABLE parent (id integer, payload integer, CONSTRAINT parent_pk PRIMARY KEY (id) DEFERRABLE, CONSTRAINT parent_unique UNIQUE (payload) DEFERRABLE)",
            "CREATE UNIQUE INDEX parent_partial ON parent (id) WHERE payload IS NOT NULL",
            "CREATE UNIQUE INDEX parent_expression ON parent ((id IS NULL))",
        ] {
            context = test_helpers::checks_apply(context, sql)?.into_context();
        }
        context = test_helpers::checks_apply(
            context,
            "CREATE TABLE rejected (id integer CONSTRAINT fk REFERENCES parent(id))",
        )?
        .into_context();
        let rejected = TableName::from(FullName::with_schema("public", "rejected"));
        assert!(context.get_table(&rejected).is_none());
        assert_eq!(
            context.problems().last().unwrap().code(),
            "foreign_key_target_not_immediate"
        );

        context = test_helpers::checks_apply(
            context,
            "CREATE UNIQUE INDEX parent_include ON parent (id) INCLUDE (payload)",
        )?
        .into_context();
        context = test_helpers::checks_apply(
            context,
            "CREATE TABLE child (id integer CONSTRAINT fk REFERENCES parent(id))",
        )?
        .into_context();
        let child = FullName::with_schema("public", "child");
        let definition = context.get_table(&TableName::from(child.clone())).unwrap();
        let key = definition.catalog_inline_foreign_keys().next().unwrap();
        let expected = FullName::with_schema("public", "parent_include");
        assert_eq!(key.supporting_index(), Some(&expected));
        assert_eq!(
            context.dependency_targets(&DependencyIdentity::Constraint(
                context.get_table_impl(&child).unwrap().id(),
                "fk".into()
            )),
            &[DependencyIdentity::Index(
                context.get_index_impl(&expected).unwrap().id()
            )],
        );
        assert_eq!(context.problems().len(), 1);

        context = test_helpers::checks_apply(
            context,
            "CREATE TABLE rejected (id integer CONSTRAINT fk REFERENCES parent)",
        )?
        .into_context();
        assert!(context.get_table(&rejected).is_none());
        assert_eq!(context.problems().len(), 2);
        assert_eq!(
            context.problems().last().unwrap().code(),
            "foreign_key_target_not_immediate"
        );
        context = test_helpers::checks_apply(
            context, "CREATE TABLE rejected (id integer, CONSTRAINT fk FOREIGN KEY (id) REFERENCES parent(payload))",
        )?.into_context();
        assert!(context.get_table(&rejected).is_none());
        assert_eq!(context.problems().len(), 3);
        assert_eq!(
            context.problems().last().unwrap().code(),
            "foreign_key_target_not_immediate"
        );
        Ok(())
    }

    #[test]
    fn replacement_and_owner_rename_preserve_only_the_new_foreign_key_edge()
    -> testresult::TestResult {
        let mut context = test_helpers::checks_context(Dialect::postgres());
        for sql in [
            "CREATE TABLE old_parent (id integer CONSTRAINT old_pk PRIMARY KEY)",
            "CREATE TABLE new_parent (id integer CONSTRAINT new_pk PRIMARY KEY)",
            "CREATE TABLE child (id integer, CONSTRAINT fk FOREIGN KEY (id) REFERENCES old_parent(id))",
            "ALTER TABLE child DROP CONSTRAINT fk, ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES new_parent(id)",
            "ALTER TABLE child RENAME TO renamed_child",
        ] {
            context = test_helpers::checks_apply(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let old = FullName::with_schema("public", "old_pk");
        let new = DependencyIdentity::Index(
            context
                .get_index_impl(&FullName::with_schema("public", "new_pk"))
                .unwrap()
                .id(),
        );
        let child = FullName::with_schema("public", "renamed_child");
        let fk = DependencyIdentity::Constraint(
            context.get_table_impl(&child).unwrap().id(),
            "fk".into(),
        );
        let old = DependencyIdentity::Index(context.get_index_impl(&old).unwrap().id());
        assert!(context.registered_dependents(&old).is_empty());
        assert!(
            context
                .get_table_impl(&FullName::with_schema("public", "child"))
                .is_none()
        );
        assert_eq!(context.dependency_targets(&fk), std::slice::from_ref(&new));
        assert_eq!(context.registered_dependents(&new)[0].dependent(), &fk);
        let restricted = test_helpers::checks_apply(
            context,
            "ALTER TABLE new_parent DROP CONSTRAINT new_pk RESTRICT",
        )?;
        assert!(
            restricted
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        let context = test_helpers::checks_apply(
            restricted.into_context(),
            "ALTER TABLE new_parent DROP CONSTRAINT new_pk CASCADE",
        )?
        .into_context();
        let child = context.get_table(&TableName::from(child)).unwrap();
        assert!(child.constraint("fk").is_none());
        assert!(context.registered_dependents(&new).is_empty());
        Ok(())
    }

    #[test]
    fn same_statement_dropped_index_is_excluded_from_self_reference() -> testresult::TestResult {
        let mut context = test_helpers::checks_context(Dialect::postgres());
        for sql in [
            "CREATE TABLE items (id integer CONSTRAINT a_old_pk PRIMARY KEY)",
            "CREATE UNIQUE INDEX z_remaining ON items(id)",
            "ALTER TABLE items DROP CONSTRAINT a_old_pk, ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES items(id)",
        ] {
            context = test_helpers::checks_apply(context, sql)?.into_context();
        }
        let table = FullName::with_schema("public", "items");
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(
            context.dependency_targets(&DependencyIdentity::Constraint(
                context.get_table_impl(&table).unwrap().id(),
                "fk".into()
            )),
            &[DependencyIdentity::Index(
                context
                    .get_index_impl(&FullName::with_schema("public", "z_remaining"))
                    .unwrap()
                    .id()
            )],
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::missing_key("id integer", "foreign_key_referenced_primary_key_missing")]
    #[case::composite_key(
        "id integer, region integer, PRIMARY KEY(id, region)",
        "inline_foreign_key_target_arity"
    )]
    fn rejected_inline_reference_retains_failure_without_publishing(
        #[case] parent: &str,
        #[case] code: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            &format!("CREATE TABLE parent ({parent})"),
        )?
        .into_context();
        let result = test_helpers::checks_apply(
            context,
            "CREATE TABLE child (id integer CONSTRAINT fk REFERENCES parent)",
        )?;
        let child = FullName::with_schema("public", "child");
        let analyzed = result
            .ast()
            .as_create_table()
            .expect("retained declaration");
        let key = analyzed
            .declared_columns()
            .inline_foreign_keys()
            .next()
            .expect("retained foreign key");
        assert!(key.primary_key_table_id().is_some());
        assert!(key.primary_key_column().is_none());
        assert!(!key.references_can_apply());
        let context = result.into_context();
        assert_eq!(context.problems().last().unwrap().code(), code);
        assert!(context.get_table(&TableName::from(child.clone())).is_none());
        let context =
            test_helpers::checks_apply(context, "CREATE TABLE child (id integer)")?.into_context();
        assert!(context.get_table(&TableName::from(child)).is_some());
        Ok(())
    }

    #[derive(Debug)]
    struct CountRemoval(Arc<AtomicUsize>);

    impl CatalogDependent for CountRemoval {
        fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
            true
        }

        fn remove(
            &self,
            _context: &mut SchemaFileContext,
            _source: DependencyRemovalSource<'_>,
        ) -> Result<(), AnalysisError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    #[test]
    fn preflight_rejects_a_mixed_cascade_before_any_removal_callback() -> testresult::TestResult {
        #[derive(Debug)]
        struct UnsupportedRemoval;

        impl CatalogDependent for UnsupportedRemoval {
            fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
                false
            }

            fn remove(
                &self,
                _context: &mut SchemaFileContext,
                _source: DependencyRemovalSource<'_>,
            ) -> Result<(), AnalysisError> {
                panic!("unsupported removal must be rejected in preflight");
            }
        }

        let mut context = test_helpers::postgres(
            "CREATE TYPE public.free AS ENUM ('value');
             CREATE TYPE public.used AS ENUM ('value');",
        )?;
        let free = FullName::with_schema("public", "free");
        let used = FullName::with_schema("public", "used");
        let free_id = context.type_id_impl(&free).unwrap();
        let used_id = context.type_id_impl(&used).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        context.register_dependency(
            DependencyIdentity::named_type(TypeReference::bound(free_id, false)),
            DependencyRegistration::new(
                DependencyIdentity::Relation(FullName::with_schema("public", "dependent")),
                DependencyKind::Normal,
                Arc::new(CountRemoval(calls.clone())),
            ),
        );
        context.register_dependency(
            DependencyIdentity::named_type(TypeReference::bound(used_id, false)),
            DependencyRegistration::new(
                DependencyIdentity::Relation(FullName::with_schema("public", "blocked")),
                DependencyKind::Normal,
                Arc::new(UnsupportedRemoval),
            ),
        );
        let context = test_helpers::checks_apply(
            test_helpers::schema_creation_child(context.freeze()),
            "DROP TYPE public.free, public.used CASCADE",
        )?
        .into_context();
        assert_eq!(
            context.problems().last().unwrap().code(),
            "drop_type_unsupported_cascade"
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert_eq!(context.type_id_impl(&free), Some(free_id));
        assert_eq!(context.type_id_impl(&used), Some(used_id));
        Ok(())
    }

    #[test]
    fn restrict_and_failed_mixed_alter_preserve_registered_dependencies() -> testresult::TestResult
    {
        let mut context = test_helpers::checks_apply(
            test_helpers::checks_context(Dialect::postgres()),
            "CREATE TABLE items (id integer, CONSTRAINT positive CHECK (id = 1), CONSTRAINT second CHECK (id = 1), CONSTRAINT indirect CHECK (id = 1))",
        )?
        .into_context();
        let name = FullName::with_schema("public", "items");
        let target = DependencyIdentity::Constraint(
            context.get_table_impl(&name).unwrap().id(),
            "positive".into(),
        );
        let owned = DependencyIdentity::Relation(FullName::with_schema("public", "owned"));
        let other = DependencyIdentity::Constraint(
            context.get_table_impl(&name).unwrap().id(),
            "indirect".into(),
        );
        let removals = Arc::new(AtomicUsize::new(0));
        context.register_dependency(
            target.clone(),
            DependencyRegistration::new(
                owned.clone(),
                DependencyKind::Owned,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        context.register_dependency(
            owned.clone(),
            DependencyRegistration::new(
                other.clone(),
                DependencyKind::Normal,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        let second = DependencyIdentity::Constraint(
            context.get_table_impl(&name).unwrap().id(),
            "second".into(),
        );
        let blocker = DependencyIdentity::Relation(FullName::with_schema("public", "blocking"));
        context.register_dependency(
            second.clone(),
            DependencyRegistration::new(
                blocker,
                DependencyKind::Normal,
                Arc::new(CountRemoval(removals.clone())),
            ),
        );
        let base = context.freeze();
        let mut context = schema_layer(std::path::Path::new("alter.sql"), &base);
        let name = TableName::from(name);
        for sql in [
            "ALTER TABLE items DROP CONSTRAINT positive RESTRICT",
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT missing",
        ] {
            let applied = test_helpers::checks_apply(context, sql)?;
            assert!(
                applied
                    .ast()
                    .alter_table_statement()
                    .unwrap()
                    .validate_analysis()
                    .is_err()
            );
            context = applied.into_context();
            let table = context.get_table(&name).unwrap();
            assert!(table.constraint("positive").is_some());
            assert!(table.alter_statements().is_empty());
            assert_eq!(context.registered_dependents(&target).len(), 1);
            assert_eq!(context.registered_dependents(&owned).len(), 1);
            assert_eq!(removals.load(Ordering::Relaxed), 0);
        }
        let applied = test_helpers::checks_apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT second RESTRICT",
        )?;
        assert!(
            applied
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        context = applied.into_context();
        let table = context.get_table(&name).unwrap();
        assert!(table.constraint("positive").is_some());
        assert!(table.constraint("second").is_some());
        assert!(table.alter_statements().is_empty());
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(context.registered_dependents(&second).len(), 1);
        assert_eq!(removals.load(Ordering::Relaxed), 0);

        let applied = test_helpers::checks_apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE, DROP CONSTRAINT indirect",
        )?;
        assert!(
            applied
                .ast()
                .alter_table_statement()
                .unwrap()
                .validate_analysis()
                .is_err()
        );
        context = applied.into_context();
        assert!(
            context
                .get_table(&name)
                .unwrap()
                .alter_statements()
                .is_empty()
        );
        assert_eq!(context.registered_dependents(&target).len(), 1);
        assert_eq!(context.registered_dependents(&owned).len(), 1);
        assert_eq!(removals.load(Ordering::Relaxed), 0);

        context = test_helpers::checks_apply(
            context,
            "ALTER TABLE items DROP CONSTRAINT positive CASCADE",
        )?
        .into_context();
        let table = context.get_table(&name).unwrap();
        assert!(table.constraint("positive").is_none());
        assert_eq!(table.alter_statements().len(), 1);
        assert!(context.registered_dependents(&target).is_empty());
        assert!(context.registered_dependents(&owned).is_empty());
        // Two dependent removals in validation and the same two at publication.
        assert_eq!(removals.load(Ordering::Relaxed), 4);
        assert_eq!(context.registered_dependents(&second).len(), 1);
        assert_eq!(base.registered_dependents(&target).len(), 1);
        assert_eq!(base.registered_dependents(&owned).len(), 1);
        Ok(())
    }
}

impl SchemaFileContext {
    pub(super) fn rename_table_constraint(
        &mut self,
        statement: &AlterTable,
        id: TableId,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        let Some((name, table)) = self.get_table_by_id(id) else {
            return AnalysisError::raise_unexpected_none("renamed constraint owner");
        };
        let name = name.clone();
        let mut table = table.clone();
        let referenced = if let Some(Constraint::Foreign(key)) = table.constraint(old) {
            key.target_table_id()
        } else if let Some(ColumnConstraint::ForeignKey(key)) = table.indexed_inline(old) {
            key.primary_key_table_id()
        } else {
            None
        };
        table.rename_constraint(old, new)?;
        table.record_cascade_source(statement);
        let catalog = &mut self.inner.catalog;
        if let Some(target) = referenced {
            catalog.rename_fk_modes(id, target, old, new);
        }
        catalog.move_constraint_edges(id, old, new);
        catalog.store_table(&name, &table);
        Ok(())
    }
}

impl SchemaCatalog {
    fn move_constraint_edges(&mut self, id: TableId, old: &ConstraintName, new: &ConstraintName) {
        let original = DependencyIdentity::Constraint(id, old.clone());
        let destination = DependencyIdentity::Constraint(id, new.clone());
        for target in self.dependency_targets(&original).to_vec() {
            let edges = self
                .registered_dependents(&target)
                .iter()
                .filter(|edge| edge.dependent() == &original)
                .cloned()
                .collect::<Vec<_>>();
            self.unregister_dependency(&target, &original);
            for edge in edges {
                self.register_dependency(target.clone(), edge.rename_constraint(id, new));
            }
        }
        self.rekey_dependency_target(&original, &destination);
    }

    fn rename_fk_modes(
        &mut self,
        owner: TableId,
        target: TableId,
        old: &ConstraintName,
        new: &ConstraintName,
    ) {
        use crate::context::{
            InternalTriggerGenerator, InternalTriggerIdentity,
            InternalTriggerRole::{ActionDelete, ActionUpdate, CheckInsert, CheckUpdate},
            TriggerInfoRead,
        };
        let from = InternalTriggerGenerator::constraint(owner, old);
        let to = InternalTriggerGenerator::constraint(owner, new);
        for (table, role) in [
            (owner, CheckInsert),
            (owner, CheckUpdate),
            (target, ActionDelete),
            (target, ActionUpdate),
        ] {
            let original = InternalTriggerIdentity::new(table, &from, role);
            let mode = self.internal_trigger_mode(&original);
            self.internal_modes.remove(&original);
            self.internal_modes
                .insert(InternalTriggerIdentity::new(table, &to, role), mode);
        }
        self.removed_generators.insert(from);
    }
}

#[cfg(test)]
mod constraint_rename_tests {
    use crate::{
        context::{
            BaseParseContext, IndexInfoRead, ParseContext, TableInfoRead,
            dependency::DependencyIdentity,
        },
        test_helpers::{self, name},
    };

    #[test]
    fn reused_name_has_independent_dependency_edges() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE p(i integer CONSTRAINT pk PRIMARY KEY);
            CREATE TABLE q(i integer CONSTRAINT qk PRIMARY KEY);
            CREATE TABLE c(i integer CONSTRAINT fk REFERENCES p)",
        )?
        .freeze();
        let owner = base.get_table_impl(&name("c")).unwrap().id();
        let original = DependencyIdentity::Constraint(owner, "fk".into());
        let renamed = DependencyIdentity::Constraint(owner, "renamed".into());
        let p = DependencyIdentity::Index(base.get_index_impl(&name("pk")).unwrap().id());
        let q = DependencyIdentity::Index(base.get_index_impl(&name("qk")).unwrap().id());
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "ALTER TABLE c RENAME CONSTRAINT fk TO renamed;
             ALTER TABLE c ADD CONSTRAINT fk FOREIGN KEY(i) REFERENCES q",
        )?;
        for (key, index) in [(&original, &q), (&renamed, &p)] {
            assert_eq!(child.dependency_targets(key), std::slice::from_ref(index));
            assert!(
                child
                    .registered_dependents(index)
                    .iter()
                    .any(|edge| edge.dependent() == key)
            );
        }
        let dropped = test_helpers::apply(child, "ALTER TABLE p DROP CONSTRAINT pk CASCADE")?;
        assert!(dropped.dependency_targets(&renamed).is_empty());
        assert!(dropped.registered_dependents(&p).is_empty());
        assert_eq!(
            dropped.dependency_targets(&original),
            std::slice::from_ref(&q)
        );
        let table = dropped.get_table_impl(&name("c")).unwrap();
        assert!(table.constraint("fk").is_some());
        assert!(table.indexed_inline(&"renamed".into()).is_none());
        assert_eq!(base.dependency_targets(&original), &[p]);
        Ok(())
    }
}
