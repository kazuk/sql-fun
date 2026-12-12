use crate::sem::TableId;
use crate::{
    TrieMap,
    ast::{Dialect, ObjectKind},
    context::{
        BaseParseContext, ExtensionInfoRead, ParseContext, TableInfoRead, TriggerInfoWrite,
        TypeInfoRead, ViewDependents, ViewInfoRead, ViewInfoWrite,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
        type_info::composite_member_base,
    },
    names::{ColumnName, FullName, OperatorName, TableName},
    sem::{
        AlterView, AnalysisError, AnalysisProblem, CascadeRemoval, CascadeTarget, CreateTableAs,
        CreateView, DropView, ExtensionMembershipChange, Kind, OperatorIdentity, OwnershipIdentity,
        SequenceId, TypeDefinition, TypeReference, ViewId, ViewLike, ViewTombstone,
        problem::CreationProblem,
        traversal::{SemanticVisitor, TypeReferences},
    },
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, Default)]
pub struct ViewInformationCollection {
    definitions: TrieMap<ViewLike>,
    names_by_id: HashMap<ViewId, FullName>,
    names: Vec<FullName>,
}

#[derive(Clone, Debug)]
pub(super) struct DependentView(ViewId);

impl DependentView {
    pub(super) fn extension_registration(id: ViewId) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::View(id),
            DependencyKind::ExtensionMember,
            Arc::new(Self(id)),
        )
    }

    pub(super) const fn new(id: ViewId) -> Self {
        Self(id)
    }
}

impl CascadeRemoval for DependentView {
    fn target(&self) -> CascadeTarget {
        CascadeTarget::View(self.0)
    }

    fn restrict_problem(&self, name: Option<&FullName>) -> Option<String> {
        let name = name?;
        Some(format!("view {name} depends on the operator"))
    }

    fn clone_box(&self) -> Box<dyn CascadeRemoval> {
        Box::new(self.clone())
    }

    fn dependents(&self, edges: &[DependencyRegistration]) -> Vec<Box<dyn CascadeRemoval>> {
        edges
            .iter()
            .filter_map(|edge| match edge.dependent() {
                DependencyIdentity::View(id) => {
                    Some(Box::new(Self(*id)) as Box<dyn CascadeRemoval>)
                }
                _ => None,
            })
            .collect()
    }

    fn remove(&self, context: &mut SchemaFileContext) -> Result<(), AnalysisError> {
        let Some((name, _)) = context.get_view_by_id(self.0) else {
            return Ok(());
        };
        context.remove_operator_dependent_view(&name.clone())
    }
}

impl CatalogDependent for DependentView {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, _)) = context.get_view_by_id(self.0) else {
            return Ok(());
        };
        context.remove_view_for_drop(&name.clone(), source)
    }
}

#[derive(Debug)]
struct DependentViewDefault(ViewId);

impl CatalogDependent for DependentViewDefault {
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        source.removes_view(self.0)
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if context.get_view_by_id(self.0).is_none() || source.removes_view(self.0) {
            return Ok(());
        }
        // Earlier DDL paths can still call this action without preflight.
        if !source.is_table_drop() {
            return Err(AnalysisError::unexpected_input_error(
                "cascading to a view column default is unsupported (#1197)",
            ));
        }
        todo!("remove the default from a surviving view (#1197)")
    }
}

#[derive(Debug)]
struct DependentViewColumnDefault(ViewId, ColumnName);

impl CatalogDependent for DependentViewColumnDefault {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some((name, view)) = context.get_view_by_id(self.0) else {
            return Ok(());
        };
        let (name, mut view) = (name.clone(), view.clone());
        view.remove_column_default(&self.1);
        context.inner.catalog.store_view(&name, &view)
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ViewDependencies {
    query: Vec<DependencyIdentity>,
    defaults: Vec<DependencyIdentity>,
    query_types: Vec<TypeReference>,
    query_members: Vec<(TypeReference, ColumnName)>,
    default_members: Vec<(TypeReference, ColumnName)>,
    operators: Vec<OperatorIdentity>,
}

impl ViewDependencies {
    pub(super) fn collect(view: &ViewLike) -> Result<Self, AnalysisError> {
        let mut query = RelationReferences::default();
        view.query().visit(&mut query)?;
        let mut defaults = RelationReferences::default();
        if let Some(view) = view.ordinary_definition() {
            for (_, expression) in view.column_defaults() {
                expression.visit(&mut defaults)?;
            }
        }
        Ok(Self {
            query: query
                .relations
                .into_iter()
                .chain(query.sequences)
                .chain(query.collations)
                .collect(),
            // Collation references in defaults use the per-column actions
            // registered by register_view_column_defaults.
            defaults: defaults.relations,
            query_types: query.types.into_types(),
            query_members: query.members,
            default_members: defaults.members,
            operators: query.operators,
        })
    }
}

#[derive(Default)]
struct RelationReferences {
    relations: Vec<DependencyIdentity>,
    sequences: Vec<DependencyIdentity>,
    collations: Vec<DependencyIdentity>,
    operators: Vec<OperatorIdentity>,
    types: TypeReferences,
    members: Vec<(TypeReference, ColumnName)>,
}

impl SemanticVisitor for RelationReferences {
    fn schema_collation(&mut self, name: &FullName) {
        DependencyIdentity::collect_collation(&mut self.collations, name);
    }

    fn table_identity(&mut self, id: TableId) {
        let target = DependencyIdentity::Table(id);
        if !self.relations.contains(&target) {
            self.relations.push(target);
        }
    }

    fn view_identity(&mut self, id: ViewId) {
        let target = DependencyIdentity::View(id);
        if !self.relations.contains(&target) {
            self.relations.push(target);
        }
    }

    fn operator_overload(
        &mut self,
        name: &OperatorName,
        left: Option<&TypeReference>,
        right: &TypeReference,
    ) {
        let identity = OperatorIdentity::bound(name, left, right);
        if !self.operators.contains(&identity) {
            self.operators.push(identity);
        }
    }

    fn relation_identity(&mut self, name: &FullName) {
        let target = DependencyIdentity::Relation(name.clone());
        if !self.relations.contains(&target) {
            self.relations.push(target);
        }
    }

    fn schema_sequence(&mut self, id: SequenceId) -> Result<(), AnalysisError> {
        let target = DependencyIdentity::Sequence(id);
        if !self.sequences.contains(&target) {
            self.sequences.push(target);
        }
        Ok(())
    }

    fn composite_member(&mut self, base: &TypeReference, member: &str) {
        if !base.is_dynamic() {
            let binding = (base.clone(), ColumnName::from(member));
            if !self.members.contains(&binding) {
                self.members.push(binding);
            }
        }
    }

    fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
        self.types.schema_type(reference)
    }
}

impl ViewInformationCollection {
    pub(super) fn append_names(&self, names: &mut Vec<FullName>) {
        for name in &self.names {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }

    pub(super) fn sqlite_name(&self, name: &FullName) -> Option<FullName> {
        self.names
            .iter()
            .find(|candidate| candidate.sqlite_eq(name))
            .cloned()
    }

    fn get(&self, key: &FullName) -> Option<&ViewLike> {
        self.definitions.get(&key.to_string())
    }

    pub(super) fn insert(&mut self, key: &FullName, value: &ViewLike) {
        if let Some(previous) = self.get(key).map(ViewLike::id) {
            self.remove_id_at(previous, key);
        }
        self.names_by_id.insert(value.id(), key.clone());
        self.definitions.insert(&key.to_string(), value.clone());
        if !self.names.contains(key) {
            self.names.push(key.clone());
        }
    }

    fn remove_id_at(&mut self, id: ViewId, name: &FullName) {
        if self.names_by_id.get(&id) == Some(name) {
            self.names_by_id.remove(&id);
        }
    }
}

impl SchemaFileContext {
    fn remove_operator_dependent_view(&mut self, name: &FullName) -> Result<(), AnalysisError> {
        let Some(definition) = self.get_view_impl(name).cloned() else {
            return AnalysisError::raise_unexpected_input(
                "resolved dependent view missing from catalog",
            );
        };
        self.inner
            .catalog
            .mask_view(name.clone(), ViewTombstone::for_operator_drop(definition))?;
        Ok(())
    }
}

impl SchemaFileContext {
    fn remove_view_for_drop(
        &mut self,
        name: &FullName,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(view) = self.get_view_impl(name).cloned() else {
            return AnalysisError::raise_unexpected_input("view scheduled for removal is missing");
        };
        let kind = if view.is_materialized() {
            ObjectKind::MATERIALIZED_VIEW
        } else {
            ObjectKind::VIEW
        };
        let member = OwnershipIdentity::named(kind, name);
        if let Some(extension) = self.extension_membership(&member) {
            if source.blocks_extension_removal(&DependencyIdentity::View(view.id()), self) {
                return Err(AnalysisError::unexpected_input_error(
                    "cascading to an extension-owned view is unsupported (#1197)",
                ));
            }
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        let tombstone = ViewTombstone::for_registered_drop(view, source.view_drop_cause());
        self.inner.catalog.mask_view(name.clone(), tombstone)?;
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn register_view(
        &mut self,
        name: &FullName,
        view: &ViewLike,
        dependencies: ViewDependencies,
    ) -> Result<(), AnalysisError> {
        let target = CascadeTarget::View(view.id());
        if let Some(previous) = self.get_view_impl(name) {
            let old = ViewDependencies::collect(previous)?;
            let previous_defaults: Vec<_> = Self::view_default_identities(previous).collect();
            for default in previous_defaults {
                self.clear_dependency_sources(&default);
            }
            for identity in old.operators {
                if !dependencies.operators.contains(&identity) {
                    self.update_operator_dependent(&identity, &target, None);
                }
            }
        }
        let removal = DependentView(view.id());
        for identity in &dependencies.operators {
            self.update_operator_dependent(identity, &target, Some(&removal));
        }
        self.register_view_dependencies(view.id(), &dependencies);
        self.register_view_column_defaults(view)?;
        self.views.insert(name, view);
        Ok(())
    }

    fn composite_attribute_dependency(
        &self,
        base: &TypeReference,
        member: &ColumnName,
    ) -> Option<DependencyIdentity> {
        let base = composite_member_base(self, base)?;
        if base.is_array() == Some(true) {
            return None;
        }
        let DependencyIdentity::Type(TypeReference::Bound(bound)) =
            self.catalog_type_dependency(base)?
        else {
            return None;
        };
        let (name, TypeDefinition::CompositeType(composite)) =
            self.type_declaration_impl(bound.id())?
        else {
            return None;
        };
        if self.get_view_impl(name).is_some() || composite.get_member(member.as_str()).is_none() {
            return None;
        }
        Some(DependencyIdentity::Column(name.clone(), member.clone()))
    }

    fn register_view_dependencies(&mut self, id: ViewId, dependencies: &ViewDependencies) {
        let relation = DependencyIdentity::view(id);
        let default = DependencyIdentity::ViewDefault(id);
        self.clear_dependency_sources(&relation);
        self.clear_dependency_sources(&default);
        let targets = dependencies
            .query
            .iter()
            .cloned()
            .chain(
                dependencies
                    .operators
                    .iter()
                    .map(DependencyIdentity::operator),
            )
            .chain(
                dependencies
                    .query_types
                    .iter()
                    .filter_map(|ty| self.catalog_type_dependency(ty)),
            )
            .chain(
                dependencies
                    .query_members
                    .iter()
                    .filter_map(|(base, member)| self.composite_attribute_dependency(base, member)),
            )
            .collect::<Vec<_>>();
        let removal = Arc::new(DependentView(id));
        for target in targets {
            self.register_dependency(
                target,
                DependencyRegistration::new(
                    relation.clone(),
                    DependencyKind::Normal,
                    removal.clone(),
                ),
            );
        }
        if !dependencies.defaults.is_empty() || !dependencies.default_members.is_empty() {
            let removal = Arc::new(DependentViewDefault(id));
            self.register_dependency(
                relation.clone(),
                DependencyRegistration::new(
                    default.clone(),
                    DependencyKind::Owned,
                    removal.clone(),
                ),
            );
            let targets: Vec<_> = dependencies
                .defaults
                .iter()
                .filter(|referenced| **referenced != relation)
                .cloned()
                .chain(
                    dependencies
                        .default_members
                        .iter()
                        .filter_map(|(base, member)| {
                            self.composite_attribute_dependency(base, member)
                        }),
                )
                .collect();
            for target in targets {
                self.register_dependency(
                    target,
                    DependencyRegistration::new(
                        default.clone(),
                        DependencyKind::Normal,
                        removal.clone(),
                    ),
                );
            }
        }
    }

    fn register_view_column_defaults(&mut self, view: &ViewLike) -> Result<(), AnalysisError> {
        let Some(definition) = view.ordinary_definition() else {
            return Ok(());
        };
        let id = view.id();
        for (column, expression) in definition.column_defaults() {
            let dependent = DependencyIdentity::ViewColumnDefault(id, column.clone());
            let action = Arc::new(DependentViewColumnDefault(id, column.clone()));
            self.refresh_semantic_dependencies(
                DependencyRegistration::new(
                    dependent.clone(),
                    DependencyKind::Normal,
                    action.clone(),
                ),
                |visitor| expression.visit(visitor),
            )?;
            self.register_dependency(
                DependencyIdentity::View(id),
                DependencyRegistration::new(dependent, DependencyKind::Owned, action),
            );
        }
        Ok(())
    }

    fn view_default_identities(view: &ViewLike) -> impl Iterator<Item = DependencyIdentity> + '_ {
        let id = view.id();
        std::iter::once(DependencyIdentity::ViewDefault(id)).chain(
            view.ordinary_definition()
                .into_iter()
                .flat_map(CreateView::column_defaults)
                .map(move |(column, _)| DependencyIdentity::ViewColumnDefault(id, column.clone())),
        )
    }

    pub(super) fn clear_view_default_dependencies(&mut self, view: &ViewLike) {
        for default in Self::view_default_identities(view) {
            self.clear_dependency_sources(&default);
        }
    }

    pub(super) fn clear_view_column_types(
        &mut self,
        columns: impl IntoIterator<Item = DependencyIdentity>,
    ) {
        for column in columns {
            self.clear_column_type(&column);
        }
    }

    pub(super) fn mask_view(
        &mut self,
        name: FullName,
        tombstone: ViewTombstone,
    ) -> Result<(), AnalysisError> {
        self.clear_dependencies(&DependencyIdentity::Relation(name.clone()));
        let id = tombstone.definition().id();
        self.clear_dependencies(&DependencyIdentity::View(id));
        self.clear_view_default_dependencies(tombstone.definition());
        let target = CascadeTarget::View(id);
        for identity in ViewDependencies::collect(tombstone.definition())?.operators {
            self.update_operator_dependent(&identity, &target, None);
        }
        self.clear_view_column_types(tombstone.definition().column_dependencies());
        self.clear_relation_types(&name);
        self.views.remove_id_at(tombstone.definition().id(), &name);
        self.view_tombstones.insert(name, tombstone);
        Ok(())
    }
}

#[cfg(test)]
mod test_query_sequence_dependencies {
    use crate::{
        context::{
            BaseParseContext, ParseContext, SequenceInfoRead, ViewInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        test_helpers::{schema_creation, serial},
    };

    #[test]
    fn query_sequence_edges_follow_view_lifecycle_across_layers() -> testresult::TestResult {
        let base = schema_creation::apply(
            serial::context(),
            "CREATE SEQUENCE public.original;
             CREATE SEQUENCE public.replacement;
             CREATE VIEW public.v AS
                SELECT nextval('public.original'::regclass) AS a,
                       nextval('public.original'::regclass) AS b;",
        )?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();
        let sibling = schema_creation::child(base.clone());
        let view_name = FullName::with_schema("public", "v");
        let view = DependencyIdentity::View(base.get_view_impl(&view_name).unwrap().id());
        let original_name = FullName::with_schema("public", "original");
        let id = base.get_sequence_impl(&original_name).unwrap().id();
        let original = DependencyIdentity::Sequence(id);
        let replacement_name = FullName::with_schema("public", "replacement");
        let replacement =
            DependencyIdentity::Sequence(base.get_sequence_impl(&replacement_name).unwrap().id());
        let renamed_name = FullName::with_schema("public", "renamed");

        let assert_edge = |catalog: &dyn BaseParseContext, target: &DependencyIdentity| {
            let edges = catalog.direct_dependents(target);
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].dependent(), &view);
            assert_eq!(edges[0].kind(), DependencyKind::Normal);
            assert!(catalog.dependency_targets(&view).contains(target));
        };

        assert_edge(&base, &original);

        let restricted = schema_creation::apply(
            schema_creation::child(base.clone()),
            "DROP SEQUENCE public.original RESTRICT;",
        )?;
        assert_eq!(restricted.problems()[0].code(), "drop_sequence_dependency");
        assert!(restricted.get_sequence_impl(&original_name).is_some());
        assert!(restricted.get_view_impl(&view_name).is_some());
        assert_edge(&restricted, &original);

        let child = schema_creation::apply(
            schema_creation::child(base.clone()),
            "ALTER SEQUENCE public.original RENAME TO renamed;
             ALTER VIEW public.v ALTER COLUMN a SET DEFAULT 1;
             CREATE SEQUENCE public.original;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let decoy = child.get_sequence_impl(&original_name).unwrap().id();
        assert_ne!(id, decoy);
        assert_eq!(child.get_sequence_by_id(id).unwrap().0, &renamed_name);
        assert_eq!(sibling.get_sequence_by_id(id).unwrap().0, &original_name);
        assert!(
            child
                .direct_dependents(&DependencyIdentity::Sequence(decoy))
                .is_empty()
        );
        assert_edge(&child, &original);

        let renamed_layer = child.freeze();
        let dropped_decoy = schema_creation::apply(
            schema_creation::child(renamed_layer.clone()),
            "DROP SEQUENCE public.original RESTRICT;",
        )?;
        assert!(dropped_decoy.problems().is_empty());
        assert!(dropped_decoy.get_sequence_by_id(decoy).is_none());
        assert_edge(&dropped_decoy, &original);
        let restricted =
            schema_creation::apply(dropped_decoy, "DROP SEQUENCE public.renamed RESTRICT;")?;
        assert_eq!(restricted.problems()[0].code(), "drop_sequence_dependency");
        assert_edge(&restricted, &original);
        let cascaded = schema_creation::apply(restricted, "DROP SEQUENCE public.renamed CASCADE;")?;
        assert_eq!(cascaded.problems().len(), 1);
        assert!(cascaded.get_sequence_by_id(id).is_none());
        assert!(cascaded.get_view_impl(&view_name).is_none());
        assert!(cascaded.direct_dependents(&original).is_empty());

        let child = schema_creation::child(renamed_layer);

        let child = schema_creation::apply(
            child,
            "CREATE OR REPLACE VIEW public.v AS
                SELECT nextval('public.replacement'::regclass) AS a,
                       nextval('public.replacement'::regclass) AS b;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.direct_dependents(&original).is_empty());
        assert_edge(&child, &replacement);

        let child = schema_creation::apply(child, "DROP VIEW public.v;")?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.direct_dependents(&replacement).is_empty());
        assert!(child.dependency_targets(&view).is_empty());
        assert_edge(&base, &original);
        assert_edge(&sibling, &original);
        Ok(())
    }
}

#[cfg(test)]
mod test_query_type_dependencies {
    use crate::{
        context::{
            BaseParseContext, ParseContext, ViewInfoRead,
            dependency::{DependencyEdge, DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::TypeReference,
        test_helpers::schema_creation,
    };

    fn dependent_views(
        context: &impl BaseParseContext,
        target: &DependencyIdentity,
    ) -> Vec<DependencyEdge> {
        context
            .direct_dependents(target)
            .into_iter()
            .filter(|edge| edge.dependent().is_view())
            .collect()
    }

    fn assert_edge(
        context: &impl BaseParseContext,
        view: &DependencyIdentity,
        target: &DependencyIdentity,
    ) {
        let outgoing = context.direct_dependencies(view);
        let incoming = dependent_views(context, target);
        assert_eq!(outgoing.len(), 1);
        assert_eq!(incoming, outgoing);
        assert_eq!(outgoing[0].dependent(), view);
        assert_eq!(outgoing[0].target(), target);
        assert_eq!(outgoing[0].kind(), DependencyKind::Normal);
    }

    #[test]
    fn query_type_edges_follow_view_lifecycle() -> testresult::TestResult {
        let base = schema_creation::postgres(
            "CREATE DOMAIN public.d AS integer;
             CREATE DOMAIN public.e AS integer;
             CREATE VIEW public.v AS
               SELECT (NULL::public.d IS NULL AND NULL::d IS NULL) AS b;
             CREATE MATERIALIZED VIEW public.m AS
               SELECT (NULL::public.d[] IS NULL) AS b WITH NO DATA;",
        )?
        .freeze();
        let view = |name| {
            DependencyIdentity::view(
                base.get_view_impl(&FullName::with_schema("public", name))
                    .expect("created view")
                    .id(),
            )
        };
        let ty = |name, array| {
            base.bind_type_dependency(&DependencyIdentity::named_type(
                TypeReference::concrete_type_ref(&FullName::with_schema("public", name), array),
            ))
        };
        let ordinary = view("v");
        let materialized = view("m");
        let scalar = ty("d", false);
        let array = ty("d", true);
        let replacement = ty("e", false);

        assert_edge(&base, &ordinary, &scalar);
        assert_edge(&base, &materialized, &array);

        let child = schema_creation::apply(
            schema_creation::child(base.clone()),
            "CREATE OR REPLACE VIEW public.v AS SELECT (NULL::public.e IS NULL) AS b;",
        )?;
        assert!(dependent_views(&child, &scalar).is_empty());
        assert_edge(&child, &ordinary, &replacement);
        assert_edge(&child, &materialized, &array);

        let child = schema_creation::apply(
            child,
            "DROP VIEW public.v; DROP MATERIALIZED VIEW public.m;",
        )?;
        for view in [&ordinary, &materialized] {
            assert!(child.direct_dependencies(view).is_empty());
        }
        for target in [&scalar, &array, &replacement] {
            assert!(dependent_views(&child, target).is_empty());
        }
        assert_edge(&base, &ordinary, &scalar);
        assert_edge(&base, &materialized, &array);
        assert!(dependent_views(&base, &replacement).is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod test_operator_dependencies {
    use std::path::Path;

    use crate::{
        context::{
            BaseParseContext, MutSourcePathWithSpan, OperatorInfoRead, ParseContext,
            SchemaFileContext, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{FullName, OperatorName},
        sem::{AnalysisError, OperatorIdentity, PgBuiltInType},
        test_helpers::{
            heavy::selected_root as heavy, ownership::apply_ownership_sql, schema_layer,
            source_span,
        },
    };

    fn assert_dependents(
        context: &impl BaseParseContext,
        operator: &DependencyIdentity,
        expected: &[&DependencyIdentity],
    ) {
        let edges = context.registered_dependents(operator);
        assert_eq!(edges.len(), expected.len());
        for view in expected {
            assert!(edges.iter().any(|edge| edge.dependent() == *view));
        }
    }

    #[test]
    fn operator_edges_follow_view_lifecycle_across_catalog_layers() -> testresult::TestResult {
        // The real catalog marks builtin operator overloads as system-required.
        let catalog = heavy::selected_root()?;
        let apply = |mut context: SchemaFileContext, sql: &str| -> Result<_, AnalysisError> {
            context.set_source_path_with_span(&source_span());
            let context = apply_ownership_sql(context, sql)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{sql}: {:?}",
                context.problems()
            );
            Ok(context)
        };
        let mut base = schema_layer(Path::new("base.sql"), &catalog);
        for sql in [
            "CREATE OPERATOR public.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=pg_catalog.int4eq)",
            "CREATE OPERATOR public.=== (LEFTARG=bigint, RIGHTARG=bigint, FUNCTION=pg_catalog.int8eq)",
            "CREATE TABLE public.items(i integer, b bigint)",
            "CREATE VIEW public.source AS SELECT i, b FROM public.items",
            "CREATE VIEW public.v AS SELECT i FROM public.source WHERE i OPERATOR(public.===) 1 AND i OPERATOR(public.===) 1",
            "CREATE VIEW public.peer AS SELECT i FROM public.source WHERE i OPERATOR(public.===) 1 AND i = 1",
        ] {
            base = apply(base, sql)?;
        }
        let base = base.freeze();
        let operator = OperatorName::from_parts(Some("public"), "===");
        let child = schema_layer(Path::new("child.sql"), &base);
        let builtin_small = PgBuiltInType::int4();
        let small = builtin_small.bind_in(&child);
        let large = PgBuiltInType::int8().bind_in(&child);
        let first_identity = OperatorIdentity::bound(&operator, Some(&small), &small);
        let first = DependencyIdentity::operator(&first_identity);
        let second =
            DependencyIdentity::operator(&OperatorIdentity::bound(&operator, Some(&large), &large));
        let builtin = OperatorIdentity::builtin_signature("=", Some(small.clone()), small);
        let builtin_target = DependencyIdentity::operator(&builtin);
        let view = DependencyIdentity::View(
            base.get_view_impl(&FullName::with_schema("public", "v"))
                .unwrap()
                .id(),
        );
        let peer = DependencyIdentity::View(
            base.get_view_impl(&FullName::with_schema("public", "peer"))
                .unwrap()
                .id(),
        );
        let source = DependencyIdentity::View(
            base.get_view_impl(&FullName::with_schema("public", "source"))
                .unwrap()
                .id(),
        );

        assert_eq!(
            child.dependency_targets(&view),
            &[source.clone(), first.clone()]
        );
        assert_dependents(&child, &first, &[&view, &peer]);
        assert_dependents(&child, &second, &[]);
        assert!(child.dependency_targets(&peer).contains(&builtin_target));
        assert_dependents(&child, &builtin_target, &[&peer]);
        assert!(child.operator_is_system_required(&builtin));
        let definition = child.get_operator_op(builtin.name(), true, true).unwrap();
        assert!(builtin.dependents(definition).unwrap().entries().is_empty());

        let child = apply(
            child,
            "CREATE OR REPLACE VIEW public.v AS SELECT i FROM public.source WHERE b OPERATOR(public.===) b",
        )?;
        assert_eq!(child.dependency_targets(&view), &[source, second.clone()]);
        assert_dependents(&child, &first, &[&peer]);
        assert_dependents(&child, &second, &[&view]);
        let definition = child.get_operator_op(&operator, true, true).unwrap();
        assert_eq!(
            first_identity
                .dependents(definition)
                .unwrap()
                .entries()
                .len(),
            1
        );

        let child = apply(child, "DROP VIEW public.v")?;
        assert!(child.dependency_targets(&view).is_empty());
        assert_dependents(&child, &second, &[]);
        assert_dependents(&child, &first, &[&peer]);

        let child = apply(child, "DROP VIEW public.source CASCADE")?;
        assert!(child.dependency_targets(&peer).is_empty());
        assert_dependents(&child, &first, &[]);
        assert_dependents(&child, &builtin_target, &[]);
        assert_dependents(&base, &first, &[&view, &peer]);
        assert_dependents(&base, &builtin_target, &[&peer]);
        Ok(())
    }
}

impl ViewInfoRead for SchemaCatalog {
    fn view_tombstone(&self, key: &FullName) -> Option<&ViewTombstone> {
        let key = self.relation_identity(key);
        if let Some(tombstone) = self.view_tombstones.get(&key) {
            return Some(tombstone);
        }
        if self.objects.get(&key.to_string()).is_some() {
            return None;
        }
        self.base.view_tombstone(&key)
    }

    fn view_dependents(&self, name: &FullName) -> ViewDependents {
        let target = match self.get_view_impl(name) {
            Some(view) => DependencyIdentity::View(view.id()),
            None => match self.get_table_impl(name) {
                Some(table) => DependencyIdentity::Table(table.id()),
                None => DependencyIdentity::Relation(name.clone()),
            },
        };
        let mut queries = Vec::new();
        let mut defaults = Vec::new();
        for edge in self.registered_dependents(&target) {
            let (id, names) = match edge.dependent() {
                DependencyIdentity::View(id) => (id, &mut queries),
                DependencyIdentity::ViewDefault(id)
                | DependencyIdentity::ViewColumnDefault(id, _) => (id, &mut defaults),
                _ => continue,
            };
            if let Some((name, _)) = self.get_view_by_id(*id)
                && !names.contains(name)
            {
                names.push(name.clone());
            }
        }
        if let Some(id) = self.type_id_impl(name) {
            for array in [false, true] {
                let target = DependencyIdentity::Type(TypeReference::bound(id, array));
                for edge in self.registered_dependents(&target) {
                    let (id, names) = match edge.dependent() {
                        DependencyIdentity::View(id) => (id, &mut queries),
                        DependencyIdentity::ViewDefault(id)
                        | DependencyIdentity::ViewColumnDefault(id, _) => (id, &mut defaults),
                        _ => continue,
                    };
                    if let Some((name, _)) = self.get_view_by_id(*id)
                        && !names.contains(name)
                    {
                        names.push(name.clone());
                    }
                }
            }
        }
        ViewDependents::new(queries, defaults)
    }

    fn get_view_by_id(&self, id: ViewId) -> Option<(&FullName, &ViewLike)> {
        let name = match self.views.names_by_id.get(&id) {
            Some(name) => name,
            None => self.base.get_view_by_id(id)?.0,
        };
        let definition = self.get_view_impl(name)?;
        if definition.id() == id {
            Some((name, definition))
        } else {
            None
        }
    }

    fn get_view_impl(&self, key: &FullName) -> Option<&ViewLike> {
        let identity = self.relation_identity(key);
        let key = &identity;
        if self.renamed_relations.contains(key) || self.view_tombstones.contains_key(key) {
            return None;
        }
        if let Some(kind) = self.objects.get(&key.to_string())
            && *kind != Kind::view()
            && *kind != Kind::materialized_view()
        {
            return None;
        }
        if let Some(v) = self.views.get(key) {
            Some(v)
        } else {
            self.base.get_view_impl(key)
        }
    }
}

impl ViewInfoWrite for SchemaFileContext {
    fn apply_drop_view(mut self, statement: &DropView) -> Result<Self, AnalysisError> {
        if !statement.applicable() {
            return Ok(self);
        }
        let cause = Arc::new(statement.clone());
        let source = DependencyRemovalSource::from_view_drop(&cause);
        if self.dialect() == Dialect::sqlite() {
            for identity in statement.trigger_removals() {
                self = self.cancel_trigger(identity)?;
            }
        }
        for id in statement.removals() {
            if let Some((_, view)) = self.get_view_by_id(*id) {
                let view = view.clone();
                self.inner
                    .catalog
                    .clear_view_column_types(view.column_dependencies());
            }
        }
        self.apply_dependency_removals(statement.dependency_removals(), source)?;
        for id in statement.application_roots() {
            let Some((name, _)) = self.get_view_by_id(id) else {
                return AnalysisError::raise_unexpected_input("DROP VIEW definition missing");
            };
            self.remove_view_for_drop(&name.clone(), source)?;
        }
        Ok(self)
    }

    #[tracing::instrument(skip(self))]
    fn apply_alter_view(mut self, alter_view: &AlterView) -> Result<Self, AnalysisError>
    where
        Self: Sized,
    {
        if alter_view.replica_identity_applicability() == Some(false) {
            return Ok(self);
        }
        let Some(id) = *alter_view.view() else {
            return AnalysisError::raise_unexpected_none("bound ALTER VIEW identity");
        };
        let Some((key, view)) = self.get_view_by_id(id) else {
            return AnalysisError::raise_unexpected_none("bound ALTER VIEW target");
        };
        let key = key.clone();
        let mut view = view.clone();
        let previous_owner = view.owner().cloned();
        if !view.apply_alter(&mut self, alter_view)? {
            return Ok(self);
        }
        self.inner.catalog.store_view(&key, &view)?;
        if let Some(owner) = view.owner()
            && Some(owner) != previous_owner.as_ref()
        {
            self.change_dependent_sequence_owners(&TableName::from(key), owner);
        }
        Ok(self)
    }

    fn apply_create_table_as(
        mut self,
        create_table_as: &CreateTableAs,
    ) -> Result<Self, AnalysisError> {
        if !create_table_as.set_operations_valid()? {
            return Ok(self);
        }
        let name = self.apply_default_schema(create_table_as.name())?;
        match create_table_as.obj_type() {
            Kind::MaterializedView => {
                if !self.permits_relation_creation(
                    &name,
                    Kind::materialized_view(),
                    create_table_as.if_not_exists(),
                    false,
                )? {
                    return Ok(self);
                }
                let view = ViewLike::from(create_table_as);
                self.inner.catalog.store_view(&name, &view)?;
                if let Some(method) = create_table_as.access_method() {
                    self.register_dependency(
                        DependencyIdentity::AccessMethod(method.to_owned()),
                        DependencyRegistration::new(
                            DependencyIdentity::View(view.id()),
                            DependencyKind::Normal,
                            Arc::new(DependentView::new(view.id())),
                        ),
                    );
                }
                self.record_named_extension_member(ObjectKind::MATERIALIZED_VIEW, &name);
                Ok(self)
            }
            _ => {
                todo!()
            }
        }
    }

    #[tracing::instrument(skip(self))]
    fn apply_create_view(mut self, create_view: &CreateView) -> Result<Self, AnalysisError> {
        if !create_view.query().set_operations_valid()? {
            return Ok(self);
        }
        let name = self.creation_name(create_view.name(), create_view.temporary())?;
        let kind = if create_view.is_materialized() {
            Kind::materialized_view()
        } else {
            Kind::view()
        };
        if !self.permits_relation_creation(
            &name,
            kind,
            create_view.if_not_exists(),
            create_view.replace(),
        )? {
            return Ok(self);
        }
        let is_new = self.get_view_impl(&name).is_none();
        let definition =
            if create_view.replace()
                && let Some(previous) = self.get_view_impl(&name)
            {
                if !create_view
                    .result_columns()
                    .can_replace_view_columns(previous.result_columns())
                {
                    self.report_analysis_problem(AnalysisProblem::creation(
                        CreationProblem::named(&name, "view replacement", &self.creation_span()),
                    ))?;
                    return Ok(self);
                }
                ViewLike::replacement(create_view, previous)
            } else {
                ViewLike::from(create_view)
            };
        self.inner.catalog.store_view(&name, &definition)?;
        if is_new {
            let kind = if create_view.is_materialized() {
                ObjectKind::MATERIALIZED_VIEW
            } else {
                ObjectKind::VIEW
            };
            self.record_named_extension_member(kind, &name);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod test_view_provenance {
    use crate::{
        StringSpan,
        context::{ParseContext, SchemaFileContext, ViewInfoRead},
        names::FullName,
        sem::{AnalysisError, CreateView, QueryAccess, SourcePathWithSpan},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };
    use std::path::Path;

    fn view(catalog: &impl ViewInfoRead) -> &CreateView {
        catalog
            .get_view_impl(&FullName::with_schema("public", "v"))
            .expect("view")
            .ordinary_definition()
            .expect("ordinary view")
    }

    fn apply(
        mut catalog: SchemaFileContext,
        file_sql: &str,
        statement: &str,
    ) -> Result<SchemaFileContext, AnalysisError> {
        let offset = file_sql
            .find(statement)
            .expect("statement within source file");
        let statement = &file_sql[offset..offset + statement.len()];
        catalog.set_statement_span(StringSpan::new(offset, statement.len()));
        Ok(apply_ownership_sql(catalog, statement)?.into_context())
    }

    fn assert_location(
        location: Option<&SourcePathWithSpan>,
        path: &str,
        offset: usize,
        statement: &str,
    ) {
        let location = location.expect("statement location");
        assert_eq!(location.source_path(), Path::new(path));
        assert_eq!(location.span().offset(), offset);
        assert_eq!(location.span().len(), statement.len());
    }

    #[test]
    fn replacement_updates_definition_location_and_keeps_applied_history() -> testresult::TestResult
    {
        let inventory = ownership_context().freeze();
        let base = schema_layer(Path::new("base.sql"), &inventory);
        let create = "CREATE OR REPLACE VIEW public.v AS SELECT 1 AS id";
        let alter = "ALTER VIEW public.v ALTER COLUMN id SET DEFAULT 42";
        let base_sql = format!("{create};\n{alter};");
        let base = apply(base, &base_sql, create)?;
        let base = apply(base, &base_sql, alter)?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();
        let name = FullName::with_schema("public", "v");
        let id = base.get_view_impl(&name).expect("created view").id();

        let layer = schema_layer(Path::new("next.sql"), &base);
        assert_location(view(&layer).creation_location(), "base.sql", 0, create);

        let owner = "ALTER VIEW public.v OWNER TO alice";
        let replace = "CREATE OR REPLACE VIEW public.v AS SELECT 2 AS id";
        let prefix = "-- café\n";
        let next_sql = format!("{prefix}{owner};\n{replace};");
        let layer = apply(layer, &next_sql, owner)?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        assert_location(view(&layer).creation_location(), "base.sql", 0, create);

        let layer = apply(layer, &next_sql, replace)?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());

        let reject = "CREATE OR REPLACE VIEW public.v AS SELECT 3 AS renamed";
        let invalid_alter = "ALTER VIEW public.v ALTER COLUMN missing SET DEFAULT 4";
        let invalid_owner = "ALTER VIEW public.v OWNER TO missing_role";
        let rejected_sql = format!("{reject};\n{invalid_alter};\n{invalid_owner};");
        let layer = schema_layer(Path::new("rejected.sql"), &layer.freeze());
        let layer = apply(layer, &rejected_sql, reject)?;
        assert_eq!(layer.problems().len(), 1);
        let layer = apply(layer, &rejected_sql, invalid_alter)?;
        assert_eq!(layer.problems().len(), 2);
        let layer = apply(layer, &rejected_sql, invalid_owner)?;
        assert_eq!(layer.problems().len(), 3);

        assert_eq!(layer.get_view_impl(&name).expect("replaced view").id(), id);
        let (current_name, current_definition) = layer.get_view_by_id(id).expect("view by ID");
        assert_eq!(current_name, &name);
        assert!(std::ptr::eq(
            current_definition
                .ordinary_definition()
                .expect("ordinary view"),
            view(&layer),
        ));
        let effective = view(&layer);
        assert_location(
            effective.creation_location(),
            "next.sql",
            prefix.len() + owner.len() + 2,
            replace,
        );
        let [first, second] = effective.alter_statements() else {
            panic!("expected two applied ALTER statements");
        };
        assert_location(first.source_location(), "base.sql", create.len() + 2, alter);
        assert_location(second.source_location(), "next.sql", prefix.len(), owner);
        assert_location(view(&base).creation_location(), "base.sql", 0, create);
        assert_eq!(view(&base).alter_statements().len(), 1);
        Ok(())
    }

    #[rstest::rstest]
    #[case::ordinary("VIEW")]
    #[case::materialized("MATERIALIZED VIEW")]
    fn view_id_tracks_effective_catalog_layers(#[case] kind: &str) -> testresult::TestResult {
        let name = FullName::with_schema("public", "v");
        let create = format!("CREATE {kind} public.v AS SELECT 1 AS id");
        let drop = format!("DROP {kind} public.v");
        let base = apply(ownership_context(), &create, &create)?.freeze();
        let definition = base.get_view_impl(&name).expect("created view");
        let id = definition.id();
        assert_eq!(definition.clone().id(), id);
        assert_eq!(base.get_view_by_id(id).expect("base view").0, &name);

        let child = schema_layer(Path::new("child.sql"), &base);
        let query = apply_ownership_sql(
            schema_layer(Path::new("query.sql"), &base),
            "SELECT id FROM public.v",
        )?;
        assert!(
            !crate::sem::QueryAccess::from_statement(&child, query.ast())?
                .records()
                .is_empty()
        );
        let owner = format!("ALTER {kind} public.v OWNER TO alice");
        let child = apply(child, &owner, &owner)?;
        let (current_name, current_definition) = child.get_view_by_id(id).expect("copied view");
        assert_eq!(current_name, &name);
        assert_ne!(current_definition.owner(), definition.owner());

        let child = apply(child, &drop, &drop)?;
        assert!(child.get_view_impl(&name).is_none());
        assert!(child.get_view_by_id(id).is_none());
        let child = apply(child, &create, &create)?;
        let new_id = child.get_view_impl(&name).expect("recreated view").id();
        assert_ne!(new_id, id);
        assert!(child.get_view_by_id(id).is_none());
        assert_eq!(child.get_view_by_id(new_id).expect("new view").0, &name);
        assert!(
            crate::sem::QueryAccess::from_statement(&child, query.ast())?
                .records()
                .is_empty()
        );

        let sibling = schema_layer(Path::new("sibling.sql"), &base);
        let (current_name, current_definition) =
            sibling.get_view_by_id(id).expect("inherited view");
        assert_eq!(current_name, &name);
        assert!(std::ptr::eq(current_definition, definition));
        assert!(sibling.get_view_by_id(new_id).is_none());
        Ok(())
    }

    #[test]
    fn inherited_bindings_and_diagnostics_follow_their_catalog_contracts() -> testresult::TestResult
    {
        let old = FullName::with_schema("public", "v");
        let moved = FullName::with_schema("public", "moved");
        let create = "CREATE VIEW public.v AS SELECT 1 AS id";
        let base = apply(ownership_context(), create, create)?.freeze();
        let sibling = schema_layer(Path::new("sibling.sql"), &base);
        let invalid = apply_ownership_sql(
            schema_layer(Path::new("diagnostic.sql"), &base),
            "SELECT v.absent FROM public.v",
        )?;
        let original_problem = invalid
            .context()
            .problems()
            .iter()
            .find(|problem| problem.code() == "column_not_found_in_view")
            .expect("bound view column diagnostic");
        let original_payload = ::serde_json::to_string(original_problem)?;
        assert!(original_payload.contains("public.v"));

        let query = apply_ownership_sql(
            schema_layer(Path::new("query.sql"), &base),
            "SELECT id FROM public.v",
        )?;
        let mut child = schema_layer(Path::new("child.sql"), &base);
        let definition = child.get_view_impl(&old).expect("inherited view").clone();
        let id = definition.id();

        // Exercise catalog rebinding directly. SQL rename application belongs to #544.
        child.inner.catalog.renamed_relations.insert(old.clone());
        child.inner.catalog.renamed_types.insert(old.clone());
        child.inner.catalog.store_view(&moved, &definition)?;
        assert!(child.get_view_impl(&old).is_none());
        let child = apply(child, create, create)?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_ne!(child.get_view_impl(&old).expect("reused name").id(), id);
        assert_eq!(
            child.get_view_by_id(id).expect("moved definition").0,
            &moved
        );
        assert_eq!(
            sibling.get_view_by_id(id).expect("inherited definition").0,
            &old
        );

        for (catalog, name) in [(&child, &moved), (&sibling, &old)] {
            let access = QueryAccess::from_statement(catalog, query.ast())?;
            assert!(!access.records().is_empty());
            assert!(
                access
                    .records()
                    .iter()
                    .all(|record| record.relation() == name)
            );
        }
        assert_eq!(::serde_json::to_string(original_problem)?, original_payload);
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn skipped_create_keeps_view_location() -> testresult::TestResult {
        use crate::test_helpers::column_rename::{sqlite, sqlite_schema};

        let create = "CREATE VIEW v AS SELECT 1 AS id";
        let skipped = "CREATE VIEW IF NOT EXISTS v AS SELECT 2 AS id";
        let mut catalog = sqlite_schema(&[])?;
        catalog.set_statement_span(StringSpan::new(0, create.len()));
        let mut catalog = sqlite(catalog, create)?.into_context();
        catalog.set_statement_span(StringSpan::new(create.len() + 2, skipped.len()));
        let catalog = sqlite(catalog, skipped)?.into_context();

        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let definition = catalog
            .get_view_impl(&FullName::with_schema("main", "v"))
            .unwrap()
            .ordinary_definition()
            .unwrap();
        assert_location(
            definition.creation_location(),
            "column-rename.sql",
            0,
            create,
        );
        assert!(definition.alter_statements().is_empty());
        Ok(())
    }

    #[test]
    fn source_less_definition_keeps_location_unavailable_after_alter() -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let catalog = schema_layer(Path::new("view.sql"), &inventory);
        let catalog =
            apply_ownership_sql(catalog, "CREATE VIEW public.v AS SELECT 1 AS id")?.into_context();
        assert!(view(&catalog).creation_location().is_none());

        let alter = "ALTER VIEW public.v ALTER COLUMN id SET DEFAULT 42";
        let catalog = apply(catalog, alter, alter)?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let definition = view(&catalog);
        assert!(definition.creation_location().is_none());
        let [applied] = definition.alter_statements() else {
            panic!("expected one applied ALTER statement");
        };
        assert_location(applied.source_location(), "view.sql", 0, alter);
        Ok(())
    }
}

#[cfg(test)]
mod registered_view_drop_tests {
    use crate::{
        context::{
            BaseParseContext, IndexInfoRead, ObjectInfoRead, ParseContext, SequenceInfoRead,
            TableInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::ColumnName,
        test_helpers::{column_rename, ownership::apply_ownership_sql, serial},
    };

    #[test]
    fn view_drop_plans_owned_sequence_and_external_default() -> testresult::TestResult {
        let mut context = serial::context();
        for statement in [
            "CREATE VIEW public.root_view AS SELECT 1 AS id",
            "CREATE VIEW public.owner_view AS SELECT id AS output FROM public.root_view",
            "CREATE SEQUENCE public.counter OWNED BY public.owner_view.output",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
        }
        assert!(context.problems().is_empty());
        let base = context.freeze();
        let owner = column_rename::name("owner_view");
        let counter = column_rename::name("counter");
        let consumer = column_rename::name("consumer");
        let column = ColumnName::from("id");
        let sequence_id =
            DependencyIdentity::Sequence(base.get_sequence_impl(&counter).unwrap().id());
        let owner_id = DependencyIdentity::ViewColumn(
            base.get_view_impl(&owner).unwrap().id(),
            ColumnName::from("output"),
        );

        let direct = apply_ownership_sql(
            column_rename::child(&base),
            "DROP VIEW public.owner_view RESTRICT",
        )?;
        assert!(direct.ast().as_drop_view().unwrap().applicable());
        assert!(direct.context().get_sequence_impl(&counter).is_none());

        let parent = apply_ownership_sql(
            column_rename::child(&base),
            "CREATE TABLE public.consumer (id bigint DEFAULT nextval('public.counter'))",
        )?
        .into_context()
        .freeze();
        let default_id = DependencyIdentity::ColumnDefault(
            parent.get_table_impl(&consumer).unwrap().id(),
            column.clone(),
        );
        let rejected = apply_ownership_sql(
            column_rename::child(&parent),
            "DROP VIEW public.owner_view RESTRICT",
        )?;
        assert!(!rejected.ast().as_drop_view().unwrap().applicable());
        assert_eq!(
            rejected.context().problems()[0].code(),
            "drop_view_dependency"
        );

        for catalog in [&parent as &dyn BaseParseContext, rejected.context()] {
            assert!(catalog.get_view_impl(&owner).is_some());
            assert!(catalog.get_sequence_impl(&counter).is_some());
            assert_eq!(
                catalog.dependency_targets(&sequence_id),
                std::slice::from_ref(&owner_id)
            );
            assert_eq!(
                catalog.registered_dependents(&owner_id)[0].dependent(),
                &sequence_id
            );
            assert_eq!(
                catalog.dependency_targets(&default_id),
                std::slice::from_ref(&sequence_id)
            );
        }

        for sql in [
            "DROP VIEW public.owner_view CASCADE",
            "DROP VIEW public.root_view CASCADE",
        ] {
            let dropped = apply_ownership_sql(column_rename::child(&parent), sql)?;
            assert!(dropped.ast().as_drop_view().unwrap().applicable());
            let catalog = dropped.into_context();
            assert!(catalog.get_view_impl(&owner).is_none());
            assert!(catalog.get_sequence_impl(&counter).is_none());
            assert!(catalog.dependency_targets(&sequence_id).is_empty());
            assert!(catalog.registered_dependents(&owner_id).is_empty());
            assert!(catalog.dependency_targets(&default_id).is_empty());
            let default = catalog
                .get_table_impl(&consumer)
                .unwrap()
                .get_column_def(&column)
                .unwrap();
            assert!(default.default_expression().is_none());
        }
        assert!(parent.get_view_impl(&owner).is_some());
        assert!(parent.get_sequence_impl(&counter).is_some());
        let default = parent
            .get_table_impl(&consumer)
            .unwrap()
            .get_column_def(&column)
            .unwrap();
        assert!(default.default_expression().is_some());
        Ok(())
    }

    #[test]
    fn type_drop_cascades_through_view_outputs_and_view_row_arrays() -> testresult::TestResult {
        let parent = column_rename::schema(&[
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE VIEW public.v AS SELECT NULL::public.mood AS first, NULL::public.mood[] AS second",
            "CREATE VIEW public.consumer AS SELECT NULL::public.v[] AS payload",
        ])?
        .freeze();
        let result = apply_ownership_sql(
            column_rename::child(&parent),
            "DROP TYPE public.mood CASCADE",
        )?;
        assert!(result.context().problems().is_empty());
        for name in ["v", "consumer"] {
            let name = column_rename::name(name);
            assert!(result.context().get_view_impl(&name).is_none());
            assert!(parent.get_view_impl(&name).is_some());
        }
        Ok(())
    }

    #[test]
    fn view_drop_cascades_to_table_column_and_check() -> testresult::TestResult {
        let parent = column_rename::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE TABLE public.t (payload public.v, x integer CHECK (payload IS NULL))",
        ])?
        .freeze();
        let result =
            apply_ownership_sql(column_rename::child(&parent), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        assert!(
            result
                .context()
                .get_view_impl(&column_rename::name("v"))
                .is_none()
        );
        let name = column_rename::name("t");
        let table = result.context().get_table_impl(&name).unwrap();
        let x = ColumnName::from("x");
        assert_eq!(table.column_names(), vec![x.clone()]);
        assert!(
            table
                .get_column_def(&x)
                .unwrap()
                .constraints()
                .iter()
                .all(|c| c.as_check().is_none())
        );
        assert_eq!(
            parent.get_table_impl(&name).unwrap().column_names().len(),
            2
        );
        Ok(())
    }

    #[test]
    fn view_drop_cascades_through_a_view_column_of_its_row_type() -> testresult::TestResult {
        let parent = column_rename::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS id",
            "CREATE VIEW public.consumer AS SELECT NULL::public.v AS payload FROM public.v",
        ])?
        .freeze();
        let result =
            apply_ownership_sql(column_rename::child(&parent), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        for name in ["v", "consumer"] {
            let name = column_rename::name(name);
            assert!(result.context().get_view_impl(&name).is_none());
            assert!(parent.get_view_impl(&name).is_some());
        }
        Ok(())
    }

    #[test]
    fn ordinary_view_cascade_removes_inherited_materialized_view_and_index()
    -> testresult::TestResult {
        let catalog = column_rename::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE MATERIALIZED VIEW public.mv AS SELECT * FROM public.v",
            "CREATE INDEX mv_idx ON public.mv (n)",
        ])?
        .freeze();
        let view = column_rename::name("v");
        let materialized = column_rename::name("mv");
        let index = column_rename::name("mv_idx");
        let view_id = DependencyIdentity::View(catalog.get_view_impl(&view).unwrap().id());
        let materialized_id =
            DependencyIdentity::View(catalog.get_view_impl(&materialized).unwrap().id());
        let index_id = DependencyIdentity::Index(index.clone());
        assert_eq!(
            catalog.dependency_targets(&materialized_id),
            std::slice::from_ref(&view_id)
        );
        assert_eq!(
            catalog.dependency_targets(&index_id),
            std::slice::from_ref(&materialized_id)
        );

        let result =
            apply_ownership_sql(column_rename::child(&catalog), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        let applied = result.into_context();
        assert!(applied.get_view_impl(&view).is_none());
        assert!(applied.get_view_impl(&materialized).is_none());
        assert!(applied.get_index_impl(&index).is_none());
        for name in [&view, &materialized, &index] {
            assert!(applied.object_kind(name).is_none());
        }
        for identity in [view_id, materialized_id, index_id] {
            assert!(applied.registered_dependents(&identity).is_empty());
            assert!(applied.dependency_targets(&identity).is_empty());
        }
        assert!(catalog.get_index_impl(&index).is_some());
        Ok(())
    }

    #[test]
    fn registered_removals_work_across_statement_kinds() -> testresult::TestResult {
        use crate::{ast::Dialect, context::TableInfoRead, test_helpers::checks};

        let mut context = checks::context(Dialect::postgres());
        for ddl in [
            "CREATE TABLE parent (id integer CONSTRAINT parent_pk PRIMARY KEY)",
            "CREATE TABLE child (id integer, CONSTRAINT fk FOREIGN KEY (id) REFERENCES parent(id))",
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE VIEW public.dependent AS SELECT n FROM public.v",
        ] {
            context = checks::apply(context, ddl)?.into_context();
            assert!(context.problems().is_empty());
        }
        let view = column_rename::name("v");
        let dependent_view = column_rename::name("dependent");
        let index = DependencyIdentity::Index(column_rename::name("parent_pk"));
        let view_id = DependencyIdentity::View(context.get_view_impl(&view).unwrap().id());
        let foreign_key_edge = context.registered_dependents(&index)[0].clone();
        let foreign_key_id = foreign_key_edge.dependent().clone();
        let view_edge = context
            .registered_dependents(&view_id)
            .iter()
            .find(|edge| {
                edge.dependent()
                    == &DependencyIdentity::View(
                        context.get_view_impl(&dependent_view).unwrap().id(),
                    )
            })
            .expect("registered dependent view")
            .clone();
        let parent_key = DependencyIdentity::Constraint(
            context
                .get_table_impl(&column_rename::name("parent"))
                .unwrap()
                .id(),
            "parent_pk".to_owned(),
        );

        // Use the real registered removal actions with the other initiating statement.
        let frozen = context.freeze();
        let mut layer = column_rename::child(&frozen);
        layer.register_dependency(parent_key, view_edge);
        let applied = checks::apply(
            layer,
            "ALTER TABLE parent DROP CONSTRAINT parent_pk CASCADE",
        )?
        .into_context();
        assert!(applied.problems().is_empty());
        assert!(applied.get_view_impl(&view).is_some());
        assert!(applied.get_view_impl(&dependent_view).is_none());
        assert!(
            applied
                .view_tombstone(&dependent_view)
                .unwrap()
                .cause()
                .as_alter_table()
                .is_some()
        );

        let mut layer = column_rename::child(&frozen);
        layer.register_dependency(view_id, foreign_key_edge);
        let applied = checks::apply(layer, "DROP VIEW public.v CASCADE")?.into_context();
        assert!(applied.problems().is_empty());
        let child = applied
            .get_table_impl(&column_rename::name("child"))
            .unwrap();
        assert!(child.catalog_foreign_keys().next().is_none());
        assert!(
            applied
                .get_index_impl(&column_rename::name("parent_pk"))
                .is_some()
        );
        assert!(applied.dependency_targets(&foreign_key_id).is_empty());
        Ok(())
    }

    #[test]
    fn inherited_index_ownership_follows_rename_and_atomic_drop() -> testresult::TestResult {
        let parent = column_rename::schema(&[
            "CREATE MATERIALIZED VIEW public.mv AS SELECT 1::integer AS n",
            "CREATE INDEX mv_idx ON public.mv (n)",
            "CREATE VIEW public.dependent AS SELECT n FROM public.mv",
        ])?
        .freeze();
        let catalog = apply_ownership_sql(
            column_rename::child(&parent),
            "ALTER INDEX public.mv_idx RENAME TO mv_key",
        )?
        .into_context()
        .freeze();
        let mv = column_rename::name("mv");
        let idx = column_rename::name("mv_key");
        let old = column_rename::name("mv_idx");
        let dependent = column_rename::name("dependent");
        let identity = DependencyIdentity::View(catalog.get_view_impl(&mv).unwrap().id());
        let edges = catalog.registered_dependents(&identity);
        assert!(
            edges
                .iter()
                .any(|edge| edge.dependent() == &DependencyIdentity::Index(idx.clone()))
        );
        assert!(
            !edges
                .iter()
                .any(|edge| edge.dependent() == &DependencyIdentity::Index(old.clone()))
        );
        let rejected = apply_ownership_sql(
            column_rename::child(&catalog),
            "DROP MATERIALIZED VIEW public.mv",
        )?;
        assert!(!rejected.ast().as_drop_view().unwrap().applicable());
        assert!(rejected.context().get_view_impl(&mv).is_some());
        assert!(rejected.context().get_index_impl(&idx).is_some());
        let applied = apply_ownership_sql(
            rejected.into_context(),
            "DROP MATERIALIZED VIEW public.mv CASCADE",
        )?;
        assert!(applied.ast().as_drop_view().unwrap().applicable());
        let applied = applied.into_context();
        assert!(applied.get_view_impl(&mv).is_none());
        assert!(applied.get_view_impl(&dependent).is_none());
        assert!(applied.get_index_impl(&idx).is_none());
        assert!(applied.registered_dependents(&identity).is_empty());
        assert!(catalog.get_index_impl(&idx).is_some());
        Ok(())
    }

    #[test]
    fn cascade_removes_only_registered_defaults_from_a_surviving_view() -> testresult::TestResult {
        use crate::{context::TypeInfoRead, sem::TypeReference};

        let catalog = column_rename::schema(&[
            "CREATE MATERIALIZED VIEW public.mv AS SELECT 1::integer AS n",
            "CREATE INDEX mv_idx ON public.mv (n)",
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE VIEW public.defaults AS SELECT true AS a, true AS b, true AS c",
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.mv IS NULL)",
            "ALTER VIEW public.defaults ALTER COLUMN b SET DEFAULT (NULL::public.mv IS NULL AND NULL::public.mood IS NULL)",
            "ALTER VIEW public.defaults ALTER COLUMN c SET DEFAULT (NULL::public.mood IS NULL)",
        ])?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let owner = column_rename::name("defaults");
        let mv = column_rename::name("mv");
        let mood = column_rename::name("mood");
        let id = catalog.get_view_impl(&owner).unwrap().id();
        let defaults =
            ["a", "b", "c"].map(|name| DependencyIdentity::ViewColumnDefault(id, name.into()));
        let target = |name| {
            DependencyIdentity::Type(TypeReference::bound(
                catalog.type_id_impl(name).unwrap(),
                false,
            ))
        };
        let mv_type = target(&mv);
        let mood_type = target(&mood);
        let catalog = catalog.freeze();

        let blocked = apply_ownership_sql(
            column_rename::child(&catalog),
            "DROP MATERIALIZED VIEW public.mv RESTRICT",
        )?;
        assert!(!blocked.ast().as_drop_view().unwrap().applicable());
        assert!(blocked.context().get_view_impl(&mv).is_some());
        for default in &defaults[..2] {
            assert!(catalog.dependency_targets(default).contains(&mv_type));
            assert!(
                catalog
                    .registered_dependents(&mv_type)
                    .iter()
                    .any(|edge| edge.dependent() == default)
            );
        }

        let result = apply_ownership_sql(
            column_rename::child(&catalog),
            "DROP MATERIALIZED VIEW public.mv CASCADE",
        )?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        let child = result.context();
        assert!(child.get_view_impl(&mv).is_none());
        assert!(
            child
                .get_index_impl(&column_rename::name("mv_idx"))
                .is_none()
        );
        assert_eq!(child.get_view_impl(&owner).unwrap().id(), id);
        let columns = child
            .get_view_impl(&owner)
            .unwrap()
            .ordinary_definition()
            .unwrap()
            .column_defaults();
        assert_eq!(columns.len(), 1);
        assert_eq!(columns[0].0.as_str(), "c");
        for default in &defaults[..2] {
            assert!(child.dependency_targets(default).is_empty());
            assert!(
                !child
                    .registered_dependents(&mood_type)
                    .iter()
                    .any(|edge| edge.dependent() == default)
            );
        }
        assert!(child.dependency_targets(&defaults[2]).contains(&mood_type));
        assert_eq!(
            catalog
                .get_view_impl(&owner)
                .unwrap()
                .ordinary_definition()
                .unwrap()
                .column_defaults()
                .len(),
            3
        );
        assert!(
            catalog
                .dependency_targets(&defaults[1])
                .contains(&mood_type)
        );
        assert!(
            catalog
                .get_index_impl(&column_rename::name("mv_idx"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn view_default_removal_action_accepts_a_sequence_registration() -> testresult::TestResult {
        use crate::{context::TypeInfoRead, sem::TypeReference};

        let mut catalog = column_rename::schema(&[
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE SEQUENCE public.counter",
            "CREATE VIEW public.defaults AS SELECT true AS a",
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.mood IS NULL)",
        ])?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let owner = column_rename::name("defaults");
        let sequence = column_rename::name("counter");
        let id = catalog.get_view_impl(&owner).unwrap().id();
        let default = DependencyIdentity::ViewColumnDefault(id, "a".into());
        let sequence_id =
            DependencyIdentity::Sequence(catalog.get_sequence_impl(&sequence).unwrap().id());
        let mood_id = DependencyIdentity::Type(TypeReference::bound(
            catalog.type_id_impl(&column_rename::name("mood")).unwrap(),
            false,
        ));
        // Register the production removal action on a second target without
        // relying on sequence-expression registration in the shared visitor.
        let action = catalog
            .registered_dependents(&mood_id)
            .iter()
            .find(|edge| edge.dependent() == &default)
            .unwrap()
            .clone();
        catalog
            .inner
            .catalog
            .register_dependency(sequence_id.clone(), action);
        let child =
            apply_ownership_sql(catalog, "DROP SEQUENCE public.counter CASCADE")?.into_context();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_sequence_impl(&sequence).is_none());
        assert!(
            child
                .get_view_impl(&owner)
                .unwrap()
                .ordinary_definition()
                .unwrap()
                .column_defaults()
                .is_empty()
        );
        assert!(child.dependency_targets(&default).is_empty());
        assert!(
            !child
                .registered_dependents(&mood_id)
                .iter()
                .any(|edge| edge.dependent() == &default)
        );
        assert!(child.registered_dependents(&sequence_id).is_empty());
        Ok(())
    }

    #[test]
    fn view_default_registration_follows_definition_changes() -> testresult::TestResult {
        use crate::{context::TypeInfoRead, sem::TypeReference};

        let catalog = column_rename::schema(&[
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE TYPE public.tone AS ENUM ('ok')",
            "CREATE VIEW public.defaults AS SELECT true AS a",
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.mood IS NULL)",
        ])?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let name = column_rename::name("defaults");
        let id = catalog.get_view_impl(&name).unwrap().id();
        let dependent = DependencyIdentity::ViewColumnDefault(id, "a".into());
        let target = |name| {
            DependencyIdentity::Type(TypeReference::bound(
                catalog.type_id_impl(&column_rename::name(name)).unwrap(),
                false,
            ))
        };
        let mood = target("mood");
        let tone = target("tone");
        let catalog = catalog.freeze();

        let child = apply_ownership_sql(
            column_rename::child(&catalog),
            "CREATE OR REPLACE VIEW public.defaults AS SELECT false AS a",
        )?
        .into_context();
        assert!(child.problems().is_empty());
        assert_eq!(child.get_view_impl(&name).unwrap().id(), id);
        assert!(child.dependency_targets(&dependent).contains(&mood));

        let rejected = apply_ownership_sql(
            child,
            "ALTER VIEW public.defaults ALTER COLUMN absent SET DEFAULT (NULL::public.tone IS NULL)",
        )?.into_context();
        assert!(!rejected.problems().is_empty());
        assert!(rejected.dependency_targets(&dependent).contains(&mood));
        assert!(
            !rejected
                .registered_dependents(&tone)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );

        let replaced = apply_ownership_sql(
            rejected,
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.tone IS NULL)",
        )?
        .into_context();
        assert!(
            !replaced
                .registered_dependents(&mood)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        assert!(replaced.dependency_targets(&dependent).contains(&tone));
        let replaced = replaced.freeze();
        for sql in [
            "ALTER VIEW public.defaults ALTER COLUMN a DROP DEFAULT",
            "DROP VIEW public.defaults RESTRICT",
        ] {
            let child = apply_ownership_sql(column_rename::child(&replaced), sql)?.into_context();
            assert!(child.problems().is_empty(), "{:?}", child.problems());
            assert!(child.dependency_targets(&dependent).is_empty());
            assert!(
                !child
                    .registered_dependents(&tone)
                    .iter()
                    .any(|edge| edge.dependent() == &dependent)
            );
        }
        assert!(replaced.dependency_targets(&dependent).contains(&tone));
        assert!(catalog.dependency_targets(&dependent).contains(&mood));
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod test_sqlite_drop_view {
    use crate::{
        ast::Dialect,
        context::{
            BaseParseContext, ParseContext, SchemaFileContext, TableInfoRead, TriggerInfoRead,
            ViewInfoRead, ViewInfoWrite,
        },
        names::FullName,
        parse_statements,
        sem::{SemAst, TriggerIdentity},
        test_helpers::{
            TestParseContext,
            column_rename::{child, sqlite, sqlite_schema},
            create_cache_context,
        },
    };

    #[test]
    fn suppressed_diagnostics_leave_the_shadowed_view_and_table_intact() -> testresult::TestResult {
        let mut context =
            sqlite_schema(&["CREATE VIEW main.v AS SELECT 1 n", "CREATE TEMP TABLE v(n)"])?;
        let statement = parse_statements("DROP VIEW IF EXISTS v", Dialect::sqlite())
            .next()
            .unwrap()?;
        context.begin_parameter_type_analysis();
        let ast =
            SemAst::from_ast_node(statement.node(), &mut context, &mut create_cache_context())?;
        let drop = ast.as_drop_view().unwrap();
        let diagnostics = context.analysis_state_mut().take_problems();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code(), "drop_view_wrong_kind");
        context.finish_analysis(Ok(()))?;
        assert!(context.problems().is_empty());
        assert!(!drop.applicable());
        let context = context.apply_drop_view(drop)?;
        assert!(
            context
                .get_view_impl(&FullName::with_schema("main", "v"))
                .is_some()
        );
        assert!(
            context
                .get_table_impl(&FullName::with_schema("temp", "v"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn turso_drop_records_no_trigger_removals() -> testresult::TestResult {
        let parent = sqlite_schema(&[
            "CREATE VIEW v AS SELECT 1 n",
            "CREATE TRIGGER audit INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
        ])?
        .freeze();
        let engine = TestParseContext::default().with_index_maintenance_engine("Turso")?;
        let context = SchemaFileContext::new(
            std::path::Path::new("drop-view.sql"),
            &parent,
            parent.get_args(),
            engine.metadata(),
        );
        let pair = sqlite(context, "DROP VIEW v")?;
        let drop = pair.ast().as_drop_view().unwrap();
        assert!(drop.applicable());
        assert!(drop.trigger_removals().is_empty());
        assert!(
            pair.context()
                .get_view_impl(&FullName::with_schema("main", "v"))
                .is_none()
        );
        let trigger = TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"));
        assert!(pair.context().trigger(&trigger).is_some());
        Ok(())
    }

    #[test]
    fn masks_only_the_selected_view_and_its_triggers_across_layers() -> testresult::TestResult {
        let setup = [
            "CREATE TABLE items(n)",
            "CREATE VIEW v AS SELECT n FROM items",
            "CREATE VIEW dependent AS SELECT n FROM v",
            "CREATE TRIGGER audit INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "CREATE TEMP VIEW v AS SELECT 2 n",
        ];
        let parent = sqlite_schema(&setup)?.freeze();
        let oracle = rusqlite::Connection::open_in_memory()?;
        for sql in setup {
            oracle.execute_batch(sql)?;
        }
        let main = FullName::with_schema("main", "v");
        let temp = FullName::with_schema("temp", "v");
        let trigger = TriggerIdentity::sqlite(&FullName::with_schema("main", "audit"));
        assert!(parent.trigger(&trigger).is_some());
        let sql = "DROP VIEW V";
        oracle.execute_batch(sql)?;
        let pair = sqlite(child(&parent), sql)?;
        let drop = pair.ast().as_drop_view().unwrap();
        assert_eq!(
            drop.removals(),
            &[parent.get_view_impl(&temp).unwrap().id()]
        );
        let after_temp = pair.into_context().freeze();
        assert!(after_temp.get_view_impl(&temp).is_none());
        assert!(after_temp.get_view_impl(&main).is_some());
        assert!(after_temp.trigger(&trigger).is_some());

        let sql = "DROP VIEW MAIN.V";
        oracle.execute_batch(sql)?;
        let pair = sqlite(child(&after_temp), sql)?;
        let drop = pair.ast().as_drop_view().unwrap();
        assert_eq!(
            drop.removals(),
            &[after_temp.get_view_impl(&main).unwrap().id()]
        );
        assert_eq!(drop.trigger_removals(), std::slice::from_ref(&trigger));
        let after_main = pair.into_context().freeze();
        assert!(after_main.trigger(&trigger).is_none());
        assert!(
            after_main
                .sqlite_relation_identity(&FullName::with_schema("MAIN", "V"))
                .is_none()
        );
        for name in ["items", "dependent"] {
            assert!(
                after_main
                    .sqlite_relation_identity(&FullName::with_schema("main", name))
                    .is_some()
            );
        }
        let remaining: i64 = oracle.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('items', 'dependent', 'audit', 'v')",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(remaining, 2);
        assert!(parent.get_view_impl(&temp).is_some());
        assert!(parent.get_view_impl(&main).is_some());
        assert!(parent.trigger(&trigger).is_some());

        let recreated = sqlite(child(&after_main), "CREATE VIEW V AS SELECT 3 n")?.into_context();
        assert!(recreated.problems().is_empty());
        assert!(recreated.get_view_impl(&main).is_some());
        assert!(after_main.get_view_impl(&main).is_none());
        Ok(())
    }
}

#[cfg(test)]
mod drop_view_tests {
    use std::path::Path;

    use crate::{
        ast::ObjectKind,
        context::{
            ExtensionInfoRead, MutSourcePathWithSpan, ParseContext, TypeInfoRead, ViewInfoRead,
        },
        names::{FullName, SchemaName},
        sem::{OwnershipIdentity, SourcePathWithSpan, ViewDropCause},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer, source_span,
        },
    };

    #[rstest::rstest]
    #[case::restriction("DROP VIEW public.base", Some("drop_view_dependency"))]
    #[case::missing("DROP VIEW public.base, missing CASCADE", Some("view_not_found"))]
    #[case::wrong_kind(
        "DROP VIEW IF EXISTS public.base, public.other CASCADE",
        Some("drop_view_wrong_kind")
    )]
    #[case::cascade("DROP VIEW public.base CASCADE", None)]
    #[case::group("DROP VIEW public.leaf, public.base, public.base", None)]
    fn applies_the_group_atomically(
        #[case] sql: &str,
        #[case] diagnostic: Option<&str>,
    ) -> testresult::TestResult {
        let applicable = diagnostic.is_none();
        let mut context = ownership_context();
        for ddl in [
            "CREATE VIEW public.base AS SELECT 1 AS n",
            "CREATE VIEW public.leaf AS SELECT * FROM public.base",
            "CREATE TABLE public.other (n integer)",
        ] {
            context = apply_ownership_sql(context, ddl)?.into_context();
            assert!(context.problems().is_empty());
        }
        let parent = context.freeze();
        let path = Path::new("drop-views.sql");
        let mut layer = schema_layer(path, &parent);
        layer.set_source_path_with_span(&SourcePathWithSpan::new(path, source_span().span()));
        let result = apply_ownership_sql(layer, sql)?;
        let statement = result.ast().as_drop_view().unwrap();
        assert_eq!(statement.applicable(), applicable);
        assert_eq!(statement.source().as_ref().unwrap().source_path(), path);
        assert!(statement.targets()[0].lookup().as_resolved().is_some());
        let codes: Vec<_> = result
            .context()
            .problems()
            .iter()
            .map(|problem| problem.code())
            .collect();
        assert_eq!(codes, diagnostic.into_iter().collect::<Vec<_>>());

        let child = result.into_context().freeze();
        for name in ["base", "leaf"] {
            let name = FullName::with_schema("public", name);
            assert!(parent.get_view_impl(&name).is_some());
            assert!(parent.get_type_impl(&name).is_some());
            assert_eq!(child.get_view_impl(&name).is_none(), applicable);
            assert_eq!(child.get_type_impl(&name).is_none(), applicable);
            if applicable {
                let tombstone = child.view_tombstone(&name).unwrap();
                let ViewDropCause::View(cause) = tombstone.cause() else {
                    panic!("expected DROP VIEW provenance");
                };
                assert_eq!(cause.source().as_ref().unwrap().source_path(), path);
            } else {
                assert!(child.view_tombstone(&name).is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn only_the_owning_extension_script_can_drop_its_member() -> testresult::TestResult {
        let mut install = ownership_context();
        install.enter_extension_script("extension_one", Some("public"));
        let parent = apply_ownership_sql(install, "CREATE VIEW public.member AS SELECT 1 AS n")?
            .into_context()
            .freeze();
        let name = FullName::with_schema("public", "member");
        let identity = OwnershipIdentity::named(ObjectKind::VIEW, &name);
        let path = Path::new("extension-update.sql");
        let outside = apply_ownership_sql(
            schema_layer(path, &parent),
            "DROP VIEW public.member CASCADE",
        )?;
        assert!(outside.context().get_view_impl(&name).is_some());
        assert!(!outside.context().problems().is_empty());

        let mut update = schema_layer(path, &parent);
        update.enter_extension_script("extension_one", Some("public"));
        let dropped = apply_ownership_sql(update, "DROP VIEW public.member")?.into_context();
        assert!(dropped.problems().is_empty());
        assert!(dropped.get_view_impl(&name).is_none());
        assert_eq!(dropped.extension_membership(&identity), None);
        assert_eq!(
            parent.extension_membership(&identity),
            Some("extension_one")
        );

        let recreated = apply_ownership_sql(dropped, "CREATE VIEW public.member AS SELECT 2 AS n")?
            .into_context();
        assert!(recreated.problems().is_empty());
        assert!(recreated.view_tombstone(&name).is_none());
        assert_eq!(
            recreated.extension_membership(&identity),
            Some("extension_one")
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case("CREATE VIEW", "DROP VIEW")]
    #[case("CREATE MATERIALIZED VIEW", "DROP MATERIALIZED VIEW")]
    fn search_path_shadows_views_and_if_exists_accepts_missing_targets(
        #[case] create: &str,
        #[case] drop: &str,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        let definition = format!("{create} public.v AS SELECT 1 AS n");
        for ddl in [
            "CREATE SCHEMA shadow",
            "CREATE TABLE shadow.v (n integer)",
            &definition,
        ] {
            context = apply_ownership_sql(context, ddl)?.into_context();
            assert!(context.problems().is_empty());
        }
        context.set_search_path(&[SchemaName::from("shadow"), SchemaName::from("public")]);
        let parent = context.freeze();
        let path = Path::new("view-path.sql");
        let rejected =
            apply_ownership_sql(schema_layer(path, &parent), &format!("{drop} IF EXISTS v"))?;
        let statement = rejected.ast().as_drop_view().unwrap();
        assert!(!statement.applicable());
        assert_eq!(
            statement.targets()[0].lookup().as_wrong_kind().unwrap().0,
            &FullName::with_schema("shadow", "v")
        );

        let dropped =
            apply_ownership_sql(schema_layer(path, &parent), &format!("{drop} public.v"))?
                .into_context();
        assert!(dropped.problems().is_empty());
        let skipped = apply_ownership_sql(dropped, &format!("{drop} IF EXISTS public.v, missing"))?;
        let statement = skipped.ast().as_drop_view().unwrap();
        assert!(statement.applicable());
        assert!(statement.removals().is_empty());
        assert!(
            statement
                .targets()
                .iter()
                .all(|target| target.lookup().is_missing())
        );
        assert!(skipped.context().problems().is_empty());
        Ok(())
    }
}

#[cfg(test)]
mod test_replacement_preserves_view_privileges {
    use crate::{
        context::ViewInfoRead,
        names::FullName,
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn replacement_preserves_privilege_history() -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE VIEW public.v AS SELECT 1 AS id",
        )?
        .into_context();
        let context =
            apply_ownership_sql(context, "GRANT SELECT ON public.v TO PUBLIC")?.into_context();
        let result =
            apply_ownership_sql(context, "CREATE OR REPLACE VIEW public.v AS SELECT 2 AS id")?;
        assert!(result.context().problems().is_empty());
        let name = FullName::with_schema("public", "v");
        assert_eq!(
            result
                .context()
                .get_view_impl(&name)
                .unwrap()
                .ordinary_definition()
                .unwrap()
                .privilege_declarations()
                .len(),
            1
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_set_operation_catalog {
    use crate::{
        ast::Dialect,
        context::ViewInfoRead,
        names::FullName,
        sem::PgBuiltInType,
        test_helpers::{ownership::apply_ownership_sql, set_operations},
    };

    #[test]
    fn rejected_set_queries_preserve_catalog_and_allow_following_statements()
    -> testresult::TestResult {
        let context = set_operations::context(Dialect::postgres());
        let initial = apply_ownership_sql(context, "CREATE VIEW kept AS SELECT 1::bigint AS x")?;
        let rejected = apply_ownership_sql(
            initial.into_context(),
            "CREATE OR REPLACE VIEW kept AS SELECT 1 AS x UNION SELECT 'x'::text",
        )?;
        let name = FullName::with_schema("public", "kept");
        let kept = rejected.context().get_view_impl(&name).unwrap();
        assert_eq!(
            kept.result_columns().get_column_at(0).unwrap().col_type(),
            &Some(PgBuiltInType::int8())
        );
        let rejected = apply_ownership_sql(
            rejected.into_context(),
            "CREATE MATERIALIZED VIEW absent AS SELECT 1 UNION SELECT 1,2",
        )?;
        assert!(
            rejected
                .context()
                .get_view_impl(&FullName::with_schema("public", "absent"))
                .is_none()
        );
        let recovered = apply_ownership_sql(
            rejected.into_context(),
            "CREATE VIEW next AS SELECT 1 AS x UNION SELECT 2::bigint",
        )?;
        let next = recovered
            .context()
            .get_view_impl(&FullName::with_schema("public", "next"))
            .unwrap();
        assert_eq!(
            next.result_columns().get_column_at(0).unwrap().col_type(),
            &Some(PgBuiltInType::int8())
        );
        assert_eq!(recovered.context().problems().len(), 2);
        Ok(())
    }
}
