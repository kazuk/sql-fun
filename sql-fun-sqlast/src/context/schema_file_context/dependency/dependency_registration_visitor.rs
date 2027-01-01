use crate::catalog_objects::CollationId;

use crate::{
    context::{
        TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyRegistration, DependencyTargets},
        schema_file_context::SchemaCatalog,
        type_info::composite_member_base,
    },
    names::{ColumnName, FullName},
    sem::{
        AnalysisError, ColumnReferenceKind, ForeignTableId, IndexId, OperatorIdentity,
        OwnershipIdentity, SemanticVisitor, SequenceId, TableId, TextSearchConfigurationId,
        TextSearchDictionaryId, TypeReference, ViewId,
    },
};

pub struct DependencyRegistrationVisitor<'a> {
    catalog: &'a SchemaCatalog,
    targets: DependencyTargets,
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

    fn schema_text_search_dictionary(
        &mut self,
        id: TextSearchDictionaryId,
    ) -> Result<(), AnalysisError> {
        self.targets
            .insert(DependencyIdentity::TextSearchDictionary(id));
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

    fn schema_collation(&mut self, _name: &FullName, id: Option<CollationId>) {
        if let Some(id) = id {
            self.targets.insert(DependencyIdentity::collation(id));
        }
    }

    fn operator_overload(&mut self, operator: &OperatorIdentity) {
        if let Some(id) = operator.id() {
            self.targets.insert(DependencyIdentity::operator(id));
        }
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
                    None => DependencyIdentity::CompositeColumn(bound.id(), member.clone()),
                })
            }
            _ => None,
        }
    }

    pub fn semantic_dependency_targets(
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

    pub fn refresh_semantic_dependencies(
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
mod test_semantic_dependency_registration {
    use crate::{
        catalog_objects::Function,
        context::{
            BaseParseContext, FunctionInfoRead, OwnershipInfoRead, ParseContext, RuleInfoRead,
            SearchPathWrite, TextSearchDictionaryInfoRead, ViewInfoRead,
            dependency::{DependencyIdentity, DependencyInfoRead, DependencyKind},
        },
        names::{FullName, SchemaName},
        sem::{
            CreateFunction, FunctionOverloadCollection, FunctionParam, OverloadVariant,
            PgBuiltInType, RuleIdentity, TypeReference,
        },
        test_helpers,
    };

    #[test]
    fn stored_regdictionary_keeps_its_dependency_after_schema_rename() -> testresult::TestResult {
        let catalog = test_helpers::apply(
            test_helpers::oid_alias_catalog(),
            "CREATE SCHEMA app;
             CREATE FUNCTION public.lexize(internal, internal, internal, internal)
               RETURNS internal AS 'fixture' LANGUAGE C;
             CREATE TEXT SEARCH TEMPLATE public.probe (LEXIZE = public.lexize);
             CREATE TEXT SEARCH DICTIONARY app.dictionary (TEMPLATE = public.probe);
             CREATE EXTENSION dictionary_owner;
             ALTER EXTENSION dictionary_owner ADD TEXT SEARCH DICTIONARY app.dictionary;
             CREATE VIEW public.dictionary_view AS SELECT 'app.dictionary'::regdictionary AS d;",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        let name = FullName::with_schema("app", "dictionary");
        let moved = FullName::with_schema("renamed", "dictionary");
        let view_name = FullName::with_schema("public", "dictionary_view");
        let dictionary_id = catalog.text_search_dictionary(&name).unwrap().id();
        let view_id = catalog.get_view_impl(&view_name).unwrap().id();
        let target = DependencyIdentity::TextSearchDictionary(dictionary_id);
        let owner = DependencyIdentity::view(view_id);
        let edges = catalog.direct_dependents(&target);
        let view_edge = edges
            .iter()
            .find(|edge| edge.dependent() == &owner)
            .unwrap();
        assert_eq!(view_edge.kind(), DependencyKind::Normal);
        assert!(catalog.direct_dependencies(&owner).contains(view_edge));

        let catalog = test_helpers::apply(
            catalog,
            "ALTER SCHEMA app RENAME TO renamed;
             CREATE SCHEMA app;
             CREATE TEXT SEARCH DICTIONARY app.dictionary (TEMPLATE = public.probe);",
        )?;
        assert!(catalog.problems().is_empty(), "{:?}", catalog.problems());
        assert_eq!(
            catalog.text_search_dictionary(&moved).unwrap().id(),
            dictionary_id
        );
        let replacement = catalog.text_search_dictionary(&name).unwrap().id();
        assert_ne!(replacement, dictionary_id);
        let stored_view = catalog.get_view_impl(&view_name).unwrap();
        let targets = catalog
            .inner
            .catalog
            .semantic_dependency_targets(|visitor| stored_view.query().visit(visitor))?
            .into_vec();
        assert!(targets.contains(&target));
        assert!(!targets.contains(&DependencyIdentity::TextSearchDictionary(replacement)));
        assert_eq!(catalog.direct_dependents(&target), edges);

        let parent = catalog.freeze();
        let restricted = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP EXTENSION dictionary_owner RESTRICT;",
        )?;
        assert_eq!(restricted.problems().len(), 1);
        assert_eq!(restricted.problems()[0].code(), "drop_extension_dependency");
        assert_eq!(
            restricted.text_search_dictionary(&moved).unwrap().id(),
            dictionary_id
        );
        assert_eq!(restricted.get_view_impl(&view_name).unwrap().id(), view_id);
        assert_eq!(restricted.direct_dependents(&target), edges);

        let cascaded = test_helpers::apply(
            test_helpers::schema_creation_child(parent),
            "DROP EXTENSION dictionary_owner CASCADE;",
        )?;
        assert!(cascaded.problems().is_empty(), "{:?}", cascaded.problems());
        assert!(cascaded.text_search_dictionary(&moved).is_none());
        assert!(cascaded.get_view_impl(&view_name).is_none());
        assert_eq!(
            cascaded.text_search_dictionary(&name).unwrap().id(),
            replacement
        );
        assert!(cascaded.direct_dependents(&target).is_empty());
        Ok(())
    }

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
            .apply_create_view(&CreateView::new(&view, &first, false))?;
        let mut definition = CreateTableAs::new(&snapshot, &SemAst::select(&first), true);
        let tablespace = definition.analyze_tablespace(&mut catalog)?.unwrap();
        catalog = catalog.apply_create_table_as(&definition, tablespace)?;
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
        catalog = catalog
            .apply_create_view(&CreateView::new(&view, &second, false).with_replace(true))?;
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
        catalog =
            catalog.apply_create_view(&CreateView::new(&view, &plain, false).with_replace(true))?;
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
        let mut builtin = Function::from_definition(&CreateFunction::new(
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
        let routine = Function::from_definition(&CreateFunction::new(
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
