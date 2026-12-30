use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{TablespaceId, View},
    context::{
        BaseParseContext, ExtensionInfoRead, FrozenBaseContext, IndexInfoRead, OperatorInfoRead,
        ParseContext, SequenceInfoRead, TableInfoRead, TriggerInfoWrite, TypeInfoRead,
        ViewDependents, ViewInfoRead, ViewInfoWrite,
        dependency::{
            CatalogDependent, DependencyDropAnalysis, DependencyIdentity, DependencyKind,
            DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::{
            SchemaCatalog, SchemaFileContext,
            layered_map::{Definition, IdentifiedDefinition},
            table_rename::RenameUpdates,
        },
    },
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterView, AnalysisError, AnalysisProblem, CascadeRemoval,
        CascadeTarget, ColumnRename, CreateRule, CreateTableAs, CreateView, DropView,
        ExtensionMembershipChange, Kind, OwnershipIdentity, ResultColumnCollection,
        SourcePathWithSpan, TypeReference, ViewDropCause, ViewId, problem::CreationProblem,
    },
};
use std::sync::Arc;

impl Definition<FullName> for View {
    type Deletion = ViewDropCause;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.get_view_impl(key)
    }
}

impl IdentifiedDefinition<FullName> for View {
    type Id = ViewId;
    fn identity(&self) -> ViewId {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: ViewId) -> Option<&FullName> {
        Some(base.get_view_by_id(id)?.0)
    }
}

#[derive(Clone, Debug)]
pub(super) struct DependentView(ViewId);

impl DependentView {
    pub(super) fn registration(id: ViewId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(DependencyIdentity::View(id), kind, Arc::new(Self(id)))
    }

    pub(super) const fn new(id: ViewId) -> Self {
        Self(id)
    }
}

impl CascadeRemoval for DependentView {
    fn target(&self) -> CascadeTarget {
        CascadeTarget::View(self.0)
    }

    fn restrict_problem(
        &self,
        name: Option<&FullName>,
        _context: &dyn BaseParseContext,
    ) -> Option<String> {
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

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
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

impl SchemaCatalog {
    pub(super) fn insert_view(&mut self, key: &FullName, view: &View) {
        self.views.insert(key, view.clone());
    }

    pub(super) fn rekey_view(
        &mut self,
        old: &FullName,
        new: &FullName,
    ) -> Result<(), AnalysisError> {
        Ok(self.views.rekey(old, new)?)
    }
}

impl SchemaFileContext {
    fn remove_operator_dependent_view(&mut self, name: &FullName) -> Result<(), AnalysisError> {
        let Some(definition) = self.get_view_impl(name).cloned() else {
            return AnalysisError::raise_unexpected_input(
                "resolved dependent view missing from catalog",
            );
        };
        let location = self.inner.catalog.source.clone();
        self.inner.catalog.mask_view(
            name.clone(),
            definition,
            ViewDropCause::Operator,
            DependencyRemovalSource::from_operator_drop(location.as_ref()),
        )?;
        Ok(())
    }
}

impl SchemaFileContext {
    fn relocate_view(
        &mut self,
        key: &FullName,
        destination: &TableName,
        view: &View,
    ) -> Result<(), AnalysisError> {
        let old = TableName::from(key.clone());
        let new = destination.full_name();
        if new == key {
            return self.inner.catalog.store_view(key, view);
        }
        let updates = RenameUpdates::prepare_type(self, &old, destination)?;
        let mut indexes = Vec::new();
        let mut moves = Vec::new();
        if key.schema() != new.schema()
            && let Some(schema) = new.schema()
        {
            for index in self.indexes_for_view(view.id()) {
                let target = index.name().replace_schema(schema);
                indexes.push((index.name().clone(), index.clone().with_name(&target)));
            }
            for sequence in self.sequences_owned_by(&old) {
                let (original, _) = self
                    .get_sequence_by_id(sequence.id())
                    .expect("owned sequence");
                let target = original.replace_schema(schema);
                moves.push((original.clone(), sequence, target));
            }
        }
        for (original, replacement) in indexes {
            self.apply_index_rename(&original, &replacement)?;
        }
        let catalog = &mut self.inner.catalog;
        updates.commit(catalog);
        for (original, sequence, target) in moves {
            catalog.relocate_sequence(&original, &target, &sequence.with_catalog_name(&target))?;
        }
        let kind = if view.is_materialized() {
            ObjectKind::MATERIALIZED_VIEW
        } else {
            ObjectKind::VIEW
        };
        catalog.rename_extension_member(kind, key, new);
        let row_type = catalog.type_id_impl(key);
        catalog.vacate_generated_array_name(new);
        catalog.renamed_relations.insert(key.clone());
        if row_type.is_some() {
            catalog.types.rekey(key, new)?;
        }
        catalog.rekey_view(key, new)?;
        catalog.store_view(new, view)?;
        catalog.rename_generated_array(new);
        Ok(())
    }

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
        if let Some(extension) = self.recorded_extension_membership(&member) {
            if source.blocks_extension_removal(&DependencyIdentity::View(view.id()), self) {
                return Err(AnalysisError::unexpected_input_error(
                    "cascading to an extension-owned view is unsupported (#1197)",
                ));
            }
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            self.inner.catalog.apply_extension_membership(&change);
        }
        self.inner
            .catalog
            .mask_view(name.clone(), view, source.view_drop_cause(), source)?;
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn register_view_dependencies(
        &mut self,
        name: &FullName,
        view: &View,
    ) -> Result<(), AnalysisError> {
        let id = view.id();
        let targets = self.semantic_dependency_targets(|visitor| view.query().visit(visitor))?;
        let mut defaults = Vec::new();
        for (column, expression) in view.column_defaults() {
            let targets = self.semantic_dependency_targets(|visitor| expression.visit(visitor))?;
            defaults.push((column, targets));
        }

        let previous_defaults: Vec<_> = self
            .get_view_impl(name)
            .into_iter()
            .flat_map(View::default_identities)
            .collect();
        for default in previous_defaults {
            self.clear_dependency_sources(&default);
        }
        self.clear_view_query_dependencies(id);

        self.register_namespace(
            name,
            DependentView::registration(id, DependencyKind::Normal),
        );
        self.register_view_query_dependencies(id, targets.into_vec(), view.access_method());
        for (column, targets) in defaults {
            self.register_view_default_dependencies(id, column.clone(), targets.into_vec());
        }
        Ok(())
    }

    fn register_view_query_dependencies(
        &mut self,
        id: ViewId,
        targets: Vec<DependencyIdentity>,
        access_method: Option<&str>,
    ) {
        let removal = Arc::new(DependentView(id));
        let registration = DependencyRegistration::new(
            DependencyIdentity::view(id),
            DependencyKind::Normal,
            removal.clone(),
        );
        for target in targets {
            if let DependencyIdentity::Operator(operator_id) = &target
                && let Some(operator) = self.operator_by_id(*operator_id)
            {
                self.update_operator_dependent(
                    &operator,
                    &CascadeTarget::View(id),
                    Some(removal.as_ref()),
                );
            }
            self.register_dependency(target, registration.clone());
        }
        if let Some(method) = access_method {
            self.register_dependency(
                DependencyIdentity::AccessMethod(method.to_owned()),
                registration,
            );
        }
    }

    fn register_view_default_dependencies(
        &mut self,
        id: ViewId,
        column: ColumnName,
        targets: Vec<DependencyIdentity>,
    ) {
        let relation = DependencyIdentity::view(id);
        let dependent = DependencyIdentity::view_column_default(id, column.clone());
        let action = Arc::new(DependentViewColumnDefault(id, column));
        let registration =
            DependencyRegistration::new(dependent.clone(), DependencyKind::Normal, action.clone());
        for target in targets.into_iter().filter(|target| *target != relation) {
            self.register_dependency(target, registration.clone());
        }
        self.register_dependency(
            relation,
            DependencyRegistration::new(dependent, DependencyKind::Owned, action),
        );
    }

    pub(super) fn clear_view_query_dependencies(&mut self, id: ViewId) {
        let relation = DependencyIdentity::view(id);
        for target in self.dependency_targets(&relation).to_vec() {
            if let DependencyIdentity::Operator(operator_id) = target
                && let Some(operator) = self.operator_by_id(operator_id)
            {
                self.update_operator_dependent(&operator, &CascadeTarget::View(id), None);
            }
        }
        self.clear_dependency_sources_matching(&relation, |kind| kind == DependencyKind::Normal);
    }

    pub(super) fn clear_view_default_dependencies(&mut self, view: &View) {
        for default in view.default_identities() {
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
        view: View,
        cause: ViewDropCause,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        self.clear_dependencies(&DependencyIdentity::Relation(name.clone()));
        let id = view.id();
        self.clear_view_query_dependencies(id);
        self.clear_dependencies(&DependencyIdentity::View(id));
        self.clear_view_default_dependencies(&view);
        for column in view.column_dependencies() {
            self.clear_dependencies(&column);
        }
        self.clear_relation_types(&name, source)?;
        let name = self.relation_identity(&name);
        if self.views.remove(&name, view, cause).is_none() {
            return AnalysisError::raise_unexpected_input("missing view during removal");
        }
        self.renamed_relations.insert(name);
        Ok(())
    }
}

#[cfg(test)]
mod view_removal_tests {
    use crate::{
        context::{ObjectInfoRead, ParseContext, TableInfoRead, ViewInfoRead},
        names::FullName,
        sem::{Kind, ViewDropCause},
        test_helpers::{apply_located_ownership_sql, ownership_context, schema_layer},
    };
    use std::path::Path;

    #[rstest::rstest]
    #[case::local(false)]
    #[case::inherited(true)]
    fn table_reuse_preserves_view_deletion(#[case] inherited: bool) -> testresult::TestResult {
        let name = FullName::with_schema("public", "v");
        let create = "CREATE VIEW public.v AS SELECT 1 AS id";
        let layer = apply_located_ownership_sql(ownership_context(), create, create)?;
        let id = layer.get_view_impl(&name).unwrap().id();
        let layer = if inherited {
            schema_layer(Path::new("child.sql"), &layer.freeze())
        } else {
            layer
        };
        let drop = "DROP VIEW public.v";
        let dropped = apply_located_ownership_sql(layer, drop, drop)?;
        assert!(dropped.object_kind(&name).is_none());
        assert!(dropped.get_view_impl(&name).is_none());
        assert!(dropped.get_view_by_id(id).is_none());
        let table = "CREATE TABLE public.v (id integer)";
        let reused = apply_located_ownership_sql(dropped, table, table)?;
        assert!(reused.problems().is_empty(), "{:?}", reused.problems());
        let table_id = reused.get_table_impl(&name).unwrap().id();
        let reused = reused.freeze();
        let child = schema_layer(Path::new("next.sql"), &reused).freeze();
        for catalog in [&reused, &child] {
            assert_eq!(catalog.object_kind(&name), Some(Kind::table()));
            assert_eq!(catalog.get_table_impl(&name).unwrap().id(), table_id);
            assert!(catalog.get_view_impl(&name).is_none());
            assert!(catalog.get_view_by_id(id).is_none());
            let (deleted, cause) = catalog.deleted_view(&name).unwrap();
            assert_eq!(deleted.id(), id);
            let ViewDropCause::View(statement) = cause else {
                panic!("expected DROP VIEW provenance");
            };
            assert_eq!(statement.removals(), &[id]);
            assert_eq!(
                statement.source().as_ref().unwrap().span().len(),
                drop.len()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_query_type_dependencies {
    use crate::{
        catalog_objects::TablespaceId,
        context::{
            BaseParseContext, ParseContext, ViewInfoRead,
            dependency::{DependencyEdge, DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::TypeReference,
        test_helpers,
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
        let mut outgoing = context.direct_dependencies(view);
        outgoing.retain(|edge| {
            edge.kind() != DependencyKind::Tablespace
                && !matches!(edge.target(), DependencyIdentity::Schema(_))
        });
        let incoming = dependent_views(context, target);
        assert_eq!(outgoing.len(), 1);
        assert_eq!(incoming, outgoing);
        assert_eq!(outgoing[0].dependent(), view);
        assert_eq!(outgoing[0].target(), target);
        assert_eq!(outgoing[0].kind(), DependencyKind::Normal);
    }

    #[test]
    fn query_type_edges_follow_view_lifecycle() -> testresult::TestResult {
        let base = test_helpers::postgres(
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
        assert_eq!(
            base.get_view_impl(&FullName::with_schema("public", "m"))
                .unwrap()
                .resolved_tablespace(),
            Some(TablespaceId::PG_DEFAULT)
        );

        let child = test_helpers::apply(
            test_helpers::schema_creation_child(base.clone()),
            "CREATE OR REPLACE VIEW public.v AS SELECT (NULL::public.e IS NULL) AS b;",
        )?;
        assert!(dependent_views(&child, &scalar).is_empty());
        assert_edge(&child, &ordinary, &replacement);
        assert_edge(&child, &materialized, &array);

        let child = test_helpers::apply(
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

impl ViewInfoRead for SchemaCatalog {
    #[cfg(test)]
    fn deleted_view(&self, key: &FullName) -> Option<(&View, &ViewDropCause)> {
        let key = self.relation_identity(key);
        if let Some(deletion) = self.views.deleted(&key) {
            return Some(deletion);
        }
        if self.views.get(&key).is_some() {
            return None;
        }
        self.base.deleted_view(&key)
    }

    fn view_dependents(&self, name: &FullName) -> ViewDependents {
        let target = match self.get_view_impl(name) {
            Some(view) => DependencyIdentity::View(view.id()),
            None => match self.get_table_impl(name) {
                Some(table) => DependencyIdentity::Table(table.id()),
                None => DependencyIdentity::Relation(name.clone()),
            },
        };
        let mut dependents = ViewDependents::default();
        dependents.collect_edges(self, DependencyDropAnalysis::removal_edges(self, &target));
        if let Some(id) = self.type_id_impl(name) {
            for array in [false, true] {
                let target = DependencyIdentity::Type(TypeReference::bound(id, array));
                dependents.collect_edges(self, self.registered_dependents(&target));
            }
        }
        dependents
    }

    fn get_view_by_id(&self, id: ViewId) -> Option<(&FullName, &View)> {
        let (key, view) = self.views.by_id(id)?;
        if self.view_hidden(key) {
            return None;
        }
        Some((key, view))
    }

    fn get_view_impl(&self, key: &FullName) -> Option<&View> {
        let identity = self.relation_identity(key);
        if self.view_hidden(&identity) {
            return None;
        }
        self.views.get(&identity)
    }
}

impl SchemaCatalog {
    fn apply_view_extension_dependency(&mut self, id: ViewId, command: &AlterObjSubCommand) {
        match command {
            AlterObjSubCommand::DependsOnExtension(extension) => {
                self.register_dependency(
                    DependencyIdentity::Extension(*extension),
                    DependentView::registration(id, DependencyKind::Owned),
                );
            }
            AlterObjSubCommand::NoDependsOnExtension(extension) => {
                self.unregister_dependency(
                    &DependencyIdentity::Extension(*extension),
                    &DependencyIdentity::View(id),
                );
            }
            _ => (),
        }
    }

    fn view_hidden(&self, key: &FullName) -> bool {
        self.renamed_relations.contains(key)
            || self
                .objects
                .get(&key.to_string())
                .is_some_and(|kind| *kind != Kind::view() && *kind != Kind::materialized_view())
    }
}

impl SchemaFileContext {
    fn apply_view_column_rename(
        &mut self,
        id: ViewId,
        rename: &ColumnRename,
    ) -> Result<(), AnalysisError> {
        let updates = RenameUpdates::prepare_column(self, rename)?;
        let sequences = self.sequences_owned_by(rename.table());
        updates.commit(&mut self.inner.catalog);
        self.inner.catalog.rekey_dependency_target(
            &DependencyIdentity::ViewColumn(id, rename.requested().clone()),
            &DependencyIdentity::ViewColumn(id, rename.destination().clone()),
        );
        for mut sequence in sequences {
            if sequence.owning_column() == Some(rename.requested()) {
                sequence.rename_owning_column(rename.destination());
                self.store_owned_sequence_update(&sequence);
            }
        }
        Ok(())
    }

    fn permits_view_replacement(
        &mut self,
        name: &FullName,
        columns: &ResultColumnCollection,
    ) -> Result<bool, AnalysisError> {
        let Some(previous) = self.get_view_impl(name) else {
            return Ok(true);
        };
        if columns.can_replace_view_columns(previous.result_columns()) {
            return Ok(true);
        }
        self.report_analysis_problem(AnalysisProblem::creation(CreationProblem::named(
            name,
            "view replacement",
            &self.creation_span(),
        )))?;
        Ok(false)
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
                self = self.cancel_trigger(identity, source.source_span())?;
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
        if !alter_view.can_apply() {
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
        let previous_tablespace = view.resolved_tablespace();
        let previous_owner = view.owner().cloned();
        if !view.apply_alter(&mut self, alter_view)? {
            return Ok(self);
        }
        for command in alter_view.commands() {
            if let AlterObjSubCommand::RenameTo(destination) = command {
                self.relocate_view(&key, destination, &view)?;
                return Ok(self);
            }
            self.inner
                .catalog
                .apply_view_extension_dependency(id, command);
            if let Some(rename) = command.column_rename_change() {
                self.apply_view_column_rename(id, rename)?;
            }
        }
        self.inner.catalog.store_view(&key, &view)?;
        self.inner.catalog.sync_relation_tablespace(
            DependencyIdentity::View(id),
            previous_tablespace,
            view.resolved_tablespace(),
        );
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
        tablespace: TablespaceId,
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
                let mut view = View::from_create_table_as(create_table_as, &self);
                view.set_resolved_tablespace(tablespace);
                self.inner.catalog.store_view(&name, &view)?;
                self.inner
                    .catalog
                    .register_relation_tablespace(DependencyIdentity::View(view.id()), tablespace);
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
        let definition = if create_view.replace() && !is_new {
            if !self.permits_view_replacement(&name, create_view.result_columns())? {
                return Ok(self);
            }
            let previous = self.get_view_impl(&name).expect("existing view");
            View::replacement(create_view, previous, &self)
        } else {
            View::from_create_view(create_view, &self)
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

    fn apply_select_rule_to_view(mut self, rule: &CreateRule) -> Result<Self, AnalysisError> {
        let Some(id) = rule.view_target() else {
            return AnalysisError::raise_unexpected_none("SELECT rule owning view");
        };
        let Some((name, previous)) = self.get_view_by_id(id) else {
            return AnalysisError::raise_unexpected_none("SELECT rule owning view");
        };
        let name = name.clone();
        let (temporary, if_not_exists, materialized) = previous
            .rule_creation_flags()
            .expect("validated ordinary view");
        let query = rule.actions()[0]
            .select_statement()
            .expect("validated SELECT rule action");
        if !query.set_operations_valid()? {
            return Ok(self);
        }
        let name = self.creation_name(&name, temporary)?;
        let kind = if materialized {
            Kind::materialized_view()
        } else {
            Kind::view()
        };
        if !self.permits_relation_creation(&name, kind, if_not_exists, true)? {
            return Ok(self);
        }
        if !self.permits_view_replacement(&name, query.result_columns())? {
            return Ok(self);
        }
        let Some((_, previous)) = self.get_view_by_id(id) else {
            return AnalysisError::raise_unexpected_none("SELECT rule owning view");
        };
        let replacement = previous
            .replace_select_rule(rule)
            .expect("validated ordinary view and SELECT action");
        self.inner.catalog.store_view(&name, &replacement)?;
        Ok(self)
    }
}

#[cfg(test)]
mod test_view_provenance {
    use crate::{
        StringSpan,
        catalog_objects::View,
        context::{ParseContext, SchemaFileContext, ViewInfoRead},
        names::FullName,
        sem::{AnalysisError, QueryAccess, SourcePathWithSpan},
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };
    use std::path::Path;

    fn view(catalog: &impl ViewInfoRead) -> &View {
        let view = catalog
            .get_view_impl(&FullName::with_schema("public", "v"))
            .expect("view");
        assert!(!view.is_materialized());
        view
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
        assert!(std::ptr::eq(current_definition, view(&layer),));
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
        let child = schema_layer(Path::new("child.sql"), &base);
        let id = child.get_view_impl(&old).expect("inherited view").id();
        let rename = "ALTER VIEW public.v RENAME TO moved";
        let child = apply(child, rename, rename)?;
        let moved_view = child.get_view_impl(&moved).unwrap();
        assert!(!moved_view.is_materialized());
        let [change] = moved_view.alter_statements() else {
            panic!("expected exactly one rename");
        };
        assert_location(change.source_location(), "child.sql", 0, rename);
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
        use crate::test_helpers::{sqlite, sqlite_schema};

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
            .unwrap();
        assert!(!definition.is_materialized());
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
        catalog_objects::TablespaceId,
        context::{
            BaseParseContext, IndexInfoRead, ObjectInfoRead, ParseContext, SequenceInfoRead,
            TableInfoRead, TypeInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName},
        sem::{SemAst, TypeReference, ViewAlterRejection},
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[rstest::rstest]
    #[case::ordinary("VIEW")]
    #[case::materialized("MATERIALIZED VIEW")]
    fn bound_row_and_array_follow_view_relocation(#[case] kind: &str) -> testresult::TestResult {
        let parent = test_helpers::postgres(&format!(
            "CREATE SCHEMA reports;
             CREATE {kind} public.v AS SELECT 1 AS id;
             CREATE TABLE public.holder (item public.v, items public.v[]);"
        ))?
        .freeze();
        let original = test_helpers::name("v");
        let id = parent.type_id_impl(&original).unwrap();
        let array = parent
            .array_type_by_catalog_name(&test_helpers::name("_v"))
            .unwrap();
        let child = test_helpers::apply(
            test_helpers::child(&parent),
            &format!(
                "ALTER {kind} public.v RENAME TO renamed;
             ALTER {kind} public.renamed SET SCHEMA reports;
             CREATE {kind} public.v AS SELECT 2 AS other;
             SELECT (item).id FROM public.holder;"
            ),
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let moved = FullName::with_schema("reports", "renamed");
        assert_eq!(child.type_id_impl(&moved), Some(id));
        assert_ne!(child.type_id_impl(&original), Some(id));
        assert_eq!(child.type_name_impl(id), Some(&moved));
        assert_eq!(
            child.array_type_by_catalog_name(&FullName::with_schema("reports", "_renamed")),
            Some(array.clone())
        );
        assert_ne!(
            child.array_type_by_catalog_name(&test_helpers::name("_v")),
            Some(array.clone())
        );
        assert_eq!(
            parent.array_type_by_catalog_name(&test_helpers::name("_v")),
            Some(array)
        );
        let holder = child.get_table_impl(&test_helpers::name("holder")).unwrap();
        for (column, is_array) in [("item", false), ("items", true)] {
            let bound = holder.get_column_def(&ColumnName::from(column)).unwrap();
            assert_eq!(
                bound.get_type_cloned(),
                TypeReference::bind_catalog_name(&child, &moved, is_array)
            );
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::sequence(
        "CREATE VIEW public.v AS SELECT 1 AS id; CREATE SEQUENCE public.taken OWNED BY public.v.id",
        "ALTER VIEW public.v SET SCHEMA reports"
    )]
    #[case::index(
        "CREATE MATERIALIZED VIEW public.v AS SELECT 1 AS id; CREATE INDEX taken ON public.v (id)",
        "ALTER MATERIALIZED VIEW public.v SET SCHEMA reports"
    )]
    #[case::missing_column(
        "CREATE VIEW public.v AS SELECT 1 AS id",
        "ALTER VIEW public.v RENAME COLUMN absent TO renamed"
    )]
    fn suppressed_rejection_retains_binding(
        #[case] create: &str,
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let parent = test_helpers::postgres(&format!(
            "CREATE SCHEMA reports; CREATE TABLE reports.taken (id integer); {create};"
        ))?
        .freeze();
        let name = test_helpers::name("v");
        let id = parent.get_view_impl(&name).unwrap().id();
        let mut context = test_helpers::child(&parent);
        context.begin_parameter_type_analysis();
        let result = apply_ownership_sql(context, sql)?;
        let SemAst::AlterView(change) = result.ast() else {
            panic!("expected an analyzed view alteration")
        };
        assert_eq!(*change.view(), Some(id));
        assert!(!change.can_apply());
        let reason = change.rejection().unwrap();
        assert!(change.rejected_statement().is_some());
        if let Some(rename) = change.commands()[0].column_rename_change() {
            assert!(rename.source().is_none());
            assert!(!rename.can_apply());
            assert_eq!(rename.destination().as_str(), "renamed");
            assert_eq!(reason, &ViewAlterRejection::MissingColumn("absent".into()));
        } else {
            assert_eq!(
                reason,
                &ViewAlterRejection::Occupied(FullName::with_schema("reports", "taken"))
            );
        }
        let mut context = result.into_context();
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        assert!(context.problems().is_empty());
        let (key, view) = context.get_view_by_id(id).unwrap();
        assert_eq!(key, &name);
        assert!(view.has_column(&ColumnName::from("id")));
        assert!(view.alter_statements().is_empty());
        let query = apply_ownership_sql(context, "SELECT id FROM public.v")?;
        assert!(query.context().problems().is_empty());
        Ok(())
    }

    #[test]
    fn materialized_extension_dependency_controls_removal() -> testresult::TestResult {
        let context = test_helpers::postgres(
            "CREATE EXTENSION bundle;
             CREATE MATERIALIZED VIEW public.attached AS SELECT 1 AS id;
             CREATE MATERIALIZED VIEW public.detached AS SELECT 2 AS id;
             ALTER MATERIALIZED VIEW public.attached DEPENDS ON EXTENSION bundle;
             ALTER MATERIALIZED VIEW public.detached DEPENDS ON EXTENSION bundle;
             ALTER MATERIALIZED VIEW public.detached NO DEPENDS ON EXTENSION bundle;
             DROP EXTENSION bundle RESTRICT;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(
            context
                .get_view_impl(&test_helpers::name("attached"))
                .is_none()
        );
        assert!(
            context
                .get_view_impl(&test_helpers::name("detached"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn invalid_tablespace_retains_later_view_actions_without_publication() -> testresult::TestResult
    {
        use crate::sem::{AlterObjSubCommand, AnalysisProblem, SemAst};
        use ::sql_fun_core::analysis_problem::TablespaceProblem;

        let context = test_helpers::postgres("CREATE MATERIALIZED VIEW v AS SELECT 1 AS id")?;
        let (statement, context) = test_helpers::apply_ownership_sql(
            context,
            "ALTER MATERIALIZED VIEW v SET TABLESPACE absent, SET (fillfactor = 60)",
        )?
        .into_parts();
        let SemAst::AlterView(statement) = statement else {
            panic!("expected ALTER VIEW");
        };
        let [
            AlterObjSubCommand::SetTablespace(reference),
            AlterObjSubCommand::Storage(_),
        ] = statement.commands().as_slice()
        else {
            panic!("both ALTER VIEW actions must be retained");
        };
        assert_eq!(reference.name(), "absent");
        assert_eq!(reference.id(), None);
        assert!(!statement.can_apply());
        assert!(matches!(
            context.problems(),
            [AnalysisProblem::Tablespace(TablespaceProblem::Missing(name))] if name == "absent"
        ));
        let view = context.get_view_impl(&test_helpers::name("v")).unwrap();
        assert!(view.is_materialized());
        assert!(view.alter_statements().is_empty());
        Ok(())
    }

    #[test]
    fn rejected_view_changes_preserve_the_inherited_definition() -> testresult::TestResult {
        let base = test_helpers::postgres(
            "CREATE TABLE public.items (id integer);
             CREATE VIEW public.v AS SELECT id FROM public.items;
             ALTER VIEW public.v SET (security_invoker=true, check_option=local);",
        )?
        .freeze();
        let child = test_helpers::apply(
            test_helpers::child(&base),
            "ALTER VIEW public.v RENAME TO items;
             ALTER VIEW public.v RENAME COLUMN absent TO missing;
             ALTER VIEW public.v SET (security_invoker=false, unknown=true);
             ALTER VIEW IF EXISTS public.absent RENAME TO missing;",
        )?;
        assert_eq!(child.problems().len(), 3, "{:?}", child.problems());
        let view = child.get_view_impl(&test_helpers::name("v")).unwrap();
        let definition = view;
        assert_eq!(definition.alter_statements().len(), 1);
        assert_eq!(definition.options().unwrap().len(), 2);
        assert!(matches!(
            definition.check_option().unwrap(),
            crate::sem::ViewCheckOption::Local
        ));
        Ok(())
    }

    #[test]
    fn materialized_view_changes_follow_identity() -> testresult::TestResult {
        let mut context = test_helpers::serial_context();
        for statement in [
            "CREATE TABLESPACE archive LOCATION '/catalog-fixture'",
            "CREATE TABLESPACE cold LOCATION '/catalog-fixture'",
            "CREATE TABLESPACE final_space LOCATION '/catalog-fixture'",
            "CREATE MATERIALIZED VIEW public.summary AS SELECT 1 AS id",
            "ALTER MATERIALIZED VIEW public.summary RENAME TO report",
            "ALTER MATERIALIZED VIEW public.report RENAME id TO key",
            "ALTER MATERIALIZED VIEW public.report ALTER COLUMN key SET STATISTICS 25",
            "ALTER TABLE public.report SET (fillfactor = 70)",
            "ALTER MATERIALIZED VIEW public.report SET TABLESPACE archive",
            "ALTER MATERIALIZED VIEW ALL IN TABLESPACE archive SET TABLESPACE cold NOWAIT",
            "ALTER MATERIALIZED VIEW ALL IN TABLESPACE cold SET TABLESPACE final_space",
            "SELECT key FROM public.report",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{statement} {:?}",
                context.problems()
            );
        }
        let view = context
            .get_view_impl(&test_helpers::name("report"))
            .unwrap();
        assert!(view.is_materialized());
        assert_eq!(view.materialized_tablespace(), Some("final_space"));
        assert_eq!(view.alter_statements().len(), 7);
        let mut context = apply_ownership_sql(
            context,
            "CREATE MATERIALIZED VIEW public.default_placement AS SELECT 1 AS id",
        )?
        .into_context();
        context.begin_parameter_type_analysis();
        context = apply_ownership_sql(
            context,
            "ALTER MATERIALIZED VIEW ALL IN TABLESPACE final_space SET TABLESPACE invalid_move",
        )?
        .into_context();
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        assert!(context.problems().is_empty());
        let report = context
            .get_view_impl(&test_helpers::name("report"))
            .unwrap();
        assert_eq!(report.materialized_tablespace(), Some("final_space"));
        assert_eq!(report.alter_statements().len(), 7);
        Ok(())
    }

    #[test]
    fn renamed_view_preserves_ownership_and_defaults() -> testresult::TestResult {
        let mut context = test_helpers::serial_context();
        for statement in [
            "CREATE VIEW public.v AS SELECT 1 AS a",
            "CREATE SEQUENCE public.counter OWNED BY public.v.a",
            "ALTER VIEW public.v ALTER COLUMN a SET DEFAULT 4",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
        }
        let parent = context.freeze();
        let original = test_helpers::name("v");
        let id = parent.get_view_impl(&original).unwrap().id();
        let mut context = test_helpers::child(&parent);
        for statement in [
            "ALTER VIEW public.v RENAME TO renamed",
            "ALTER TABLE IF EXISTS public.renamed RENAME COLUMN a TO b",
            "ALTER VIEW public.renamed SET (security_barrier=true)",
            "ALTER VIEW public.renamed RESET (security_barrier)",
            "SELECT b FROM public.renamed",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
            assert!(
                context.problems().is_empty(),
                "{statement} {:?}",
                context.problems()
            );
        }
        assert!(context.get_view_impl(&original).is_none());
        let (name, view) = context.get_view_by_id(id).unwrap();
        assert_eq!(name, &test_helpers::name("renamed"));
        let definition = view;
        assert!(definition.options().unwrap().is_empty());
        assert_eq!(definition.alter_statements().len(), 5);
        let column = ColumnName::from("b");
        assert!(definition.column_default(&column).is_some());
        let counter = test_helpers::name("counter");
        let sequence = context.get_sequence_impl(&counter).unwrap();
        assert_eq!(sequence.owning_column(), Some(&column));
        let owner = DependencyIdentity::ViewColumn(id, column);
        let dependent = DependencyIdentity::Sequence(sequence.id());
        assert!(context.dependency_targets(&dependent).contains(&owner));
        assert!(
            context
                .registered_dependents(&owner)
                .iter()
                .any(|edge| edge.dependent() == &dependent)
        );
        let base = context.freeze();
        let moved = apply_ownership_sql(test_helpers::child(&base), "CREATE SCHEMA reports")?
            .into_context();
        let moved = apply_ownership_sql(moved, "ALTER VIEW public.renamed SET SCHEMA reports")?
            .into_context();
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let moved_sequence = FullName::with_schema("reports", "counter");
        assert!(moved.get_sequence_impl(&counter).is_none());
        assert!(moved.get_sequence_impl(&moved_sequence).is_some());
        let removed = apply_ownership_sql(moved, "DROP VIEW reports.renamed")?;
        assert!(
            removed
                .context()
                .get_sequence_impl(&moved_sequence)
                .is_none()
        );
        let context = test_helpers::child(&base);
        let dropped = apply_ownership_sql(context, "DROP VIEW public.renamed")?;
        assert!(dropped.context().get_sequence_impl(&counter).is_none());
        assert!(
            parent
                .get_view_impl(&original)
                .unwrap()
                .has_column(&ColumnName::from("a"))
        );
        Ok(())
    }

    #[test]
    fn view_drop_plans_owned_sequence_and_external_default() -> testresult::TestResult {
        let mut context = test_helpers::serial_context();
        for statement in [
            "CREATE VIEW public.root_view AS SELECT 1 AS id",
            "CREATE VIEW public.owner_view AS SELECT id AS output FROM public.root_view WHERE NULL::public.root_view IS NULL",
            "CREATE SEQUENCE public.counter OWNED BY public.owner_view.output",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
        }
        assert!(context.problems().is_empty());
        let base = context.freeze();
        let owner = test_helpers::name("owner_view");
        let counter = test_helpers::name("counter");
        let consumer = test_helpers::name("consumer");
        let column = ColumnName::from("id");
        let sequence_id =
            DependencyIdentity::Sequence(base.get_sequence_impl(&counter).unwrap().id());
        let owner_id = DependencyIdentity::ViewColumn(
            base.get_view_impl(&owner).unwrap().id(),
            ColumnName::from("output"),
        );

        let direct = apply_ownership_sql(
            test_helpers::child(&base),
            "DROP VIEW public.owner_view RESTRICT",
        )?;
        assert!(direct.ast().as_drop_view().unwrap().applicable());
        assert!(direct.context().get_sequence_impl(&counter).is_none());

        let parent = apply_ownership_sql(
            test_helpers::child(&base),
            "CREATE TABLE public.consumer (id bigint DEFAULT nextval('public.counter'))",
        )?
        .into_context()
        .freeze();
        let default_id = DependencyIdentity::ColumnDefault(
            parent.get_table_impl(&consumer).unwrap().id(),
            column.clone(),
        );
        let rejected = apply_ownership_sql(
            test_helpers::child(&parent),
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
                &[
                    DependencyIdentity::Schema("public".into()),
                    owner_id.clone()
                ]
            );
            assert_eq!(
                catalog.registered_dependents(&owner_id)[0].dependent(),
                &sequence_id
            );
            assert_eq!(
                test_helpers::sequence_targets(catalog.dependency_targets(&default_id)),
                std::slice::from_ref(&sequence_id)
            );
        }

        for sql in [
            "DROP VIEW public.owner_view CASCADE",
            "DROP VIEW public.root_view CASCADE",
        ] {
            let dropped = apply_ownership_sql(test_helpers::child(&parent), sql)?;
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
        let parent = test_helpers::schema(&[
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE VIEW public.v AS SELECT NULL::public.mood AS first, NULL::public.mood[] AS second",
            "CREATE VIEW public.consumer AS SELECT NULL::public.v[] AS payload",
        ])?
        .freeze();
        let result = apply_ownership_sql(
            test_helpers::child(&parent),
            "DROP TYPE public.mood CASCADE",
        )?;
        assert!(result.context().problems().is_empty());
        for name in ["v", "consumer"] {
            let name = test_helpers::name(name);
            assert!(result.context().get_view_impl(&name).is_none());
            assert!(parent.get_view_impl(&name).is_some());
        }
        Ok(())
    }

    #[test]
    fn view_drop_cascades_to_table_column_and_check() -> testresult::TestResult {
        let parent = test_helpers::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE TABLE public.t (payload public.v, x integer CHECK (payload IS NULL))",
        ])?
        .freeze();
        let result =
            apply_ownership_sql(test_helpers::child(&parent), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        assert!(
            result
                .context()
                .get_view_impl(&test_helpers::name("v"))
                .is_none()
        );
        let name = test_helpers::name("t");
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
        let parent = test_helpers::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS id",
            "CREATE VIEW public.consumer AS SELECT NULL::public.v AS payload FROM public.v",
        ])?
        .freeze();
        let result =
            apply_ownership_sql(test_helpers::child(&parent), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        for name in ["v", "consumer"] {
            let name = test_helpers::name(name);
            assert!(result.context().get_view_impl(&name).is_none());
            assert!(parent.get_view_impl(&name).is_some());
        }
        Ok(())
    }

    #[test]
    fn ordinary_view_cascade_removes_inherited_materialized_view_and_index()
    -> testresult::TestResult {
        let catalog = test_helpers::schema(&[
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE MATERIALIZED VIEW public.mv AS SELECT * FROM public.v WHERE NULL::public.v IS NULL",
            "CREATE INDEX mv_idx ON public.mv (n)",
        ])?
        .freeze();
        let view = test_helpers::name("v");
        let materialized = test_helpers::name("mv");
        let index = test_helpers::name("mv_idx");
        let view_id = DependencyIdentity::View(catalog.get_view_impl(&view).unwrap().id());
        let materialized_id =
            DependencyIdentity::View(catalog.get_view_impl(&materialized).unwrap().id());
        let index_id = DependencyIdentity::Index(catalog.get_index_impl(&index).unwrap().id());
        let index_column = DependencyIdentity::ViewColumn(
            catalog.get_view_impl(&materialized).unwrap().id(),
            ColumnName::from("n"),
        );
        let row_type = catalog.bind_type_dependency(&DependencyIdentity::named_type(
            TypeReference::concrete_type_ref(&view, false),
        ));
        assert!(
            catalog
                .dependency_targets(&materialized_id)
                .contains(&row_type)
        );
        assert_eq!(
            catalog.dependency_targets(&index_id),
            &[
                index_column.clone(),
                DependencyIdentity::Tablespace(TablespaceId::PG_DEFAULT),
            ]
        );

        let result =
            apply_ownership_sql(test_helpers::child(&catalog), "DROP VIEW public.v CASCADE")?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        let applied = result.into_context();
        assert!(applied.get_view_impl(&view).is_none());
        assert!(applied.get_view_impl(&materialized).is_none());
        assert!(applied.get_index_impl(&index).is_none());
        for name in [&view, &materialized, &index] {
            assert!(applied.object_kind(name).is_none());
        }
        for identity in [view_id, materialized_id, index_column, index_id] {
            assert!(applied.registered_dependents(&identity).is_empty());
            assert!(applied.dependency_targets(&identity).is_empty());
        }
        assert!(catalog.get_index_impl(&index).is_some());
        Ok(())
    }

    #[test]
    fn registered_removals_work_across_statement_kinds() -> testresult::TestResult {
        use crate::{ast::Dialect, context::TableInfoRead, test_helpers};

        let mut context = test_helpers::checks_context(Dialect::postgres());
        for ddl in [
            "CREATE TABLE parent (id integer CONSTRAINT parent_pk PRIMARY KEY)",
            "CREATE TABLE child (id integer, CONSTRAINT fk FOREIGN KEY (id) REFERENCES parent(id))",
            "CREATE VIEW public.v AS SELECT 1 AS n",
            "CREATE VIEW public.dependent AS SELECT n FROM public.v WHERE NULL::public.v IS NULL",
        ] {
            context = test_helpers::checks_apply(context, ddl)?.into_context();
            assert!(context.problems().is_empty());
        }
        let view = test_helpers::name("v");
        let dependent_view = test_helpers::name("dependent");
        let index = DependencyIdentity::Index(
            context
                .get_index_impl(&test_helpers::name("parent_pk"))
                .unwrap()
                .id(),
        );
        let view_id = DependencyIdentity::View(context.get_view_impl(&view).unwrap().id());
        let foreign_key_edge = context.registered_dependents(&index)[0].clone();
        let foreign_key_id = foreign_key_edge.dependent().clone();
        let row_type = context.bind_type_dependency(&DependencyIdentity::named_type(
            TypeReference::concrete_type_ref(&view, false),
        ));
        let view_edge = context
            .registered_dependents(&row_type)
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
                .get_table_impl(&test_helpers::name("parent"))
                .unwrap()
                .id(),
            "parent_pk".into(),
        );

        // Use the real registered removal actions with the other initiating statement.
        let frozen = context.freeze();
        let mut layer = test_helpers::child(&frozen);
        layer.register_dependency(parent_key, view_edge);
        let applied = test_helpers::checks_apply(
            layer,
            "ALTER TABLE parent DROP CONSTRAINT parent_pk CASCADE",
        )?
        .into_context();
        assert!(applied.problems().is_empty());
        assert!(applied.get_view_impl(&view).is_some());
        assert!(applied.get_view_impl(&dependent_view).is_none());
        assert!(
            applied
                .deleted_view(&dependent_view)
                .unwrap()
                .1
                .as_alter_table()
                .is_some()
        );

        let mut layer = test_helpers::child(&frozen);
        layer.register_dependency(view_id, foreign_key_edge);
        let applied =
            test_helpers::checks_apply(layer, "DROP VIEW public.v CASCADE")?.into_context();
        assert!(applied.problems().is_empty());
        let child = applied
            .get_table_impl(&test_helpers::name("child"))
            .unwrap();
        assert!(child.catalog_foreign_keys().next().is_none());
        assert!(
            applied
                .get_index_impl(&test_helpers::name("parent_pk"))
                .is_some()
        );
        assert!(applied.dependency_targets(&foreign_key_id).is_empty());
        Ok(())
    }

    #[test]
    fn inherited_index_ownership_follows_rename_and_atomic_drop() -> testresult::TestResult {
        let parent = test_helpers::schema(&[
            "CREATE MATERIALIZED VIEW public.mv AS SELECT 1::integer AS n",
            "CREATE INDEX mv_idx ON public.mv (n)",
            "ALTER MATERIALIZED VIEW public.mv CLUSTER ON mv_idx",
            "CREATE VIEW public.dependent AS SELECT n FROM public.mv WHERE NULL::public.mv IS NULL",
        ])?
        .freeze();
        let catalog = apply_ownership_sql(
            test_helpers::child(&parent),
            "ALTER INDEX public.mv_idx RENAME TO mv_key",
        )?
        .into_context()
        .freeze();
        let mv = test_helpers::name("mv");
        assert!(parent.get_view_impl(&mv).unwrap().is_materialized());
        assert!(catalog.get_view_impl(&mv).unwrap().is_materialized());
        assert_eq!(
            parent.get_view_impl(&mv).unwrap().clustered_on(),
            Some("mv_idx")
        );
        assert_eq!(
            catalog.get_view_impl(&mv).unwrap().clustered_on(),
            Some("mv_key")
        );
        let idx = test_helpers::name("mv_key");
        let old = test_helpers::name("mv_idx");
        let dependent = test_helpers::name("dependent");
        let identity = DependencyIdentity::ViewColumn(
            catalog.get_view_impl(&mv).unwrap().id(),
            ColumnName::from("n"),
        );
        let edges = catalog.registered_dependents(&identity);
        assert!(edges.iter().any(|edge| edge.dependent()
            == &DependencyIdentity::Index(parent.get_index_impl(&old).unwrap().id())));
        assert_eq!(
            catalog.get_index_impl(&idx).unwrap().id(),
            parent.get_index_impl(&old).unwrap().id()
        );
        let rejected = apply_ownership_sql(
            test_helpers::child(&catalog),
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
        let catalog = test_helpers::schema(&[
            "CREATE MATERIALIZED VIEW public.mv AS SELECT 1::integer AS n",
            "CREATE INDEX mv_idx ON public.mv (n)",
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE VIEW public.defaults AS SELECT true AS a, true AS b, true AS c",
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.mv IS NULL)",
            "ALTER VIEW public.defaults ALTER COLUMN b SET DEFAULT (NULL::public.mv IS NULL AND NULL::public.mood IS NULL)",
            "ALTER VIEW public.defaults ALTER COLUMN c SET DEFAULT (NULL::public.mood IS NULL)",
        ])?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let owner = test_helpers::name("defaults");
        let mv = test_helpers::name("mv");
        let mood = test_helpers::name("mood");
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
            test_helpers::child(&catalog),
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
            test_helpers::child(&catalog),
            "DROP MATERIALIZED VIEW public.mv CASCADE",
        )?;
        assert!(result.ast().as_drop_view().unwrap().applicable());
        let child = result.context();
        assert!(child.get_view_impl(&mv).is_none());
        assert!(
            child
                .get_index_impl(&test_helpers::name("mv_idx"))
                .is_none()
        );
        assert_eq!(child.get_view_impl(&owner).unwrap().id(), id);
        assert!(!child.get_view_impl(&owner).unwrap().is_materialized());
        assert!(!catalog.get_view_impl(&owner).unwrap().is_materialized());
        let columns = child.get_view_impl(&owner).unwrap().column_defaults();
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
                .get_index_impl(&test_helpers::name("mv_idx"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn view_default_cascade_clears_registered_sequence_and_type_edges() -> testresult::TestResult {
        let catalog = test_helpers::apply(
            test_helpers::oid_alias_catalog(),
            r#"
                CREATE TYPE public.mood AS ENUM ('ok');
                CREATE SEQUENCE public.counter;
                CREATE VIEW public.defaults AS SELECT true AS a;
                ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT
                    (NULL::public.mood IS NULL) AND ('public.counter'::regclass IS NOT NULL);
            "#,
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let owner = test_helpers::name("defaults");
        let sequence = test_helpers::name("counter");
        let id = catalog.get_view_impl(&owner).unwrap().id();
        let default = DependencyIdentity::ViewColumnDefault(id, "a".into());
        let sequence_id =
            DependencyIdentity::Sequence(catalog.get_sequence_impl(&sequence).unwrap().id());
        let mood_id = DependencyIdentity::Type(TypeReference::bound(
            catalog.type_id_impl(&test_helpers::name("mood")).unwrap(),
            false,
        ));
        let edges = catalog.direct_dependents(&sequence_id);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].dependent(), &default);
        assert!(catalog.direct_dependencies(&default).contains(&edges[0]));
        let parent = catalog.freeze();
        let rejected = test_helpers::apply(
            test_helpers::child(&parent),
            "DROP SEQUENCE public.counter RESTRICT",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert_eq!(rejected.problems()[0].code(), "drop_sequence_dependency");
        assert_eq!(rejected.direct_dependents(&sequence_id), edges);
        assert!(rejected.direct_dependencies(&default).contains(&edges[0]));

        let child = test_helpers::apply(
            test_helpers::child(&parent),
            "DROP SEQUENCE public.counter CASCADE",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_sequence_impl(&sequence).is_none());
        assert!(!child.get_view_impl(&owner).unwrap().is_materialized());
        assert!(
            child
                .get_view_impl(&owner)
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
        assert_eq!(parent.direct_dependents(&sequence_id), edges);
        assert!(parent.direct_dependencies(&default).contains(&edges[0]));
        Ok(())
    }

    #[test]
    fn view_default_registration_follows_definition_changes() -> testresult::TestResult {
        let catalog = test_helpers::schema(&[
            "CREATE TYPE public.mood AS ENUM ('ok')",
            "CREATE TYPE public.tone AS ENUM ('ok')",
            "CREATE VIEW public.defaults AS SELECT true AS a",
            "ALTER VIEW public.defaults ALTER COLUMN a SET DEFAULT (NULL::public.mood IS NULL)",
        ])?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let name = test_helpers::name("defaults");
        let id = catalog.get_view_impl(&name).unwrap().id();
        let dependent = DependencyIdentity::ViewColumnDefault(id, "a".into());
        let target = |name| {
            DependencyIdentity::Type(TypeReference::bound(
                catalog.type_id_impl(&test_helpers::name(name)).unwrap(),
                false,
            ))
        };
        let mood = target("mood");
        let tone = target("tone");
        let catalog = catalog.freeze();

        let child = apply_ownership_sql(
            test_helpers::child(&catalog),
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
            let child = apply_ownership_sql(test_helpers::child(&replaced), sql)?.into_context();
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

#[cfg(feature = "sqlite")]
#[cfg(test)]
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
        test_helpers::{TestParseContext, child, create_cache_context, sqlite, sqlite_schema},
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
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer, source_span},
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
            "CREATE VIEW public.leaf AS SELECT * FROM public.base WHERE NULL::public.base IS NULL",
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
                let (_, cause) = child.deleted_view(&name).unwrap();
                let ViewDropCause::View(cause) = cause else {
                    panic!("expected DROP VIEW provenance");
                };
                assert_eq!(cause.source().as_ref().unwrap().source_path(), path);
            } else {
                assert!(child.deleted_view(&name).is_none());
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
        assert!(recreated.deleted_view(&name).is_none());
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
        test_helpers::{apply_ownership_sql, ownership_context},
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
        assert!(
            !result
                .context()
                .get_view_impl(&name)
                .unwrap()
                .is_materialized()
        );
        assert_eq!(
            result
                .context()
                .get_view_impl(&name)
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
        ast::Dialect, context::ViewInfoRead, names::FullName, sem::PgBuiltInType, test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[test]
    fn rejected_set_queries_preserve_catalog_and_allow_following_statements()
    -> testresult::TestResult {
        let context = test_helpers::set_operations_context(Dialect::postgres());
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
