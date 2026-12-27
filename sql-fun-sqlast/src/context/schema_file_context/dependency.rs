use crate::{
    ast::{Dialect, ObjectKind},
    catalog_objects::{Index, Rule, Table, Type},
    context::{
        AccessMethodInfoRead, BaseParseContext, ConflictInfoRead, ExtensionInfoRead, IndexInfoRead,
        OperatorFamilyInfoRead, OwnershipInfoRead, ParseContext, SchemaFileContext, TableInfoRead,
        TypeId, TypeInfoRead, ViewInfoRead,
        dependency::{
            CatalogDependent, DependencyEdge, DependencyIdentity, DependencyKind,
            DependencyRegistration, DependencyRemovalSource, DependencyTargets,
            OperatorFamilySortIdentity,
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
        trigger_info::DependentTrigger,
        type_info::composite_member_base,
    },
    names::{ColumnName, ConstraintName, FullName, OperatorName},
    sem::{
        AccessMethodKind, AlterTable, AnalysisError, CascadeTarget, ColumnCollection,
        ColumnConstraint, ColumnDrop, ColumnReferenceKind, Constraint, ConstraintTarget,
        CreateCompositeType, CreateTableAs, DropDependency, DropDependencyKind, DropFunction,
        DropOperator, ExtensionMembershipChange, ForeignKeyColumnConstraint, ForeignTableId,
        IndexId, OperatorFamilyKey, OperatorIdentity, OwnershipIdentity, OwnershipIdentityLegacy,
        RuleEvent, RuleIdentity, SemanticVisitor, SequenceId, SourcePathWithSpan, TableExpression,
        TableId, TextSearchConfigurationId, TypeReference, ViewId,
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Debug)]
struct GeneratedTableType(TableId, TypeId);

impl CatalogDependent for GeneratedTableType {
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        source.removes_table(self.0)
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return context.inner.catalog.remove_named_type(self.1, source);
        }
        todo!(
            "remove generated type through its owning table when the owner must also be removed (#1506)"
        )
    }
}

#[derive(Debug)]
struct GeneratedViewType(ViewId);

impl CatalogDependent for GeneratedViewType {
    fn supports_removal(&self, source: DependencyRemovalSource<'_>) -> bool {
        source.removes_view(self.0)
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if ViewInfoRead::get_view_by_id(context, self.0).is_none() || source.removes_view(self.0) {
            return Ok(());
        }
        todo!(
            "remove generated type through its owning view when the owner must also be removed (#1197)"
        )
    }
}

#[derive(Debug)]
struct GeneratedNamedArray(TypeId);

impl CatalogDependent for GeneratedNamedArray {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.inner.catalog.generated_arrays.remove(self.0);
        Ok(())
    }
}

#[derive(Debug)]
struct CompositeTypeRelation(TypeId);

impl CatalogDependent for CompositeTypeRelation {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let catalog = &mut context.inner.catalog;
        let Some((name, definition)) = catalog
            .type_declaration_impl(self.0)
            .filter(|(_, ty)| ty.is_composite_type())
        else {
            return AnalysisError::raise_unexpected_input("composite type relation missing");
        };
        let name = name.clone();
        let columns = definition.get_composite_type_columns();
        for (column, _) in columns.named_types() {
            catalog.clear_dependencies(&DependencyIdentity::Column(name.clone(), column.clone()));
        }
        catalog.renamed_relations.insert(name);
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentNamedType(TypeId);

impl DependentNamedType {
    pub(super) fn registration(id: TypeId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Type(TypeReference::bound(id, false)),
            kind,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for DependentNamedType {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.inner.catalog.remove_named_type(self.0, source)
    }
}

impl SchemaFileContext {
    pub(crate) fn remove_extension(&mut self, name: &str, source: Option<&SourcePathWithSpan>) {
        self.inner.catalog.extensions.remove(name, source);
    }

    pub(crate) fn register_extension_requirements(&mut self, name: &str, requires: &[String]) {
        let action = DependencyRegistration::extension_removal(name, DependencyKind::Normal);
        self.inner
            .catalog
            .clear_dependency_sources_matching(action.dependent(), |kind| {
                kind == DependencyKind::Normal
            });
        let schema = self.extension_schema(name).map(str::to_owned);
        self.inner
            .catalog
            .register_installation_schema(name, schema.as_deref());
        for requirement in requires {
            self.register_dependency(
                DependencyIdentity::Extension(requirement.clone()),
                action.clone(),
            );
        }
    }

    pub(super) fn update_extension_dependencies(&mut self, change: &ExtensionMembershipChange) {
        let Some(member) = change.member().filter(|_| change.applicable()) else {
            return;
        };
        let Some(action) = self.member_dependency(member) else {
            return;
        };
        let owner = DependencyIdentity::Extension(change.extension().to_owned());
        let dependent = action.dependent().clone();
        if change.is_add() {
            self.register_dependency(owner, action);
            self.register_dependency(
                dependent,
                DependencyRegistration::extension_removal(
                    change.extension(),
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
                    .is_some_and(|routine| routine.depends_on_extension(change.extension()))
            {
                self.register_dependency(owner, DependentRoutine::automatic_dependency(member));
            }
        }
    }
}

pub(super) struct DependencyRegistrationVisitor<'a> {
    catalog: &'a SchemaCatalog,
    targets: DependencyTargets,
}

impl ColumnReferenceKind {
    const fn is_dependency_reference(self) -> bool {
        !matches!(self, Self::WholeRowField | Self::DefaultInsert)
    }
}

impl SemanticVisitor for DependencyRegistrationVisitor<'_> {
    fn bound_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if kind.is_dependency_reference() {
            self.schema_table_column(id, column)?;
        }
        Ok(())
    }

    fn bound_view_column(
        &mut self,
        id: ViewId,
        column: &ColumnName,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if kind.is_dependency_reference() {
            self.schema_view_column(id, column)?;
        }
        Ok(())
    }

    fn schema_table(&mut self, id: TableId) -> Result<(), AnalysisError> {
        self.targets.insert(DependencyIdentity::Table(id));
        Ok(())
    }

    fn schema_foreign_column(
        &mut self,
        id: ForeignTableId,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::foreign_column(id, column));
        self.schema_foreign_table(id)
    }
    fn schema_foreign_table(&mut self, id: ForeignTableId) -> Result<(), AnalysisError> {
        self.targets.insert(DependencyIdentity::ForeignTable(id));
        Ok(())
    }
    fn schema_view(&mut self, id: ViewId) -> Result<(), AnalysisError> {
        self.targets.insert(DependencyIdentity::View(id));
        Ok(())
    }

    fn schema_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::TableColumn(id, column.clone()));
        Ok(())
    }

    fn schema_view_column(&mut self, id: ViewId, column: &ColumnName) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::ViewColumn(id, column.clone()));
        Ok(())
    }

    fn composite_member(&mut self, base: &TypeReference, member: &str) {
        if !base.is_dynamic()
            && let Some(target) = self
                .catalog
                .composite_attribute_dependency(base, &ColumnName::from(member))
        {
            self.targets.insert(target);
        }
    }

    fn schema_routine(&mut self, identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::Routine(identity.clone().into()));
        Ok(())
    }

    fn routine_call(&mut self, identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
        self.schema_routine(identity)
    }

    fn schema_text_search_configuration(
        &mut self,
        id: TextSearchConfigurationId,
    ) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::TextSearchConfiguration(id));
        Ok(())
    }

    fn schema_index(&mut self, id: IndexId) -> Result<(), AnalysisError> {
        self.targets.insert(DependencyIdentity::Index(id));
        Ok(())
    }

    fn schema_sequence(&mut self, id: SequenceId) -> Result<(), AnalysisError> {
        self.targets.insert(DependencyIdentity::Sequence(id));
        Ok(())
    }

    fn schema_collation(&mut self, name: &FullName) {
        self.targets.insert(DependencyIdentity::collation(name));
    }

    fn operator_overload(&mut self, operator: &OperatorIdentity) {
        self.targets.insert(DependencyIdentity::operator(operator));
    }

    fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
        if !reference.is_dynamic()
            && let Some(target) = self.catalog.catalog_type_dependency(reference)
        {
            self.targets.insert(target);
        }
        Ok(())
    }
}

impl SchemaCatalog {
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
        let (name, definition) = self.type_declaration_impl(bound.id())?;
        match (definition.as_table_ref(), definition.as_composite()) {
            (Some(id), _) => Some(DependencyIdentity::TableColumn(*id, member.clone())),
            (_, Some(composite)) if composite.get_member(member.as_str()).is_some() => {
                Some(match self.get_view_impl(name) {
                    Some(view) => DependencyIdentity::ViewColumn(view.id(), member.clone()),
                    None => DependencyIdentity::Column(name.clone(), member.clone()),
                })
            }
            _ => None,
        }
    }

    pub(super) fn semantic_dependency_targets(
        &self,
        visit: impl FnOnce(&mut DependencyRegistrationVisitor<'_>) -> Result<(), AnalysisError>,
    ) -> Result<DependencyTargets, AnalysisError> {
        let mut visitor = DependencyRegistrationVisitor {
            catalog: self,
            targets: DependencyTargets::default(),
        };
        visit(&mut visitor)?;
        visitor.targets.remove_redundant_relations();
        Ok(visitor.targets)
    }

    pub(super) fn refresh_semantic_dependencies(
        &mut self,
        registration: DependencyRegistration,
        visit: impl FnOnce(&mut DependencyRegistrationVisitor<'_>) -> Result<(), AnalysisError>,
    ) -> Result<(), AnalysisError> {
        let targets = self.semantic_dependency_targets(visit)?.into_vec();
        self.clear_dependency_sources(registration.dependent());
        for target in targets {
            self.register_dependency(target, registration.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_routine_reference_registration {
    use crate::{
        catalog_objects::Function,
        context::{
            BaseParseContext, OwnershipInfoRead, ParseContext, RuleInfoRead, ViewInfoRead,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{
            CreateFunction, FunctionOverloadCollection, FunctionParam, OverloadVariant,
            PgBuiltInType, RuleIdentity, TypeReference,
        },
        test_helpers,
    };

    #[test]
    fn sampling_handler_tracks_stored_query_replacement_and_removal() -> testresult::TestResult {
        use crate::{
            context::ViewInfoWrite,
            sem::{CreateTableAs, CreateView, SemAst},
            test_helpers::{handler, sampling_context as context, sampling_query as query},
        };

        let mut metadata = context();
        let first = query(
            "SELECT id FROM sampled TABLESAMPLE custom_sample(1, 'x')",
            &mut metadata,
        )?;
        let second = query(
            "SELECT id FROM sampled TABLESAMPLE bernoulli(1)",
            &mut metadata,
        )?;
        let plain = query("SELECT id FROM sampled", &mut metadata)?;
        assert!(metadata.reported_problems().is_empty());

        let name = FullName::with_schema("public", "custom_sample");
        let custom = DependencyIdentity::Routine(handler(&name).into());
        let bernoulli = DependencyIdentity::Routine(
            handler(&FullName::with_schema("pg_catalog", "bernoulli")).into(),
        );
        let view = FullName::with_schema("public", "v");
        let snapshot = FullName::with_schema("public", "snapshot");
        let mut catalog = test_helpers::postgres("CREATE TABLE public.sampled(id integer);
             CREATE FUNCTION public.custom_sample(x integer, y text) RETURNS integer LANGUAGE sql AS 'SELECT x';")?
            .apply_create_view(&CreateView::new(&view, &first, &[], &None, false))?
            .apply_create_table_as(&CreateTableAs::new(
                &snapshot,
                &SemAst::select(&first),
                true,
            ))?;
        let sibling = catalog.routine_definitions(&name).pop().unwrap();
        let sibling = DependencyIdentity::Routine(sibling.ownership_identity(&name).into());
        assert!(catalog.direct_dependents(&sibling).is_empty());
        let owner = DependencyIdentity::View(catalog.get_view_impl(&view).unwrap().id());
        let materialized = DependencyIdentity::View(catalog.get_view_impl(&snapshot).unwrap().id());
        let edges = catalog.direct_dependents(&custom);
        assert_eq!(edges.len(), 2);
        for dependent in [&owner, &materialized] {
            let edge = edges
                .iter()
                .find(|edge| edge.dependent() == dependent)
                .unwrap();
            assert_eq!(edge.kind(), DependencyKind::Normal);
            assert!(catalog.direct_dependencies(dependent).contains(edge));
        }
        catalog = catalog.apply_create_view(
            &CreateView::new(&view, &second, &[], &None, false).with_replace(true),
        )?;
        let remaining = catalog.direct_dependents(&custom);
        assert!(
            !catalog
                .direct_dependencies(&owner)
                .iter()
                .any(|edge| edge.target() == &custom)
        );
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].dependent(), &materialized);
        let updated = catalog.direct_dependents(&bernoulli);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].dependent(), &owner);
        assert!(catalog.direct_dependencies(&owner).contains(&updated[0]));
        catalog = catalog.apply_create_view(
            &CreateView::new(&view, &plain, &[], &None, false).with_replace(true),
        )?;
        assert!(catalog.direct_dependents(&bernoulli).is_empty());
        assert!(!catalog.direct_dependencies(&owner).contains(&updated[0]));
        catalog = test_helpers::apply(catalog, "DROP MATERIALIZED VIEW public.snapshot;")?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        assert!(catalog.direct_dependents(&custom).is_empty());
        assert!(catalog.direct_dependencies(&materialized).is_empty());
        Ok(())
    }
    #[test]
    fn view_default_keeps_builtin_and_schema_routine_edges() -> testresult::TestResult {
        let int4 = PgBuiltInType::int4();
        let abs = FullName::with_schema("pg_catalog", "abs");
        let arg = FunctionParam::new_input_param(&None, &Some(int4.clone()), &None);
        let overload = OverloadVariant::new(&Some(int4), &vec![arg], true, false);
        let mut builtin = Function::from_definition(CreateFunction::new(
            &abs,
            &FunctionOverloadCollection::new(&[overload]),
            &None,
        ));
        builtin.set_builtin_properties(false, false);
        let builtin_target = DependencyIdentity::Routine(builtin.ownership_identity(&abs).into());

        let mut catalog = test_helpers::postgres(
            "CREATE FUNCTION public.probe(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
             CREATE FUNCTION public.probe(x text) RETURNS integer LANGUAGE sql AS 'SELECT 0';
             CREATE VIEW public.v AS SELECT 1::integer AS n;",
        )?;
        catalog.inner.catalog.functions.insert(&abs, &builtin);
        let catalog = test_helpers::apply(
            catalog,
            "ALTER VIEW public.v ALTER COLUMN n SET DEFAULT pg_catalog.abs(public.probe(1::integer));",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());

        let view = FullName::with_schema("public", "v");
        let id = catalog.get_view_impl(&view).unwrap().id();
        let default = DependencyIdentity::ViewColumnDefault(id, "n".into());
        let probe = FullName::with_schema("public", "probe");
        let [selected, sibling]: [Function; 2] =
            catalog.routine_definitions(&probe).try_into().unwrap();
        let selected = DependencyIdentity::Routine(selected.ownership_identity(&probe).into());
        let sibling = DependencyIdentity::Routine(sibling.ownership_identity(&probe).into());

        for target in [&builtin_target, &selected] {
            let edges = catalog.direct_dependents(target);
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].dependent(), &default);
            assert_eq!(edges[0].kind(), DependencyKind::Normal);
            assert!(catalog.direct_dependencies(&default).contains(&edges[0]));
        }
        assert!(catalog.direct_dependents(&sibling).is_empty());

        let parent = catalog.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER VIEW public.v ALTER COLUMN n SET DEFAULT public.probe(NULL::text);",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        for target in [&builtin_target, &selected] {
            assert!(child.direct_dependents(target).is_empty());
            assert!(!child.dependency_targets(&default).contains(target));
            assert_eq!(parent.direct_dependents(target)[0].dependent(), &default);
            assert!(parent.dependency_targets(&default).contains(target));
        }
        assert_eq!(child.direct_dependents(&sibling)[0].dependent(), &default);
        assert!(child.dependency_targets(&default).contains(&sibling));

        let removed =
            test_helpers::apply(child, "ALTER VIEW public.v ALTER COLUMN n DROP DEFAULT;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.direct_dependents(&sibling).is_empty());
        assert!(removed.direct_dependencies(&default).is_empty());
        Ok(())
    }

    #[test]
    fn rule_refresh_keeps_selected_declaration_after_search_path_changes() -> testresult::TestResult
    {
        let name = FullName::with_schema("public", "identity");
        let anyelement = Some(TypeReference::from_master_type_name("anyelement"));
        let arg = FunctionParam::new_input_param(&None, &anyelement, &None);
        let overload = OverloadVariant::new(&anyelement, &vec![arg], true, false);
        let routine = Function::from_definition(CreateFunction::new(
            &name,
            &FunctionOverloadCollection::new(&[overload]),
            &None,
        ));
        let target = DependencyIdentity::Routine(routine.ownership_identity(&name).into());

        let mut catalog = test_helpers::postgres(
            "CREATE SCHEMA alternate;
             CREATE FUNCTION alternate.identity(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
             CREATE FUNCTION public.rows_fn(x integer) RETURNS SETOF integer LANGUAGE sql AS 'SELECT x';
             CREATE TABLE public.source (n integer);",
        )?;
        catalog.inner.catalog.functions.insert(&name, &routine);
        let catalog = test_helpers::apply(
            catalog,
            "CREATE RULE capture AS ON INSERT TO public.source
               DO ALSO SELECT identity(NEW.n), identity(NEW.n)
                   FROM ROWS FROM (public.rows_fn(NEW.n));",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());

        let identity =
            RuleIdentity::new(&FullName::with_schema("public", "source"), "capture").bind(&catalog);
        let rule = catalog.rule(&identity).unwrap().clone();
        let dependent = DependencyIdentity::Rule(identity.clone().into());
        let edges = catalog.direct_dependents(&target);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].dependent(), &dependent);
        assert_eq!(edges[0].kind(), DependencyKind::Normal);
        assert!(catalog.direct_dependencies(&dependent).contains(&edges[0]));
        let rows = FullName::with_schema("public", "rows_fn");
        let rows = DependencyIdentity::Routine(
            catalog.routine_definitions(&rows)[0]
                .ownership_identity(&rows)
                .into(),
        );
        let rows_edges = catalog.direct_dependents(&rows);
        assert_eq!(rows_edges.len(), 1);
        assert_eq!(rows_edges[0].dependent(), &dependent);
        assert!(
            catalog
                .direct_dependencies(&dependent)
                .contains(&rows_edges[0])
        );

        let mut catalog = catalog;
        catalog.set_search_path(&[SchemaName::from("alternate"), SchemaName::from("public")]);
        let alternate = FullName::with_schema("alternate", "identity");
        assert_eq!(
            catalog.resolve_function_name_with_search_path(&FullName::from_local_name("identity")),
            alternate,
        );
        catalog
            .inner
            .catalog
            .register_rule_dependencies(&identity, &rule)?;
        assert_eq!(catalog.direct_dependents(&target), edges);
        assert!(catalog.direct_dependencies(&dependent).contains(&edges[0]));
        let alternate = DependencyIdentity::Routine(
            catalog.routine_definitions(&alternate)[0]
                .ownership_identity(&alternate)
                .into(),
        );
        assert!(catalog.direct_dependents(&alternate).is_empty());

        let rejected = test_helpers::apply(
            catalog,
            "CREATE OR REPLACE RULE capture AS ON SELECT TO public.source DO ALSO SELECT 1;",
        )?;
        assert!(!rejected.problems().is_empty());
        assert_eq!(rejected.direct_dependents(&target), edges);
        assert!(rejected.direct_dependencies(&dependent).contains(&edges[0]));
        Ok(())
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
        if let Some(owner) = dependent.rule_or_trigger_owner(self) {
            self.register_dependency(owner, DependencyRegistration::new(dependent, kind, action));
        }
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
                Arc::new(DependentNamedType(id)),
            ),
        );
    }

    pub(super) fn register_domain_collation(&mut self, name: &FullName, collation: &FullName) {
        let id = self.type_id_impl(name).expect("registered domain");
        self.register_dependency(
            DependencyIdentity::collation(collation),
            DependencyRegistration::new(
                DependencyIdentity::Type(TypeReference::bound(id, false)),
                DependencyKind::Normal,
                Arc::new(DependentNamedType(id)),
            ),
        );
    }

    pub(super) fn sync_table_column_collations(
        &mut self,
        previous: Vec<(ColumnName, FullName)>,
        table: &Table,
    ) {
        let id = table.id();
        for (column, collation) in previous {
            self.unregister_dependency(
                &DependencyIdentity::collation(&collation),
                &DependencyIdentity::TableColumn(id, column),
            );
        }
        for (column, name) in table.declared_columns().explicit_postgres_collations() {
            self.register_column_reference(
                DependencyIdentity::collation(name),
                &DependencyIdentity::TableColumn(id, column.clone()),
            );
        }
    }

    pub(super) fn register_composite_collations(
        &mut self,
        name: &FullName,
        definition: &CreateCompositeType,
    ) {
        for (field, collation) in definition.explicit_collations() {
            self.register_column_reference(
                DependencyIdentity::collation(collation),
                &DependencyIdentity::Column(name.clone(), ColumnName::from(field)),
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
            DependencyIdentity::Column(name, column) => {
                Arc::new(CompositeAttribute::new(name.clone(), column.clone()))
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

    pub(super) fn rename_declared_type_dependencies(
        &mut self,
        old: &FullName,
        new: &FullName,
        definition: &Type,
    ) {
        let identities = Self::declared_type_identity_moves(old, new, definition);
        let edges = self.collect_type_rename_edges(&identities);
        self.move_type_rename_edges(&identities, edges);
    }

    fn declared_type_identity_moves(
        old: &FullName,
        new: &FullName,
        definition: &Type,
    ) -> Vec<(DependencyIdentity, DependencyIdentity)> {
        let mut identities = Vec::new();
        if definition.is_composite_type() {
            identities.push((
                DependencyIdentity::Relation(old.clone()),
                DependencyIdentity::Relation(new.clone()),
            ));
            for column in definition.get_composite_type_columns().names() {
                identities.push((
                    DependencyIdentity::Column(old.clone(), column.clone()),
                    DependencyIdentity::Column(new.clone(), column),
                ));
            }
        }
        identities
    }

    fn collect_type_rename_edges(
        &self,
        identities: &[(DependencyIdentity, DependencyIdentity)],
    ) -> Vec<(DependencyIdentity, DependencyRegistration)> {
        let mut edges = Vec::new();
        for (original, _) in identities {
            for edge in self.registered_dependents(original) {
                edges.push((original.clone(), edge.clone()));
            }
            for target in self.dependency_targets(original) {
                if !identities.iter().any(|(identity, _)| identity == target) {
                    edges.extend(
                        self.registered_dependents(target)
                            .iter()
                            .filter(|edge| edge.dependent() == original)
                            .map(|edge| (target.clone(), edge.clone())),
                    );
                }
            }
        }
        edges
    }

    fn move_type_rename_edges(
        &mut self,
        identities: &[(DependencyIdentity, DependencyIdentity)],
        edges: Vec<(DependencyIdentity, DependencyRegistration)>,
    ) {
        for (target, edge) in &edges {
            self.unregister_dependency(target, edge.dependent());
        }
        let moved = |identity: &DependencyIdentity| {
            identities
                .iter()
                .find(|(old, _)| old == identity)
                .map_or_else(|| identity.clone(), |(_, new)| new.clone())
        };
        for (target, edge) in edges {
            let target = moved(&target);
            let dependent = moved(edge.dependent());
            // Attribute removal actions capture their owning relation.
            if edge.kind() == DependencyKind::Normal
                && matches!(
                    target,
                    DependencyIdentity::Type(_) | DependencyIdentity::Collation(_)
                )
                && matches!(dependent, DependencyIdentity::Column(_, _))
                && &dependent != edge.dependent()
            {
                self.register_column_reference(target, &dependent);
            } else {
                self.register_dependency(target, edge.with_dependent(dependent));
            }
        }
    }

    pub(super) fn clear_relation_types(
        &mut self,
        name: &FullName,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(id) = self.type_id_impl(name) else {
            return Ok(());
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
        self.drop_type_entry(name, source)
    }

    pub(super) fn register_column_types(&mut self, name: &FullName, columns: &ColumnCollection) {
        for (attribute, reference) in columns.named_types() {
            let dependent = DependencyIdentity::Column(name.clone(), attribute.clone());
            if let Some(target) = self.catalog_type_dependency(reference) {
                self.register_column_reference(target, &dependent);
            }
        }
    }

    pub(super) fn prepare_table_expressions(&self, table: &mut Table) -> Result<(), AnalysisError> {
        for expression in table.expressions_mut() {
            expression.prepare(|bound| {
                self.semantic_dependency_targets(|visitor| bound.visit(visitor))
            })?;
        }
        Ok(())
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
        if table_expressions(stored).is_empty() {
            return Ok(());
        }
        let mut table = stored.clone();
        self.prepare_table_expressions(&mut table)?;
        self.publish_expression_edges(table_expression_edges(&table));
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
        let current = table_expression_edges(table);
        // Declaration owners (TableColumn, Table, foreign keys) keep their own
        // registrations even when they reference the same object.
        for edge in table_expression_edges(previous) {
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
        for (dependent, _) in table_expressions(table) {
            self.clear_dependencies(&dependent);
        }
        for (name, _) in table.catalog_foreign_keys() {
            self.clear_dependencies(&DependencyIdentity::Constraint(id, name.into()));
        }
        for constraint in table
            .catalog_inline_foreign_keys()
            .filter_map(ForeignKeyIdentity::inline)
        {
            self.clear_dependencies(&constraint.dependency(id));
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
                Arc::new(GeneratedNamedArray(id)),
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
        let action = Arc::new(GeneratedViewType(id));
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
                Arc::new(GeneratedTableType(id, row_id)),
            ),
        );
        self.register_dependency(
            row,
            DependencyRegistration::new(
                array,
                DependencyKind::Internal,
                Arc::new(GeneratedNamedArray(row_id)),
            ),
        );
    }

    pub(super) fn register_composite_owner(&mut self, name: &FullName) {
        self.register_dependency(
            DependencyIdentity::Type(TypeReference::concrete_type_ref(name, false)),
            DependencyRegistration::new(
                DependencyIdentity::Relation(name.clone()),
                DependencyKind::Internal,
                Arc::new(CompositeTypeRelation(
                    self.type_id_impl(name).expect("registered composite type"),
                )),
            ),
        );
    }
}

pub(crate) fn table_dependency_targets(
    catalog: &(impl BaseParseContext + ?Sized),
    table: &Table,
) -> Vec<DependencyIdentity> {
    let id = table.id();
    let columns = table
        .column_names()
        .into_iter()
        .map(|column| DependencyIdentity::TableColumn(id, column));
    let keys = table
        .catalog_foreign_keys()
        .map(|(name, _)| DependencyIdentity::Constraint(id, name.into()));
    let inline = table
        .catalog_inline_foreign_keys()
        .filter_map(ForeignKeyIdentity::inline)
        .map(|key| key.dependency(id));
    let declarations = std::iter::once(DependencyIdentity::Table(id))
        .chain(columns)
        .chain(keys)
        .chain(inline);
    let expressions = table_expressions(table)
        .into_iter()
        .map(|(_, expression)| expression.targets());
    let declarations = declarations.map(|owner| catalog.dependency_targets(&owner));
    DependencyTargets::union(expressions.chain(declarations)).into_vec()
}

fn table_expression_edges(table: &Table) -> Vec<DependencyEdge> {
    let mut edges = Vec::new();
    for (owner, expression) in table_expressions(table) {
        for target in expression.targets() {
            // Retain bound row references for inspection. Table DDL already
            // handles their removal separately from external dependencies.
            if !matches!(
                target,
                DependencyIdentity::Table(_)
                    | DependencyIdentity::View(_)
                    | DependencyIdentity::TableColumn(..)
                    | DependencyIdentity::ViewColumn(..)
                    | DependencyIdentity::Column(..)
            ) {
                edges.push(DependencyEdge::normal(&owner, target));
            }
        }
    }
    edges
}

fn table_expressions(table: &Table) -> Vec<(DependencyIdentity, &TableExpression)> {
    let id = table.id();
    let mut expressions: Vec<_> = table
        .table_check_expressions()
        .map(|(name, expression)| (DependencyIdentity::Constraint(id, name.into()), expression))
        .collect();
    expressions.extend(
        table
            .partition_expressions()
            .map(|expr| (DependencyIdentity::Table(id), expr)),
    );
    for (name, column) in table.declared_columns().named_columns() {
        if let Some(default) = column.retained_default() {
            expressions.push((DependencyIdentity::ColumnDefault(id, name.clone()), default));
        }
        if let Some(generated) = column.generated_constraint() {
            expressions.push((
                DependencyIdentity::GeneratedColumn(id, name.clone()),
                generated.retained_expression(),
            ));
        }
        let mut unnamed = 0;
        for check in column
            .constraints()
            .iter()
            .filter_map(|item| item.as_check())
        {
            let dependent = if let Some(name) = check.name() {
                DependencyIdentity::Constraint(id, name.into())
            } else {
                let identity = DependencyIdentity::InlineCheck(id, name.clone(), unnamed);
                unnamed += 1;
                identity
            };
            if check.can_apply() {
                expressions.push((dependent, check.retained_expression()));
            }
        }
    }
    expressions
}

// Integration coverage for DDL publication, bound identities and layered graph queries.
#[cfg(test)]
mod type_dependency_tests {
    use std::sync::Arc;

    use crate::{
        context::{
            BaseParseContext, ParseContext, RuleInfoRead, TableInfoRead, ViewInfoRead,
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
            &DependencyIdentity::Column(FullName::with_schema("public", "c"), "X".into()),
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

    #[test]
    fn stored_ordering_and_membership_edges_follow_view_lifetime() -> testresult::TestResult {
        use crate::{
            names::{OperatorName, SchemaName},
            sem::OperatorIdentity,
            test_helpers::heavy,
        };
        let mut context = test_helpers::schema_creation_child(heavy::selected_root()?);
        context.set_search_path(&[SchemaName::from("public"), SchemaName::from("pg_catalog")]);
        let parent = test_helpers::apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             CREATE OPERATOR public.<# (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4lt);
             CREATE OPERATOR public.<# (LEFTARG=bigint, RIGHTARG=bigint, FUNCTION=pg_catalog.int8lt);
             CREATE OPERATOR public.= (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4eq);
             CREATE OPERATOR CLASS public.local_int FOR TYPE integer USING btree AS
               OPERATOR 1 public.<# (integer,integer),
               OPERATOR 3 pg_catalog.= (integer,integer),
               FUNCTION 1 pg_catalog.btint4cmp(integer,integer);
             CREATE TABLE items (id int);
             CREATE VIEW v AS SELECT id, id IN (1,2) AS found FROM items
               ORDER BY id USING OPERATOR(public.<#);")?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let view = DependencyIdentity::view(
            parent
                .get_view_impl(&FullName::with_schema("public", "v"))
                .unwrap()
                .id(),
        );
        let target = |schema, name, ty: TypeReference| {
            let name = OperatorName::from_parts(Some(schema), name);
            DependencyIdentity::operator(
                &OperatorIdentity::resolve_binary(&name, &ty, &ty, &parent)
                    .unwrap()
                    .0,
            )
        };
        let integer = PgBuiltInType::int4().bind_if_known(&parent);
        let ordering = target("public", "<#", integer.clone());
        let membership = target("public", "=", integer.clone());
        let builtin = target("pg_catalog", "=", integer);
        let other = target("public", "<#", PgBuiltInType::int8().bind_if_known(&parent));
        assert_edge(&parent, &view, &ordering, DependencyKind::Normal);
        assert_edge(&parent, &view, &membership, DependencyKind::Normal);
        for unused in [&builtin, &other] {
            assert!(
                !parent
                    .direct_dependencies(&view)
                    .iter()
                    .any(|edge| edge.target() == unused)
            );
            assert!(
                !parent
                    .direct_dependents(unused)
                    .iter()
                    .any(|edge| edge.dependent() == &view)
            );
        }
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.freeze()),
            "CREATE OR REPLACE VIEW v AS SELECT id, true AS found FROM items ORDER BY 1 USING OPERATOR(public.<#);",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_edge(&child, &view, &ordering, DependencyKind::Normal);
        assert!(
            !child
                .direct_dependencies(&view)
                .iter()
                .any(|edge| edge.target() == &membership)
        );
        assert!(child.direct_dependents(&membership).is_empty());
        let dropped = test_helpers::apply(child, "DROP VIEW v;")?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        assert!(dropped.direct_dependencies(&view).is_empty());
        assert!(
            !dropped
                .direct_dependents(&ordering)
                .iter()
                .any(|edge| edge.dependent() == &view)
        );
        Ok(())
    }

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
                &OperatorIdentity::resolve(name, left, right, &parent)
                    .expect("fixture operator overload")
                    .0,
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
        let builtin = DependencyIdentity::operator(&builtin);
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
        let class = DependencyIdentity::OperatorClass(
            FullName::with_schema("public", "mood_ops"),
            "btree".to_owned(),
        );
        let target = named_type("mood", true);
        assert_edge(&parent, &class, &target, DependencyKind::Normal);
        let storage_class = DependencyIdentity::OperatorClass(
            FullName::with_schema("public", "storage_ops"),
            "gist".to_owned(),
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
        let rule = Arc::new(source.rules().identities()[0].clone());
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
            restricted
                .get_table_impl(&owner_name)
                .unwrap()
                .rules()
                .identities(),
            &[rule.as_ref().clone()]
        );

        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TRIGGER audit ON public.t; DROP TYPE public.mood CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        let table = cascaded.get_table_impl(&owner_name).unwrap();
        assert!(table.rules().identities().is_empty());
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
        let new_rule =
            DependencyIdentity::Rule(Arc::new(new_owner.rules().identities()[0].clone()));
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
    #[case::table_restrict("DROP TABLE public.t RESTRICT")]
    #[case::table_cascade("DROP TABLE public.t CASCADE")]
    #[case::explicit("DROP TRIGGER audit ON public.t")]
    #[case::type_cascade("DROP TYPE public.mood CASCADE")]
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
        if let Some(table) = child.get_table_impl(&table_name) {
            assert!(table.triggers().names().is_empty());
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

    #[test]
    fn routine_edge_removes_trigger_from_surviving_view() -> testresult::TestResult {
        use crate::{
            ast::ObjectKind,
            context::TriggerInfoRead,
            sem::{OwnershipIdentity, TriggerIdentity, ViewInsertSupport},
            test_helpers::heavy,
        };

        let view_name = FullName::with_schema("public", "v");
        let function_name = FullName::with_schema("public", "audit");
        let routine = DependencyIdentity::Routine(
            OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &function_name, &[]).into(),
        );
        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
             CREATE VIEW public.v AS SELECT 1 AS x;
             CREATE TRIGGER audit INSTEAD OF INSERT ON public.v FOR EACH ROW
                 EXECUTE FUNCTION public.audit();",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let identity = TriggerIdentity::postgres(&view_name, &function_name).bind(&parent);
        let trigger = DependencyIdentity::Trigger(identity.clone().into());
        let owner = DependencyIdentity::View(parent.get_view_impl(&view_name).unwrap().id());
        let parent = parent.freeze();
        assert_edge(&parent, &trigger, &routine, DependencyKind::Normal);
        assert_edge(&parent, &trigger, &owner, DependencyKind::Owned);

        let mut child = test_helpers::schema_creation_child(parent.clone());
        assert!(
            ViewInsertSupport::analyze(&mut child, &view_name)?
                .unwrap()
                .is_writable()
        );
        let actions = parent.registered_dependents(&routine);
        assert_eq!(actions.len(), 1);
        child.apply_dependency_removals(actions, DependencyRemovalSource::from_type_drop(None))?;
        assert!(child.trigger(&identity).is_none());
        assert!(
            child
                .get_view_impl(&view_name)
                .unwrap()
                .triggers()
                .unwrap()
                .names()
                .is_empty()
        );
        assert!(
            !ViewInsertSupport::analyze(&mut child, &view_name)?
                .unwrap()
                .is_writable()
        );
        assert!(child.direct_dependencies(&trigger).is_empty());
        assert!(child.direct_dependents(&routine).is_empty());
        assert!(parent.trigger(&identity).is_some());
        Ok(())
    }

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

    #[test]
    fn type_cascade_removes_view_and_its_rules_reached_through_multiple_edges()
    -> testresult::TestResult {
        use crate::test_helpers::heavy;

        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            r#"CREATE TYPE public.mood AS ENUM ('ok');
             CREATE VIEW public.v AS SELECT NULL::public.mood AS value;
             CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO public.v
                 DO INSTEAD SELECT NULL::public.mood AS value;
             CREATE RULE audit AS ON UPDATE TO public.v DO ALSO SELECT NULL::public.mood;"#,
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let view_name = FullName::with_schema("public", "v");
        let view = parent.get_view_impl(&view_name).unwrap();
        let owner = DependencyIdentity::View(view.id());
        let rules = view.rules().unwrap().identities().to_vec();
        assert_eq!(rules.len(), 2);
        let target = named_type("mood", false);
        for rule in &rules {
            let dependent = DependencyIdentity::Rule(Arc::new(rule.clone()));
            if rule.name().name().as_str() == "_RETURN" {
                assert_edge(&parent, &dependent, &owner, DependencyKind::Internal);
                assert_eq!(parent.direct_dependencies(&dependent).len(), 1);
            } else {
                assert_edge(&parent, &dependent, &owner, DependencyKind::Owned);
                assert_edge(&parent, &dependent, &target, DependencyKind::Normal);
            }
        }

        let parent = parent.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP TYPE public.mood CASCADE;",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.get_view_impl(&view_name).is_none());
        for rule in rules {
            assert!(child.rule(&rule).is_none());
            assert!(parent.rule(&rule).is_some());
            assert!(
                child
                    .direct_dependencies(&DependencyIdentity::Rule(Arc::new(rule)))
                    .is_empty()
            );
        }
        Ok(())
    }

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
            std::sync::Arc::new(GeneratedTableType(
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
        let relation = DependencyIdentity::Relation(name.clone());
        let scheduled = [DependencyRegistration::new(
            relation.clone(),
            DependencyKind::Internal,
            std::sync::Arc::new(CompositeAttribute::new(name.clone(), "value".into())),
        )];
        let source = DependencyRemovalSource::from_alter_table(
            statement.alter_table_statement().expect("ALTER TABLE"),
        )
        .with_dependents(&scheduled);
        let column = DependencyIdentity::Column(name, "value".into());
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

#[derive(Debug)]
pub(crate) struct DependentOperator(Arc<OperatorIdentity>);

impl DependentOperator {
    pub(crate) fn drop_registration(identity: &OperatorIdentity) -> DependencyRegistration {
        let identity = Arc::new(identity.clone());
        DependencyRegistration::new(
            DependencyIdentity::Operator(identity.clone()),
            DependencyKind::Normal,
            Arc::new(Self::new(identity)),
        )
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let [left, Some(right)] = member.arguments()? else {
            return None;
        };
        let name = member.name();
        let identity = Arc::new(OperatorIdentity::from_signature(
            OperatorName::from_parts(
                name.schema().map(|schema| schema.as_str()),
                name.name().as_str(),
            ),
            left.clone(),
            right.clone(),
        ));
        Some(DependencyRegistration::new(
            DependencyIdentity::operator(&identity),
            DependencyKind::ExtensionMember,
            Arc::new(Self(identity)),
        ))
    }

    pub(super) const fn new(identity: Arc<OperatorIdentity>) -> Self {
        Self(identity)
    }
}

impl CatalogDependent for DependentOperator {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        // Planned views and classes have already been removed. Replay any
        // remaining family registrations for operators added directly to a family.
        for action in DropOperator::direct_dependent_removals(context, &self.0) {
            if matches!(action.target(), CascadeTarget::OperatorFamily(..)) {
                action.remove(context)?;
            }
        }
        context.remove_operator(&self.0, source.source_span())
    }
}

#[derive(Debug)]
pub(super) struct DependentSchema(String);

impl DependencyRegistration {
    pub(crate) fn schema_removal(name: &str, kind: DependencyKind) -> Self {
        Self::new(
            DependencyIdentity::Schema(name.to_owned()),
            kind,
            Arc::new(DependentSchema(name.to_owned())),
        )
    }
}

impl CatalogDependent for DependentSchema {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member =
            OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name(&self.0));
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        let key = FullName::from_local_name(&self.0)
            .to_sql(Dialect::postgres())
            .map_err(|error| AnalysisError::unexpected_input_error(&error.to_string()))?;
        context.inner.catalog.schema_comments.insert(&key, None);
        context.inner.catalog.schemas.insert(&self.0, None);
        Ok(())
    }
}

#[cfg(test)]
mod test_schema_removal {
    use crate::{
        context::{
            BaseParseContext, ExtensionInfoRead, OwnershipInfoRead, ParseContext,
            SchemaFileContext, TableInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::FullName,
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[rstest::rstest]
    fn drop_schema_resets_metadata(
        #[values(false, true)] inherited: bool,
    ) -> testresult::TestResult {
        let original = postgres(
            r#"CREATE SCHEMA "a.b" AUTHORIZATION alice;
            GRANT USAGE ON SCHEMA "a.b" TO bob;
            COMMENT ON SCHEMA "a.b" IS 'old';"#,
        )?;
        assert_eq!(original.schema_comment("a.b"), Some("old"));
        let definition = original.schema_definition("a.b").unwrap();
        assert!(definition.owner().is_some());
        assert_eq!(definition.privilege_declarations().len(), 1);
        let layer = if inherited {
            child(original.freeze())
        } else {
            original
        };
        let removed = apply(layer, r#"DROP SCHEMA "a.b""#)?;
        assert!(removed.schema_definition("a.b").is_none());
        let fresh = apply(removed, r#"CREATE SCHEMA "a.b""#)?;
        let definition = fresh.schema_definition("a.b").unwrap();
        assert!(definition.owner().is_none());
        assert!(definition.privilege_declarations().is_empty());
        let frozen = fresh.freeze();
        assert_eq!(frozen.schema_comment("a.b"), None);
        let fresh = child(frozen);
        let updated = apply(fresh, r#"COMMENT ON SCHEMA "a.b" IS 'new'"#)?;
        assert_eq!(updated.freeze().schema_comment("a.b"), Some("new"));
        Ok(())
    }

    fn schema_contents(
        attach_first: bool,
    ) -> Result<SchemaFileContext, Box<dyn std::error::Error>> {
        use crate::test_helpers::{heavy, schema_postgres};
        let mut catalog = schema_postgres("CREATE EXTENSION bundle;
            CREATE SCHEMA app;
            CREATE FOREIGN DATA WRAPPER wrapper;
            CREATE SERVER srv FOREIGN DATA WRAPPER wrapper;
            CREATE FOREIGN TABLE public.remote_data (id integer) SERVER srv;
            CREATE FUNCTION public.lex(internal, internal, internal, internal) RETURNS internal AS 'dsimple_lexize' LANGUAGE internal;
            CREATE FUNCTION public.start_token(internal, int4) RETURNS internal AS 'prsd_start' LANGUAGE internal;
            CREATE FUNCTION public.next_token(internal, internal, internal) RETURNS internal AS 'prsd_nexttoken' LANGUAGE internal;
            CREATE FUNCTION public.end_token(internal) RETURNS void AS 'prsd_end' LANGUAGE internal;
            CREATE FUNCTION public.token_types(internal) RETURNS internal AS 'prsd_lextype' LANGUAGE internal;
            CREATE TEXT SEARCH TEMPLATE public.simple (LEXIZE = public.lex);", child(heavy::selected_root()?))?;
        if attach_first {
            catalog = apply(catalog, "ALTER EXTENSION bundle ADD SCHEMA app")?;
        }
        schema_postgres("CREATE FOREIGN TABLE app.remote_data (id integer) SERVER srv;
            CREATE TEXT SEARCH TEMPLATE app.simple (LEXIZE = public.lex);
            CREATE TEXT SEARCH DICTIONARY app.words (TEMPLATE = app.simple);
            CREATE TEXT SEARCH PARSER app.tokens (START = public.start_token, GETTOKEN = public.next_token,
                END = public.end_token, LEXTYPES = public.token_types);
            CREATE TEXT SEARCH CONFIGURATION app.config (PARSER = app.tokens);", catalog)
    }

    #[rstest::rstest]
    #[case::before(false)]
    // Commit 68e08eb3179eeb416229791f663b9952dd7208e8 removed the timed-out after case.
    fn schema_contents_have_one_removal_per_identity(
        #[case] attach_first: bool,
    ) -> testresult::TestResult {
        use crate::{
            context::{
                ForeignTableInfoRead, TextSearchConfigurationInfoRead,
                TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead,
                dependency::DependencyDropAnalysis,
            },
            test_helpers::graph,
        };

        let mut catalog = schema_contents(attach_first)?;
        let name = |local| FullName::with_schema("app", local);
        let table = name("remote_data");
        let template = name("simple");
        let dictionary = name("words");
        let parser = name("tokens");
        let config = name("config");
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let identities = [
            DependencyIdentity::ForeignTable(catalog.foreign_table(&table).unwrap().id()),
            DependencyIdentity::TextSearchTemplate(template.clone()),
            DependencyIdentity::TextSearchDictionary(
                catalog.text_search_dictionary(&dictionary).unwrap().id(),
            ),
            DependencyIdentity::TextSearchParser(parser.clone()),
            DependencyIdentity::TextSearchConfiguration(
                catalog.text_search_configuration(&config).unwrap().id(),
            ),
        ];
        let schema = DependencyIdentity::Schema("app".into());
        for identity in &identities {
            assert!(catalog.dependency_targets(identity).contains(&schema));
        }
        if !attach_first {
            catalog = apply(catalog, "ALTER EXTENSION bundle ADD SCHEMA app")?;
        }
        // Each object is reachable both through the schema and directly from the extension.
        let parent = apply(
            catalog,
            "ALTER EXTENSION bundle ADD FOREIGN TABLE app.remote_data;
            ALTER EXTENSION bundle ADD TEXT SEARCH TEMPLATE app.simple;
            ALTER EXTENSION bundle ADD TEXT SEARCH DICTIONARY app.words;
            ALTER EXTENSION bundle ADD TEXT SEARCH PARSER app.tokens;
            ALTER EXTENSION bundle ADD TEXT SEARCH CONFIGURATION app.config;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let before = graph(&parent, &identities);
        let layer = child(parent.clone());
        let owner = DependencyIdentity::Extension("bundle".into());
        let plan = DependencyDropAnalysis::default()
            .resolve(&layer, owner.clone(), true)?
            .unwrap();
        for identity in &identities {
            assert!(layer.dependency_targets(identity).contains(&owner));
            assert_eq!(
                plan.iter()
                    .filter(|edge| edge.dependent() == identity)
                    .count(),
                1
            );
        }
        let removed = apply(layer, "DROP EXTENSION bundle CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        for identity in &identities {
            assert!(removed.dependency_targets(identity).is_empty());
            assert!(removed.registered_dependents(identity).is_empty());
        }
        assert!(removed.foreign_table(&table).is_none());
        assert!(removed.text_search_template(&template).is_none());
        assert!(removed.text_search_dictionary(&dictionary).is_none());
        assert!(removed.text_search_parser(&parser).is_none());
        assert!(removed.text_search_configuration(&config).is_none());
        assert!(
            removed
                .foreign_table(&FullName::with_schema("public", "remote_data"))
                .is_some()
        );
        assert!(
            removed
                .text_search_template(&FullName::with_schema("public", "simple"))
                .is_some()
        );
        assert_eq!(graph(&parent, &identities), before);
        assert!(parent.foreign_table(&table).is_some());
        assert!(parent.text_search_template(&template).is_some());
        assert!(parent.text_search_dictionary(&dictionary).is_some());
        assert!(parent.text_search_parser(&parser).is_some());
        assert!(parent.text_search_configuration(&config).is_some());
        Ok(())
    }

    #[test]
    fn pinned_schema_rejects_the_entire_removal() -> testresult::TestResult {
        use crate::{
            ast::ObjectKind,
            sem::OwnershipIdentity,
            test_helpers::{graph, heavy},
        };
        let installed = apply(
            child(heavy::selected_root()?),
            "CREATE EXTENSION mixed;
            CREATE SCHEMA peer;
            ALTER EXTENSION mixed ADD SCHEMA peer;
            ALTER EXTENSION mixed ADD SCHEMA pg_catalog;",
        )?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();
        assert!(!parent.schema_is_system_required("information_schema"));
        let nodes = [
            DependencyIdentity::Extension("mixed".into()),
            DependencyIdentity::Schema("peer".into()),
            DependencyIdentity::Schema("pg_catalog".into()),
        ];
        for sql in [
            "DROP EXTENSION mixed RESTRICT",
            "DROP EXTENSION mixed CASCADE",
        ] {
            let rejected = apply(child(parent.clone()), sql)?;
            assert_eq!(rejected.problems().len(), 1);
            assert!(rejected.extension_exists("mixed"));
            for name in ["peer", "pg_catalog"] {
                let member =
                    OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name(name));
                assert!(rejected.schema_definition(name).is_some());
                assert_eq!(rejected.extension_membership(&member), Some("mixed"));
            }
            assert_eq!(graph(&rejected, &nodes), graph(&parent, &nodes));
        }
        let populated = apply(child(parent), "CREATE TABLE pg_catalog.probe (id integer)")?;
        let id = populated
            .get_table_impl(&FullName::with_schema("pg_catalog", "probe"))
            .unwrap()
            .id();
        let table = DependencyIdentity::Table(id);
        assert!(populated.dependency_targets(&table).contains(&nodes[2]));
        assert!(
            populated
                .registered_dependents(&nodes[2])
                .iter()
                .any(|edge| edge.dependent() == &table)
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::installation("CREATE EXTENSION guest WITH SCHEMA app")]
    #[case::ownership(
        "CREATE EXTENSION guest WITH SCHEMA public;
        CREATE TABLE app.guest_table (id integer);
        ALTER EXTENSION guest ADD TABLE app.guest_table"
    )]
    fn cascade_reaches_another_extension(#[case] guest: &str) -> testresult::TestResult {
        let owner = postgres(
            "CREATE EXTENSION host WITH SCHEMA public;
            CREATE SCHEMA app;
            ALTER EXTENSION host ADD SCHEMA app",
        )?;
        let installed = apply(owner, guest)?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();
        let rejected = apply(child(parent.clone()), "DROP EXTENSION host RESTRICT")?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert!(rejected.extension_exists("guest"));
        assert!(rejected.extension_exists("host"));
        assert!(rejected.schema_definition("app").is_some());
        let removed = apply(child(parent), "DROP EXTENSION host CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("guest"));
        assert!(!removed.extension_exists("host"));
        assert!(removed.schema_definition("app").is_none());
        Ok(())
    }

    #[test]
    fn schema_removal_preserves_frozen_parent_and_detachment() -> testresult::TestResult {
        let installed = postgres(
            "CREATE EXTENSION bundle;
            CREATE SCHEMA app;
            CREATE TABLE app.before_join (id integer);
            ALTER EXTENSION bundle ADD SCHEMA app;
            CREATE TABLE app.after_join (id integer);
            CREATE VIEW public.consumer AS SELECT id FROM app.before_join;
            CREATE TABLE public.survivor (id integer);",
        )?;
        assert!(
            installed.problems().is_empty(),
            "{:?}",
            installed.problems()
        );
        let parent = installed.freeze();
        let schema = DependencyIdentity::Schema("app".into());
        let before = FullName::with_schema("app", "before_join");
        let table = DependencyIdentity::Table(parent.get_table_impl(&before).unwrap().id());
        let restricted = apply(child(parent.clone()), "DROP EXTENSION bundle")?;
        assert_eq!(restricted.problems()[0].code(), "drop_extension_dependency");
        assert!(restricted.dependency_targets(&table).contains(&schema));
        let detached = apply(
            child(parent.clone()),
            "ALTER EXTENSION bundle DROP SCHEMA app; DROP EXTENSION bundle",
        )?;
        assert!(detached.problems().is_empty());
        assert!(detached.dependency_targets(&table).contains(&schema));
        assert!(detached.get_table_impl(&before).is_some());
        let removed = apply(child(parent.clone()), "DROP EXTENSION bundle CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(!removed.extension_exists("bundle"));
        assert!(removed.schema_definition("app").is_none());
        assert!(removed.registered_dependents(&schema).is_empty());
        assert!(removed.dependency_targets(&table).is_empty());
        let fresh = apply(removed, "CREATE SCHEMA app")?;
        assert!(fresh.schema_definition("app").is_some());
        assert!(fresh.get_table_impl(&before).is_none());
        assert!(
            fresh
                .get_table_impl(&FullName::with_schema("app", "after_join"))
                .is_none()
        );
        assert!(
            fresh
                .get_view_impl(&FullName::with_schema("public", "consumer"))
                .is_none()
        );
        assert!(
            fresh
                .get_table_impl(&FullName::with_schema("public", "survivor"))
                .is_some()
        );
        assert!(parent.get_table_impl(&before).is_some());
        assert!(parent.extension_exists("bundle"));
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentCollation(FullName);

impl DependentCollation {
    pub(super) fn drop_named(
        name: &FullName,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        Self(name.clone()).remove(context, source)?;
        context.clear_dependencies(&DependencyIdentity::collation(name));
        Ok(())
    }
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::collation(name),
            kind,
            Arc::new(Self(name.clone())),
        )
    }
}

impl CatalogDependent for DependentCollation {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &self.0);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .collations
            .remove(&self.0, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_collation_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ConflictInfoRead, ExtensionInfoRead, IndexInfoRead, ParseContext,
            TableInfoRead, TypeInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName, SchemaName},
        sem::OwnershipIdentity,
        test_helpers,
        test_helpers::collation_removal_context,
    };

    #[test]
    fn extension_script_collation_is_protected_and_cascades_to_columns() -> testresult::TestResult {
        let mut script = collation_removal_context();
        script.enter_extension_script("locale_probe", Some("public"));
        let installed = test_helpers::apply(
            script,
            "CREATE COLLATION public.script_locale (locale='C');
             CREATE COLLATION IF NOT EXISTS public.locale_probe (locale='C');",
        )?
        .freeze();
        let name = FullName::with_schema("public", "script_locale");
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &name);
        let project = test_helpers::apply(
            test_helpers::schema_creation_child(installed),
            "CREATE TABLE public.items (keep integer, payload text COLLATE public.script_locale);
             DROP COLLATION public.script_locale CASCADE;",
        )?;
        assert_eq!(project.problems().len(), 1, "{:?}", project.problems());
        assert_eq!(project.problems()[0].code(), "collation_drop_blocked");
        assert_eq!(project.extension_membership(&member), Some("locale_probe"));
        assert_eq!(
            project.dependency_targets(&DependencyIdentity::Extension("locale_probe".into())),
            [
                DependencyIdentity::Schema("public".into()),
                DependencyIdentity::collation(&name)
            ]
        );
        let removed = test_helpers::apply(project, "DROP EXTENSION locale_probe CASCADE;")?;
        assert_eq!(removed.problems().len(), 1);
        assert!(removed.collation_definition(&name).is_none());
        assert!(
            removed
                .collation_definition(&FullName::with_schema("public", "locale_probe"))
                .is_some()
        );
        assert_eq!(
            removed
                .get_table_impl(&FullName::with_schema("public", "items"))
                .unwrap()
                .column_names(),
            [ColumnName::from("keep")]
        );
        Ok(())
    }

    // Exercise membership, dependency planning and removal across frozen layers.
    #[test]
    fn extension_drop_applies_bound_collation_dependencies() -> testresult::TestResult {
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE EXTENSION locale_probe;
             CREATE TABLE public.items (keep text DEFAULT ('a' COLLATE locale_probe), payload text COLLATE locale_probe);
             CREATE TYPE public.data AS (keep integer, payload text COLLATE locale_probe);
             CREATE INDEX items_payload ON public.items (payload);
             CREATE DOMAIN public.payload_domain AS text COLLATE locale_probe;
             CREATE VIEW public.payload_view AS SELECT 'value' COLLATE locale_probe AS value;
             ALTER EXTENSION locale_probe ADD COLLATION locale_probe;",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "locale_probe");
        let other = FullName::with_schema("other", "locale_probe");
        let table = FullName::with_schema("public", "items");
        let index = FullName::with_schema("public", "items_payload");
        let domain = FullName::with_schema("public", "payload_domain");
        let view = FullName::with_schema("public", "payload_view");
        let composite = FullName::with_schema("public", "data");
        let member = OwnershipIdentity::named(ObjectKind::COLLATION, &name);
        let collation = DependencyIdentity::collation(&name);
        let extension = DependencyIdentity::Extension("locale_probe".into());
        let table_id = parent.get_table_impl(&table).unwrap().id();
        let payload = DependencyIdentity::TableColumn(table_id, "payload".into());
        let default = DependencyIdentity::ColumnDefault(table_id, "keep".into());
        assert_eq!(
            parent.dependency_targets(&extension),
            std::slice::from_ref(&collation)
        );
        assert_eq!(
            parent.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );

        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP EXTENSION locale_probe RESTRICT;",
        )?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert_eq!(rejected.extension_membership(&member), Some("locale_probe"));
        assert!(rejected.collation_definition(&name).is_some());
        assert!(rejected.get_index_impl(&index).is_some());
        assert_eq!(
            rejected.dependency_targets(&extension),
            parent.dependency_targets(&extension)
        );
        assert_eq!(
            rejected.dependency_targets(&payload),
            parent.dependency_targets(&payload)
        );

        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER EXTENSION locale_probe DROP COLLATION public.locale_probe;
             DROP EXTENSION locale_probe RESTRICT;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(detached.extension_membership(&member), None);
        assert!(detached.collation_definition(&name).is_some());
        assert!(detached.get_index_impl(&index).is_some());
        assert!(detached.get_type_impl(&domain).is_some());
        assert!(detached.get_view_impl(&view).is_some());
        assert!(detached.dependency_targets(&extension).is_empty());
        assert!(detached.dependency_targets(&collation).is_empty());
        assert_eq!(
            detached.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );
        assert!(
            detached
                .registered_dependents(&collation)
                .iter()
                .all(|edge| edge.dependent() != &extension)
        );

        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_search_path(&[SchemaName::from("public"), SchemaName::from("other")]);
        let removed = test_helpers::apply(child, "DROP EXTENSION locale_probe CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert_eq!(removed.extension_membership(&member), None);
        assert!(removed.collation_definition(&name).is_none());
        assert_eq!(
            removed
                .lookup_collation(&FullName::from_local_name("locale_probe"))
                .resolved_name(),
            Some(&other),
        );
        assert!(removed.registered_dependents(&collation).is_empty());
        assert_eq!(
            removed.get_table_impl(&table).unwrap().column_names(),
            [ColumnName::from("keep")]
        );
        for identity in [&extension, &collation, &payload, &default] {
            assert!(removed.dependency_targets(identity).is_empty());
            assert!(removed.registered_dependents(identity).is_empty());
        }
        assert!(removed.get_index_impl(&index).is_none());
        assert!(removed.get_type_impl(&domain).is_none());
        let Some(data) = removed.get_type_impl(&composite).unwrap().as_composite() else {
            panic!("composite type should survive");
        };
        assert!(data.get_member("keep").is_some());
        assert!(data.get_member("payload").is_none());
        assert!(
            removed
                .get_table_impl(&table)
                .unwrap()
                .get_column_def(&ColumnName::from("keep"))
                .unwrap()
                .default_expression()
                .is_none()
        );
        assert!(removed.get_view_impl(&view).is_none());

        assert_eq!(parent.extension_membership(&member), Some("locale_probe"));
        assert!(parent.collation_definition(&name).is_some());
        assert_eq!(
            parent.get_table_impl(&table).unwrap().column_names().len(),
            2
        );
        assert!(parent.get_index_impl(&index).is_some());
        assert!(parent.get_type_impl(&domain).is_some());
        assert!(parent.get_view_impl(&view).is_some());
        Ok(())
    }

    #[test]
    fn table_alteration_rekeys_collation_dependencies() -> testresult::TestResult {
        let table = FullName::with_schema("public", "items");
        let collation =
            DependencyIdentity::collation(&FullName::with_schema("public", "locale_probe"));
        let other = FullName::with_schema("other", "locale_probe");
        let parent = test_helpers::apply(
            collation_removal_context(),
            "CREATE TABLE public.items (keep text DEFAULT ('a' COLLATE public.locale_probe),
                 payload text COLLATE public.locale_probe);",
        )?
        .freeze();
        let table_id = parent.get_table_impl(&table).unwrap().id();
        let payload = DependencyIdentity::TableColumn(table_id, "payload".into());
        let default = DependencyIdentity::ColumnDefault(table_id, "keep".into());
        let altered = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER TABLE public.items ADD COLUMN added text COLLATE other.locale_probe;
             ALTER TABLE public.items RENAME COLUMN payload TO renamed;
             ALTER TABLE public.items ALTER COLUMN keep SET DEFAULT ('b' COLLATE other.locale_probe);",
        )?;
        assert!(altered.problems().is_empty(), "{:?}", altered.problems());
        let renamed = DependencyIdentity::TableColumn(table_id, "renamed".into());
        let added = DependencyIdentity::TableColumn(table_id, "added".into());
        let other_collation = DependencyIdentity::collation(&other);
        assert!(altered.dependency_targets(&payload).is_empty());
        assert_eq!(
            altered.dependency_targets(&renamed),
            std::slice::from_ref(&collation)
        );
        assert_eq!(
            altered.dependency_targets(&added),
            std::slice::from_ref(&other_collation)
        );
        assert_eq!(
            altered.dependency_targets(&default),
            std::slice::from_ref(&other_collation)
        );
        assert!(
            altered
                .registered_dependents(&collation)
                .iter()
                .all(|edge| { edge.dependent() != &payload && edge.dependent() != &default })
        );
        assert_eq!(
            parent.dependency_targets(&default),
            std::slice::from_ref(&collation)
        );

        assert_eq!(
            parent.dependency_targets(&payload),
            std::slice::from_ref(&collation)
        );
        Ok(())
    }

    #[test]
    fn extension_drop_handles_view_default_without_removing_view() -> testresult::TestResult {
        let view = FullName::with_schema("public", "payload_view");
        let other = FullName::with_schema("other", "locale_probe");
        let other_collation = DependencyIdentity::collation(&other);
        // The default alone blocks RESTRICT. CASCADE can apply the existing
        // per-column default action while leaving the view definition in place.
        let with_default = test_helpers::apply(
            collation_removal_context(),
            "CREATE VIEW public.payload_view AS SELECT 'value' AS value;
             CREATE EXTENSION defaults_probe;
             ALTER EXTENSION defaults_probe ADD COLLATION other.locale_probe;
             ALTER VIEW public.payload_view ALTER COLUMN value
                 SET DEFAULT ('fallback' COLLATE other.locale_probe);",
        )?;
        assert!(
            with_default.problems().is_empty(),
            "{:?}",
            with_default.problems()
        );
        let with_default = with_default.freeze();
        let view_id = with_default.get_view_impl(&view).unwrap().id();
        let view_default = DependencyIdentity::ViewColumnDefault(view_id, "value".into());
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(with_default.clone()),
            "DROP EXTENSION defaults_probe RESTRICT;",
        )?;
        assert_eq!(restricted.problems()[0].code(), "drop_extension_dependency");
        assert!(
            restricted
                .dependency_targets(&view_default)
                .contains(&other_collation)
        );
        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(with_default.clone()),
            "DROP EXTENSION defaults_probe CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        assert!(
            cascaded
                .get_view_impl(&view)
                .unwrap()
                .ordinary_definition()
                .unwrap()
                .column_defaults()
                .is_empty()
        );
        assert!(cascaded.dependency_targets(&view_default).is_empty());
        assert!(cascaded.collation_definition(&other).is_none());
        assert!(with_default.collation_definition(&other).is_some());
        assert!(
            with_default
                .dependency_targets(&view_default)
                .contains(&other_collation)
        );
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentAccessMethod(String);

impl DependentAccessMethod {
    pub(super) fn registration(name: &str, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::AccessMethod(name.to_owned()),
            kind,
            Arc::new(Self(name.to_owned())),
        )
    }
}

impl CatalogDependent for DependentAccessMethod {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::named(
            ObjectKind::ACCESS_METHOD,
            &FullName::from_local_name(&self.0),
        );
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .access_methods
            .insert(self.0.clone(), None);
        Ok(())
    }
}

#[cfg(test)]
mod test_access_method_removal {
    use crate::{
        ast::ObjectKind,
        context::{
            AccessMethodInfoRead, BaseParseContext, ConflictInfoRead, ExtensionInfoRead,
            IndexInfoRead, ObjectInfoRead, OperatorFamilyInfoRead, ParseContext, TableInfoRead,
            ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{FullName, SchemaName},
        sem::{AccessMethodKind, OperatorFamilyKey, OwnershipIdentity, PgBuiltInType},
        test_helpers::{Masters, apply, postgres, schema_creation_child as child},
    };

    #[test]
    fn cascade_removes_inherited_method_and_users_after_restrict_rejects() -> testresult::TestResult
    {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut catalog = child(builtin.freeze());
        catalog.set_search_path(&[SchemaName::from("public")]);
        let mut catalog = apply(
            catalog,
            "CREATE ACCESS METHOD \"Table Method\" TYPE TABLE HANDLER heap_tableam_handler;",
        )?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD index_method TYPE INDEX HANDLER hashhandler;",
        )?
        .freeze();
        let parent = apply(
            child(installed),
            "ALTER EXTENSION method_probe ADD ACCESS METHOD \"Table Method\";
             CREATE TABLE public.method_table (id integer) USING \"Table Method\";
             CREATE TABLE public.kept_table (id integer PRIMARY KEY);
             CREATE FUNCTION method_matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = method_matches);
             CREATE OPERATOR FAMILY public.method_family USING index_method;
             CREATE OPERATOR CLASS public.method_class DEFAULT FOR TYPE integer USING index_method
                 FAMILY public.method_family AS OPERATOR 1 === (integer, integer);
             CREATE INDEX method_index ON public.kept_table USING index_method (id);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let table = FullName::with_schema("public", "method_table");
        let kept = FullName::with_schema("public", "kept_table");
        let index = FullName::with_schema("public", "method_index");
        let family = OperatorFamilyKey::new(
            FullName::with_schema("public", "method_family"),
            "index_method",
        );
        let class = FullName::with_schema("public", "method_class");
        let selected = DependencyIdentity::OperatorClass(class.clone(), "index_method".into());
        let index_id = DependencyIdentity::Index(parent.get_index_impl(&index).unwrap().id());
        assert!(parent.dependency_targets(&index_id).contains(&selected));
        let member = OwnershipIdentity::named(
            ObjectKind::ACCESS_METHOD,
            &FullName::from_local_name("Table Method"),
        );

        let rejected = apply(
            child(parent.clone()),
            "DROP EXTENSION method_probe RESTRICT",
        )?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        assert_eq!(rejected.extension_membership(&member), Some("method_probe"));
        assert!(rejected.get_table_impl(&table).is_some());
        assert!(rejected.get_index_impl(&index).is_some());

        let removed = apply(child(parent.clone()), "DROP EXTENSION method_probe CASCADE")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.access_method("Table Method").is_none());
        assert!(removed.access_method("index_method").is_none());
        assert!(removed.get_table_impl(&table).is_none());
        assert!(removed.get_table_impl(&kept).is_some());
        assert!(removed.get_index_impl(&index).is_none());
        assert!(removed.operator_family(&family).is_none());
        assert!(
            removed
                .operator_class_definition(&class, "index_method")
                .is_none()
        );
        assert_eq!(removed.extension_membership(&member), None);
        assert_eq!(parent.extension_membership(&member), Some("method_probe"));
        assert!(parent.get_index_impl(&index).is_some());

        let method = DependencyIdentity::AccessMethod("Table Method".into());
        let extension = DependencyIdentity::Extension("method_probe".into());
        let table_id = DependencyIdentity::Table(parent.get_table_impl(&table).unwrap().id());
        assert!(!parent.direct_dependencies(&method).is_empty());
        assert_eq!(parent.direct_dependents(&method).len(), 2);
        for identity in [
            &method,
            &extension,
            &table_id,
            &DependencyIdentity::Index(parent.get_index_impl(&index).unwrap().id()),
        ] {
            assert!(removed.direct_dependencies(identity).is_empty());
            assert!(removed.direct_dependents(identity).is_empty());
        }
        assert_eq!(
            removed
                .get_table_impl(&kept)
                .unwrap()
                .primary_key_columns()
                .len(),
            1
        );

        let recreated = apply(
            child(removed.freeze()),
            "CREATE ACCESS METHOD \"Table Method\" TYPE INDEX HANDLER bthandler;",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert_eq!(
            recreated.access_method("Table Method").unwrap().kind(),
            AccessMethodKind::Index
        );
        assert_eq!(recreated.extension_membership(&member), None);
        assert_eq!(
            recreated.dependency_targets(&method),
            &[DependencyIdentity::opaque(&["bthandler".into()])]
        );
        assert!(recreated.direct_dependents(&method).is_empty());
        assert_eq!(recreated.access_method_can_exclude("Table Method"), None);
        let wrong_kind = apply(
            recreated,
            r#"CREATE TABLE public.wrong_kind (id integer) USING "Table Method";"#,
        )?;
        assert_eq!(wrong_kind.problems()[0].code(), "query_analysis");
        assert!(
            wrong_kind
                .get_table_impl(&FullName::with_schema("public", "wrong_kind"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn explicit_using_does_not_publish_tables_after_method_removal() -> testresult::TestResult {
        let mut catalog = postgres("")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            r#"CREATE ACCESS METHOD "Table Method" TYPE TABLE HANDLER heap_tableam_handler;"#,
        )?
        .freeze();
        let removed = apply(child(installed), "DROP EXTENSION method_probe CASCADE;")?;
        assert!(removed.problems().is_empty());
        let removed = removed.freeze();
        let rejected = apply(
            child(removed.clone()),
            r#"CREATE TABLE public.rejected_table (id integer) USING "Table Method";
               CREATE TABLE public.rejected_ctas USING "Table Method" AS SELECT 1 AS id;
               CREATE MATERIALIZED VIEW public.rejected_view USING "Table Method" AS SELECT 1 AS id;"#,
        )?;
        assert_eq!(rejected.problems().len(), 3);
        assert!(
            rejected
                .problems()
                .iter()
                .all(|problem| problem.code() == "query_analysis")
        );
        for name in ["rejected_table", "rejected_ctas", "rejected_view"] {
            assert!(
                rejected
                    .object_kind(&FullName::with_schema("public", name))
                    .is_none()
            );
        }

        Ok(())
    }

    #[test]
    fn materialized_view_keeps_method_dependency_after_owner_change() -> testresult::TestResult {
        let mut catalog = postgres("")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD view_method TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        let catalog = apply(
            child(installed),
            "CREATE MATERIALIZED VIEW public.method_view USING view_method AS SELECT 1 AS id;",
        )?
        .freeze();
        let updated = apply(
            child(catalog),
            "ALTER MATERIALIZED VIEW public.method_view OWNER TO alice;",
        )?;
        assert!(updated.problems().is_empty(), "{:?}", updated.problems());
        let name = FullName::with_schema("public", "method_view");
        let view = updated.get_view_impl(&name).unwrap();
        assert!(view.owner().is_some());
        let identity = DependencyIdentity::View(view.id());
        let method = DependencyIdentity::AccessMethod("view_method".into());
        assert!(updated.dependency_targets(&identity).contains(&method));
        let rejected = apply(updated, "DROP EXTENSION method_probe RESTRICT;")?;
        assert_eq!(rejected.problems()[0].code(), "drop_extension_dependency");
        let removed = apply(
            child(rejected.freeze()),
            "DROP EXTENSION method_probe CASCADE;",
        )?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.get_view_impl(&name).is_none());
        assert!(removed.direct_dependencies(&identity).is_empty());
        assert!(removed.direct_dependents(&method).is_empty());
        Ok(())
    }

    #[test]
    fn detaching_method_preserves_its_users_in_indirect_extension_drop() -> testresult::TestResult {
        let mut catalog = postgres("CREATE TABLE public.extension_root (id serial)")?;
        catalog.enter_extension_script("method_probe", Some("public"));
        let installed = apply(
            catalog,
            "CREATE ACCESS METHOD kept_method TYPE TABLE HANDLER heap_tableam_handler;
            CREATE ACCESS METHOD removed_method TYPE TABLE HANDLER heap_tableam_handler;",
        )?
        .freeze();
        let result = apply(
            child(installed),
            "ALTER EXTENSION method_probe ADD SEQUENCE public.extension_root_id_seq;
             ALTER EXTENSION method_probe DROP ACCESS METHOD kept_method;
             CREATE TABLE public.kept_method_user (id integer) USING kept_method;
             CREATE TABLE public.removed_method_user (id integer) USING removed_method;
             DROP TABLE public.extension_root CASCADE;",
        )?;
        assert!(result.problems().is_empty(), "{:?}", result.problems());
        assert!(result.access_method("kept_method").is_some());
        assert!(result.access_method("removed_method").is_none());
        let handler = DependencyIdentity::opaque(&["heap_tableam_handler".into()]);
        let edges = result.registered_dependents(&handler);
        assert_eq!(edges.len(), 1);
        assert_eq!(
            edges[0].dependent(),
            &DependencyIdentity::AccessMethod("kept_method".into())
        );
        assert!(
            result
                .get_table_impl(&FullName::with_schema("public", "kept_method_user"))
                .is_some()
        );
        assert!(
            result
                .get_table_impl(&FullName::with_schema("public", "removed_method_user"))
                .is_none()
        );
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct DependentOperatorFamily(OperatorFamilyKey);

impl DependentOperatorFamily {
    pub(crate) fn drop_registration(key: &OperatorFamilyKey) -> DependencyRegistration {
        Self::registration(key, DependencyKind::Normal)
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let key = OperatorFamilyKey::new(member.name().clone(), member.access_method()?);
        Some(Self::registration(&key, DependencyKind::ExtensionMember))
    }

    pub(super) fn registration(
        key: &OperatorFamilyKey,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::OperatorFamily(key.clone()),
            kind,
            Arc::new(Self(key.clone())),
        )
    }
}

impl CatalogDependent for DependentOperatorFamily {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let key = &self.0;
        let member = OwnershipIdentity::with_access_method(
            ObjectKind::OPERATOR_FAMILY,
            key.name(),
            key.method(),
        );
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        let catalog = &mut context.inner.catalog;
        catalog.clear_operator_family_registrations(key);
        catalog.operator_families.remove(key, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_operator_family_removal {
    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{
            BaseParseContext, ConflictInfoRead, ExtensionInfoRead, IndexInfoRead,
            MutSourcePathWithSpan, OperatorFamilyInfoRead, ParseContext,
            dependency::{DependencyIdentity, DependencyKind, OperatorFamilySortIdentity},
        },
        names::{FullName, SchemaName},
        sem::{OperatorFamilyKey, OwnershipIdentity, PgBuiltInType, SourcePathWithSpan},
        test_helpers,
        test_helpers::Masters,
    };
    use std::sync::Arc;

    #[test]
    fn drop_operator_family_follows_registered_class_dependencies() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let context = test_helpers::apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA other;
             CREATE OPERATOR FAMILY other.family USING btree;
             CREATE OPERATOR FAMILY public.family USING gist;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE FUNCTION matches(boolean, boolean) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = boolean, RIGHTARG = boolean, FUNCTION = matches);
             CREATE OPERATOR FAMILY public.family USING btree;
             ALTER OPERATOR FAMILY public.family USING btree ADD OPERATOR 3 === (boolean, boolean);
             CREATE OPERATOR CLASS public.cls FOR TYPE integer USING btree
                FAMILY public.family AS OPERATOR 3 === (integer, integer);
             CREATE TABLE public.t (id integer);
             CREATE INDEX ix ON public.t (id public.cls);")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let name = FullName::with_schema("public", "family");
        let key = OperatorFamilyKey::new(name.clone(), "btree");
        let class = FullName::with_schema("public", "cls");
        let index = FullName::with_schema("public", "ix");
        let parent = context.freeze();
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR FAMILY public.family USING btree RESTRICT;",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert!(rejected.operator_family(&key).is_some());
        assert!(
            rejected
                .operator_class_definition(&class, "btree")
                .is_some()
        );
        assert!(rejected.get_index_impl(&index).is_some());
        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_search_path(&[SchemaName::from("public")]);
        let original = parent.operator_family(&key).unwrap();
        assert_eq!(original.member_count(), 2);
        let id = parent.operator_families().unwrap().checked_id(&key);
        let operator = original.removal_registrations()[0].operator().clone();
        let source = SourcePathWithSpan::new("explicit.sql", &StringSpan::new(11, 67));
        child.set_source_path_with_span(&source);
        let removed =
            test_helpers::apply(child, "DROP OPERATOR FAMILY family USING btree CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.operator_family(&key).is_none());
        assert!(removed.operator_class_definition(&class, "btree").is_none());
        assert!(removed.get_index_impl(&index).is_none());
        assert!(
            removed
                .operator_family(&OperatorFamilyKey::new(name, "gist"))
                .is_some()
        );
        assert!(
            removed
                .operator_family(&OperatorFamilyKey::new(
                    FullName::with_schema("other", "family"),
                    "btree"
                ))
                .is_some()
        );
        assert!(parent.operator_family(&key).is_some());
        let removed = test_helpers::schema_creation_child(removed.freeze());
        removed
            .catalog()
            .operator_families
            .assert_deleted(&key, original, &source);
        let recreated =
            test_helpers::apply(removed, "CREATE OPERATOR FAMILY public.family USING btree;")?;
        assert_eq!(recreated.operator_family(&key).unwrap().member_count(), 0);
        assert_ne!(recreated.catalog().operator_families.checked_id(&key), id);
        assert!(!recreated.catalog().operator_families.has_id(id));
        assert!(recreated.operator_registrations(&operator).is_empty());
        assert_eq!(parent.operator_registrations(&operator).len(), 1);
        assert_eq!(parent.operator_families().unwrap().checked_id(&key), id);
        Ok(())
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION family_probe RESTRICT")]
    #[case::cascade("DROP EXTENSION family_probe CASCADE")]
    fn extension_family_removal_masks_inherited_state(
        #[case] drop: &str,
    ) -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let mut context = test_helpers::apply(
            context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA other;
             CREATE OPERATOR FAMILY other.family USING btree;
             CREATE OPERATOR FAMILY public.family USING gist;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR FAMILY public.consumer USING gist;",
        )?;
        context.enter_extension_script("family_probe", Some("public"));
        let install = test_helpers::apply(
            context,
            "CREATE OPERATOR CLASS public.family FOR TYPE integer USING btree
                 AS OPERATOR 3 === (integer, integer);",
        )?;
        assert!(install.problems().is_empty(), "{:?}", install.problems());
        let install = install.freeze();

        let name = FullName::with_schema("public", "family");
        let key = OperatorFamilyKey::new(name.clone(), "btree");
        let other_method = OperatorFamilyKey::new(name.clone(), "gist");
        let other_schema =
            OperatorFamilyKey::new(FullName::with_schema("other", "family"), "btree");
        let loose_consumer =
            OperatorFamilyKey::new(FullName::with_schema("public", "consumer"), "gist");
        let class_name = FullName::with_schema("public", "ordering_class");
        let class_consumer = OperatorFamilyKey::new(class_name.clone(), "gist");
        let member =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_FAMILY, &name, "btree");
        let family = DependencyIdentity::OperatorFamily(key.clone());
        let extension = DependencyIdentity::Extension("family_probe".into());
        let removed_class = DependencyIdentity::OperatorClass(name.clone(), "btree".into());
        let preserved_class = DependencyIdentity::OperatorClass(class_name.clone(), "gist".into());
        let sort_members = [&loose_consumer, &class_consumer].map(|consumer| {
            DependencyIdentity::OperatorFamilySortMembers(Arc::new(
                OperatorFamilySortIdentity::new(consumer, &key),
            ))
        });
        assert_eq!(install.extension_membership(&member), Some("family_probe"));
        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(install),
            "ALTER EXTENSION family_probe DROP OPERATOR FAMILY public.family USING btree;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(detached.extension_membership(&member), None);
        assert!(detached.operator_family(&key).is_some());
        let parent = test_helpers::apply(
            detached,
            "ALTER EXTENSION family_probe ADD OPERATOR FAMILY family USING btree;
             ALTER OPERATOR FAMILY public.consumer USING gist
                ADD OPERATOR 1 === (integer, integer) FOR ORDER BY public.family;
             CREATE OPERATOR CLASS public.ordering_class FOR TYPE integer USING gist AS
                OPERATOR 1 === (integer, integer) FOR ORDER BY public.family,
                OPERATOR 2 === (integer, integer);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        assert_eq!(parent.extension_membership(&member), Some("family_probe"));
        let parent = parent.freeze();
        let removed_identities = [&family, &extension, &removed_class]
            .into_iter()
            .chain(&sort_members);
        let parent_edges: Vec<_> = removed_identities
            .clone()
            .map(|identity| {
                (
                    parent.direct_dependents(identity),
                    parent.direct_dependencies(identity),
                )
            })
            .collect();
        for sort_member in &sort_members {
            let edges = parent.direct_dependencies(sort_member);
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].target(), &family);
            assert_eq!(edges[0].kind(), DependencyKind::Owned);
        }
        assert!(parent.dependency_targets(&removed_class).contains(&family));
        assert!(parent.dependency_targets(&family).contains(&extension));
        assert!(parent.dependency_targets(&extension).contains(&family));

        let source = SourcePathWithSpan::new("extension.sql", &StringSpan::new(13, 70));
        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_source_path_with_span(&source);
        let child = test_helpers::apply(child, drop)?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());

        let child = child.freeze();
        test_helpers::schema_creation_child(child.clone())
            .catalog()
            .operator_families
            .assert_deleted(&key, parent.operator_family(&key).unwrap(), &source);
        assert!(child.operator_family(&key).is_none());
        assert!(child.operator_class_definition(&name, "btree").is_none());
        assert!(child.operator_family(&other_method).is_some());
        assert!(child.operator_family(&other_schema).is_some());
        assert_eq!(
            child
                .operator_family(&loose_consumer)
                .unwrap()
                .member_count(),
            0
        );
        let class_family = child.operator_family(&class_consumer).unwrap();
        assert_eq!(class_family.member_count(), 1);
        assert!(class_family.sort_families().next().is_none());
        assert!(
            child
                .operator_class_definition(&class_name, "gist")
                .is_some()
        );
        let preserved_family = DependencyIdentity::OperatorFamily(class_consumer.clone());
        assert!(
            child
                .dependency_targets(&preserved_class)
                .contains(&preserved_family)
        );
        assert_eq!(child.extension_membership(&member), None);
        for removed in removed_identities.clone() {
            assert!(
                child.registered_dependents(removed).is_empty(),
                "{removed:?}"
            );
            assert!(child.dependency_targets(removed).is_empty(), "{removed:?}");
        }

        let recreated = test_helpers::apply(
            test_helpers::schema_creation_child(child),
            "CREATE OPERATOR FAMILY public.family USING btree;",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert_eq!(recreated.operator_family(&key).unwrap().member_count(), 0);
        assert_eq!(recreated.extension_membership(&member), None);
        for (identity, (dependents, dependencies)) in removed_identities.zip(parent_edges) {
            assert!(
                recreated.registered_dependents(identity).is_empty(),
                "{identity:?}"
            );
            let targets = recreated.dependency_targets(identity);
            if identity == &family {
                assert_eq!(
                    targets,
                    &[
                        DependencyIdentity::AccessMethod("btree".into()),
                        DependencyIdentity::Schema("public".into())
                    ]
                );
            } else {
                assert!(targets.is_empty(), "{identity:?}");
            }
            assert_eq!(
                parent.direct_dependents(identity),
                dependents,
                "{identity:?}"
            );
            assert_eq!(
                parent.direct_dependencies(identity),
                dependencies,
                "{identity:?}"
            );
        }
        assert_eq!(parent.extension_membership(&member), Some("family_probe"));
        assert!(parent.operator_class_definition(&name, "btree").is_some());
        assert_eq!(
            parent
                .operator_family(&loose_consumer)
                .unwrap()
                .member_count(),
            1
        );
        assert_eq!(
            parent
                .operator_family(&class_consumer)
                .unwrap()
                .member_count(),
            2
        );
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct DependentOperatorFamilySortMembers(Arc<OperatorFamilySortIdentity>);

impl DependentOperatorFamilySortMembers {
    pub(super) fn registration(identity: OperatorFamilySortIdentity) -> DependencyRegistration {
        let identity = Arc::new(identity);
        // GiST and SP-GiST make the sort-family dependency automatic for both
        // ALTER OPERATOR FAMILY and CREATE OPERATOR CLASS members.
        DependencyRegistration::new(
            DependencyIdentity::OperatorFamilySortMembers(Arc::clone(&identity)),
            DependencyKind::Owned,
            Arc::new(Self(identity)),
        )
    }
}

impl CatalogDependent for DependentOperatorFamilySortMembers {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let key = self.0.referencing_family();
        if !source.removes_operator_family(key)
            && let Some(mut definition) = context.operator_family(key).cloned()
        {
            definition.remove_sort_members(self.0.sort_family());
            context.inner.catalog.store_operator_family(&definition);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct DependentOperatorClass(FullName, String);

impl DependentOperatorClass {
    pub(crate) fn drop_registration(name: &FullName, method: &str) -> DependencyRegistration {
        Self::registration(name, method, DependencyKind::Normal)
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let name = member.name();
        let method = member.access_method()?;
        Some(Self::registration(
            name,
            method,
            DependencyKind::ExtensionMember,
        ))
    }

    fn registration(name: &FullName, method: &str, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::OperatorClass(name.clone(), method.to_owned()),
            kind,
            Arc::new(Self(name.clone(), method.to_owned())),
        )
    }

    pub(super) const fn new(name: FullName, method: String) -> Self {
        Self(name, method)
    }
}

impl CatalogDependent for DependentOperatorClass {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(class) = context.operator_class_definition(&self.0, &self.1) else {
            return AnalysisError::raise_unexpected_input("dependent operator class is missing");
        };
        let key = OperatorFamilyKey::new(class.family().qualified_name(), &self.1);
        // A family dropped by this plan must retain its complete pre-drop membership.
        if !source.removes_operator_family(&key) {
            let Some(mut family) = context.operator_family(&key).cloned() else {
                return AnalysisError::raise_unexpected_input(
                    "dependent operator family is missing",
                );
            };
            family.remove_class_members(&self.0);
            context.inner.catalog.store_operator_family(&family);
        }
        let identity =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_CLASS, &self.0, &self.1);
        if let Some(extension) = context.extension_membership(&identity) {
            let change =
                ExtensionMembershipChange::removed(extension, &identity, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .remove_operator_class(&self.0, &self.1);
        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn plan_operator_dependents(
        context: &impl ParseContext,
        identity: &OperatorIdentity,
    ) -> Vec<DependencyRegistration> {
        let mut edges = Vec::new();
        for action in DropOperator::direct_dependent_removals(context, identity) {
            match action.target() {
                CascadeTarget::View(id) => edges.push(DependencyRegistration::new(
                    DependencyIdentity::View(id),
                    DependencyKind::Normal,
                    Arc::new(DependentView::new(id)),
                )),
                CascadeTarget::OperatorFamily(key, _) => {
                    for class in action.operator_classes() {
                        let method = key.method().to_owned();
                        edges.push(DependencyRegistration::new(
                            DependencyIdentity::OperatorClass(class.clone(), method.clone()),
                            DependencyKind::Normal,
                            Arc::new(DependentOperatorClass(class.clone(), method)),
                        ));
                    }
                }
            }
        }
        edges
    }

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

    pub(crate) fn plan_column_dependents(
        context: &impl ParseContext,
        target: &DependencyIdentity,
    ) -> Result<Vec<DependencyRegistration>, AnalysisError> {
        let DependencyIdentity::TableColumn(id, column) = target else {
            return Ok(Vec::new());
        };
        let Some(change) = ColumnDrop::catalog_dependency_probe(context, *id, column)? else {
            return Ok(Vec::new());
        };
        Ok(change
            .dependencies()
            .iter()
            .filter_map(|dependent| Self::column_registration(context, *id, dependent))
            .collect())
    }

    fn column_registration(
        context: &impl ParseContext,
        id: TableId,
        dependent: &DropDependency,
    ) -> Option<DependencyRegistration> {
        let (identity, action): (_, Arc<dyn CatalogDependent>) = match dependent.kind() {
            DropDependencyKind::View => {
                let view = context.get_view_impl(dependent.relation())?;
                (
                    DependencyIdentity::View(view.id()),
                    Arc::new(DependentView::new(view.id())),
                )
            }
            DropDependencyKind::Index => {
                let index = dependent.index_id(context)?;
                (
                    DependencyIdentity::Index(index),
                    Arc::new(OwnedIndex(index)),
                )
            }
            DropDependencyKind::GeneratedColumn => {
                let column = ColumnName::from(dependent.member());
                (
                    DependencyIdentity::TableColumn(id, column.clone()),
                    Arc::new(DependentColumn::new(id, column)),
                )
            }
            DropDependencyKind::Constraint => {
                let table = context.get_table_impl(dependent.relation())?;
                let identity = dependent.constraint_identity(table.id());
                let action = Self::column_constraint_action(table, &identity)?;
                (identity, action)
            }
            DropDependencyKind::Rule => {
                let Some(DependencyIdentity::Rule(identity)) = dependent.bound_identity() else {
                    return None;
                };
                (
                    DependencyIdentity::Rule(identity.clone()),
                    Arc::new(DependentRule::new(identity.clone())),
                )
            }
            DropDependencyKind::Trigger => {
                let Some(DependencyIdentity::Trigger(identity)) = dependent.bound_identity() else {
                    return None;
                };
                (
                    DependencyIdentity::Trigger(identity.clone()),
                    Arc::new(DependentTrigger::new(identity.clone())),
                )
            }
        };
        Some(DependencyRegistration::new(
            identity,
            DependencyKind::Normal,
            action,
        ))
    }

    fn column_constraint_action(
        table: &Table,
        identity: &DependencyIdentity,
    ) -> Option<Arc<dyn CatalogDependent>> {
        let action: Arc<dyn CatalogDependent> = match identity {
            DependencyIdentity::InlineCheck(id, column, ordinal) => {
                Arc::new(UnnamedCheck::new(*id, column.clone(), *ordinal))
            }
            DependencyIdentity::Constraint(id, member) => {
                if table.catalog_constraint(member).is_some() {
                    Arc::new(DependentTableConstraint(*id, member.clone()))
                } else if table
                    .named_inline_constraints(member)
                    .any(|item| item.as_check().is_some())
                {
                    Arc::new(NamedCheck::new(*id, member.clone()))
                } else if table
                    .catalog_inline_foreign_keys()
                    .any(|key| key.name() == Some(member))
                {
                    Arc::new(RegisteredForeignKey {
                        table: *id,
                        identity: ForeignKeyIdentity::Inline(member.clone()),
                    })
                } else {
                    return None;
                }
            }
            DependencyIdentity::InlineForeignKey(id, slot) => Arc::new(RegisteredForeignKey {
                table: *id,
                identity: ForeignKeyIdentity::InlineSlot(*slot),
            }),
            // Inline keys disappear with the owning column itself.
            _ => return None,
        };
        Some(action)
    }
}

#[derive(Debug)]
struct DependentTableConstraint(TableId, ConstraintName);

impl CatalogDependent for DependentTableConstraint {
    fn renamed_constraint(&self, name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        Some(Arc::new(Self(self.0, name.clone())))
    }
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.0) {
            return Ok(());
        }
        let Some((name, table)) = context.get_table_by_id(self.0) else {
            return AnalysisError::raise_unexpected_input("dependent constraint table is missing");
        };
        let (name, mut table) = (name.clone(), table.clone());
        // Index adoption registers its edges before the table publishes the constraint.
        let Some(constraint) = table.catalog_constraint(&self.1) else {
            return AnalysisError::raise_unexpected_input("dependent table constraint is missing");
        };
        let target = ConstraintTarget::Table(Box::new(constraint.clone()));
        table.remove_constraint(&self.1, &target);
        source.record_table_history(&mut table);
        context.inner.catalog.store_table(&name, &table);
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct OwnedIndex(IndexId);

impl OwnedIndex {
    pub(super) const fn new(id: IndexId) -> Self {
        Self(id)
    }
    pub(crate) fn drop_registration(id: IndexId) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Index(id),
            DependencyKind::Normal,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for OwnedIndex {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        context.remove_index(self.0, source)
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ForeignKeyIdentity {
    Table(ConstraintName),
    Inline(ConstraintName),
    InlineSlot(usize),
}

pub(crate) type PendingSqliteForeignKeys = HashMap<TableId, HashSet<ForeignKeyIdentity>>;

impl ForeignKeyIdentity {
    pub(super) fn pending_sqlite(table: &Table) -> impl Iterator<Item = (&FullName, Self)> {
        let table_keys = table.catalog_foreign_keys().filter_map(|(identity, key)| {
            Some((key.pending_sqlite_name()?, Self::Table(identity.into())))
        });
        let inline_keys = table
            .catalog_inline_foreign_keys()
            .filter_map(|key| Some((key.pending_sqlite_name()?, Self::inline(key)?)));
        table_keys.chain(inline_keys)
    }

    fn bind_pending_sqlite(&self, child: &mut Table, name: &FullName, parent: TableId) -> bool {
        match self {
            Self::Table(identity) => {
                child.bind_pending_sqlite_foreign_key(identity.as_str(), name, parent)
            }
            Self::Inline(_) => false,
            Self::InlineSlot(slot) => {
                child.bind_pending_sqlite_inline_foreign_key(*slot, name, parent)
            }
        }
    }

    fn inline(key: &ForeignKeyColumnConstraint) -> Option<Self> {
        if let Some(slot) = key.dependency_slot() {
            Some(Self::InlineSlot(slot))
        } else {
            Some(Self::Inline(key.name()?.into()))
        }
    }

    fn dependency(&self, table: TableId) -> DependencyIdentity {
        match self {
            Self::Table(name) | Self::Inline(name) => {
                DependencyIdentity::Constraint(table, name.clone())
            }
            Self::InlineSlot(slot) => DependencyIdentity::InlineForeignKey(table, *slot),
        }
    }
}

#[derive(Debug)]
struct RegisteredForeignKey {
    table: TableId,
    identity: ForeignKeyIdentity,
}

impl CatalogDependent for RegisteredForeignKey {
    fn renamed_constraint(&self, name: &ConstraintName) -> Option<Arc<dyn CatalogDependent>> {
        let identity = match self.identity {
            ForeignKeyIdentity::Table(_) => ForeignKeyIdentity::Table(name.clone()),
            ForeignKeyIdentity::Inline(_) => ForeignKeyIdentity::Inline(name.clone()),
            ForeignKeyIdentity::InlineSlot(_) => return None,
        };
        Some(Arc::new(Self {
            table: self.table,
            identity,
        }))
    }
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if source.removes_table(self.table) {
            return Ok(());
        }
        let Some((name, mut table)) = context
            .get_table_by_id(self.table)
            .map(|(name, table)| (name.clone(), table.clone()))
        else {
            return AnalysisError::raise_unexpected_none("dependent foreign key table");
        };
        let removed = match &self.identity {
            ForeignKeyIdentity::Inline(name) => {
                table.remove_catalog_inline_foreign_key(Some(name), None)
            }
            ForeignKeyIdentity::InlineSlot(slot) => {
                table.remove_catalog_inline_foreign_key(None, Some(*slot))
            }
            ForeignKeyIdentity::Table(name) => table.remove_catalog_foreign_key(name),
        };
        if !removed {
            return AnalysisError::raise_unexpected_none("dependent foreign key");
        }
        source.record_table_history(&mut table);
        context.inner.catalog.store_table(&name, &table);
        Ok(())
    }
}

/// A staged edit to the relation that owns a renamed index.
pub(crate) trait IndexRenameTargetUpdate {
    fn apply(&self, context: &mut SchemaFileContext, name: &FullName) -> Result<(), AnalysisError>;
}

impl IndexRenameTargetUpdate for CreateTableAs {
    fn apply(&self, context: &mut SchemaFileContext, name: &FullName) -> Result<(), AnalysisError> {
        let Some(view) = context.get_view_impl(name) else {
            return AnalysisError::raise_unexpected_none("renamed index materialized view");
        };
        let updated = view.updated_materialized(self);
        context.inner.catalog.insert_view(name, &updated);
        Ok(())
    }
}

impl IndexRenameTargetUpdate for Table {
    fn apply(&self, context: &mut SchemaFileContext, name: &FullName) -> Result<(), AnalysisError> {
        context.inner.catalog.store_table(name, self);
        Ok(())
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
        self.inner.catalog.clear_dependency_sources(&original);
        if let Some((previous, id)) = owner {
            let next = ConstraintName::from(new.name().as_str());
            self.inner
                .catalog
                .move_constraint_edges(id, &previous, &next);
        }
        self.inner.catalog.indexes.rekey(old, new)?;
        self.store_created_index(replacement)?;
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
            targets.push(DependencyIdentity::operator(operator));
        }
        for key in index.keys() {
            if let Some(collation) = key.collation()
                && let Some(name) = collation.resolved_name()
            {
                targets.push(DependencyIdentity::collation(name));
            }
        }
        targets
    }

    pub(super) fn register_index_methods(&mut self, index: &Index) {
        let target = index.target();
        let identity = DependencyIdentity::Index(index.id());
        let removal = Arc::new(OwnedIndex(index.id()));
        let normal = match (target.table_id(), index.owning_constraint()) {
            (Some(id), Some(name)) => DependencyRegistration::new(
                identity.clone(),
                DependencyKind::Normal,
                Arc::new(DependentTableConstraint(id, name.into())),
            )
            .with_removal_target(DependencyIdentity::Constraint(id, name.into())),
            _ => DependencyRegistration::new(
                identity.clone(),
                DependencyKind::Normal,
                removal.clone(),
            ),
        };
        for dependency in self.exclusion_dependencies(index) {
            self.register_dependency(dependency, normal.clone());
        }
        for name in index.operator_classes() {
            self.register_dependency(
                DependencyIdentity::OperatorClass(name.clone(), index.access_method().to_owned()),
                normal.clone(),
            );
        }
        if let Some(method) = self.access_method(index.access_method())
            && method.kind() == AccessMethodKind::Index
        {
            self.register_dependency(
                DependencyIdentity::AccessMethod(method.name().to_owned()),
                normal,
            );
        }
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
        let class =
            DependencyIdentity::OperatorClass(FullName::with_schema("public", "c"), method.into());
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
        let context = context.apply_create_table(&analyzed)?;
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
        let class =
            DependencyIdentity::OperatorClass(FullName::with_schema("public", "c"), "btree".into());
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
    pub(super) fn register_new_foreign_keys(&mut self, table: &Table, previous: Option<&Table>) {
        for (identity, key) in table.catalog_foreign_keys() {
            if previous.is_some_and(|previous| {
                previous
                    .catalog_foreign_keys()
                    .any(|(existing, _)| existing == identity)
            }) {
                continue;
            }
            self.register_foreign_key(
                key.supporting_index_id(),
                key.target_table_id(),
                table.id(),
                ForeignKeyIdentity::Table(identity.into()),
            );
        }
        for key in table.catalog_inline_foreign_keys() {
            let Some(identity) = ForeignKeyIdentity::inline(key) else {
                continue;
            };
            if previous.is_some_and(|previous| {
                previous
                    .catalog_inline_foreign_keys()
                    .filter_map(ForeignKeyIdentity::inline)
                    .any(|existing| existing == identity)
            }) {
                continue;
            }
            self.register_foreign_key(
                key.supporting_index_id(),
                key.primary_key_table_id(),
                table.id(),
                identity,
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
        let mut updates = Vec::with_capacity(pending.len());
        for (&id, identities) in pending {
            let (child_name, child) = self.get_table_by_id(id).ok_or_else(|| {
                AnalysisError::unexpected_input_error("pending SQLite foreign key child is absent")
            })?;
            let mut child = child.clone();
            for identity in identities {
                if !identity.bind_pending_sqlite(&mut child, &name, parent) {
                    return AnalysisError::raise_unexpected_none(
                        "pending SQLite foreign key constraint",
                    );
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
                Arc::new(RegisteredForeignKey { table, identity }),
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
            && let Some(name) = target.collation_name()
            && self
                .collation_definition(name)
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
        assert_eq!(statement.target().index_name(), Some(&old));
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
        OwnedIndex(original).remove(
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
            &[owner, DependencyIdentity::Table(id)],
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
            &[owner.clone(), DependencyIdentity::Table(id)]
        );

        let context =
            test_helpers::checks_apply(context, "ALTER TABLE items RENAME TO renamed_items")?
                .into_context();
        assert_eq!(
            context.dependency_targets(&dependent),
            &[owner.clone(), DependencyIdentity::Table(id)]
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
            &[owner.clone(), DependencyIdentity::Table(id)]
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
            &[owner.clone(), DependencyIdentity::Table(id)]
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
        let context = context.apply_create_table(&analyzed)?;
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
            .catalog_inline_foreign_keys()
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
