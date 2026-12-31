//! Analysis owned by the semantic definitions in this module.

use crate::{
    AstAndContextPair,
    ast::{Dialect, Index as AstIndex, IndexExpression as AstIndexExpression},
    catalog_objects::OperatorClass,
    context::ParseContext,
    names::{ColumnName, FullName, LocalName},
    sem::{
        AnalysisError, AnalysisProblem, CatalogNameLookup, ColumnCollection, ColumnDefinition,
        ColumnRename, CreateIndex, FromClause, IndexElement, IndexElementCollection,
        IndexElementWithOrder, IndexId, IndexStorageChange, IndexStorageParameter,
        IndexTargetBinding, PgBuiltInType, ScalarAnalysisContext, SemAst, SemScalarExpr,
        SemanticVisitor, SortOrder, TypeReference, WithClause, conflict_masters::OperatorClasses,
        create_index::IndexOperatorClass,
    },
};

use ::sql_fun_core::analysis_problem::{IndexProblem, IndexProblemKind};

/// Defaults follow key positions so a column rename preserves its binding.
#[derive(Debug, Clone)]
pub(crate) struct ConstraintIndex {
    id: IndexId,
    temporal: bool,
    partition_parent: Option<IndexId>,
    keys: IndexElementCollection,
    tablespace: Option<String>,
}

impl Default for ConstraintIndex {
    fn default() -> Self {
        Self {
            id: IndexId::next(),
            temporal: false,
            partition_parent: None,
            keys: IndexElementCollection::default(),
            tablespace: None,
        }
    }
}

impl ConstraintIndex {
    pub(crate) fn bind_key_collations<'a>(
        &mut self,
        keys: &[ColumnName],
        collations: impl Iterator<Item = Option<&'a str>>,
        context: &impl ParseContext,
    ) {
        self.keys = IndexElementCollection::from_column_names(&keys.to_vec().into());
        for (key, collation) in self.keys.0.iter_mut().zip(collations) {
            if let Some(collation) = collation {
                let name = FullName::new(&None, &None, &LocalName::from(collation));
                let lookup = if context.dialect() == Dialect::sqlite() {
                    if let Some(resolved) = context.resolve_sqlite_collation(&name) {
                        CatalogNameLookup::found(&name, &resolved)
                    } else {
                        CatalogNameLookup::missing(&name)
                    }
                } else {
                    context.lookup_collation(&name)
                };
                key.collation_id = if let Some(resolved) = lookup.resolved_name() {
                    context.collation_id(resolved)
                } else {
                    None
                };
                key.collation = Some(Box::new(lookup));
            }
        }
    }

    pub(crate) fn rename_key_columns(&mut self, rename: &ColumnRename) {
        for key in &mut self.keys.0 {
            if let IndexElement::ColumnName(name) = &mut key.element {
                rename.rename_name(name);
            }
        }
    }

    pub(crate) fn supports_sqlite_foreign_key(
        &self,
        key: &[ColumnName],
        columns: &[ColumnName],
        parent: &ColumnCollection,
    ) -> bool {
        if self.keys.0.is_empty() {
            key.len() == columns.len()
                && key
                    .iter()
                    .all(|column| parent.sqlite_foreign_key_term_matches(column, None, columns))
        } else {
            self.keys.supports_sqlite_foreign_key(columns, parent)
        }
    }

    pub(crate) fn retain_tablespace(&mut self, name: Option<&str>) {
        self.tablespace = name.map(str::to_owned);
    }

    pub(crate) const fn bind_partition(&mut self, id: IndexId, parent: Option<IndexId>) {
        self.id = id;
        self.partition_parent = parent;
    }

    pub(crate) const fn id(&self) -> IndexId {
        self.id
    }
    pub(crate) fn catalog_identity(&self, name: &str) -> String {
        if name.is_empty() {
            self.id.unnamed_slot()
        } else {
            name.to_owned()
        }
    }
    pub(crate) const fn mark_temporal(&mut self) {
        self.temporal = true;
    }

    pub(crate) const fn temporal(&self) -> bool {
        self.temporal
    }

    const fn method(&self) -> &'static str {
        if self.temporal { "gist" } else { "btree" }
    }

    pub(crate) fn bind(
        &mut self,
        keys: &[ColumnName],
        table: &ColumnCollection,
        context: &impl ParseContext,
    ) {
        self.keys = IndexElementCollection::from_column_names(&keys.to_vec().into());
        let method = self.method();
        for (entry, name) in self.keys.0.iter_mut().zip(keys) {
            if let Some(column) = table.get_column_def(name)
                && let Some(ty) = column.get_type()
            {
                entry.operator_class = IndexElementWithOrder::default_for_type(ty, method, context)
                    .map(IndexOperatorClass::default_class);
            }
        }
    }

    pub(crate) fn apply(&self, index: &mut CreateIndex) {
        index.set_access_method(self.method());
        index.tablespace.clone_from(&self.tablespace);
        if let Some(parent) = self.partition_parent {
            index.attach_to_index(parent);
        }
        for (key, retained) in index.key_columns.0.iter_mut().zip(&self.keys.0) {
            key.operator_class.clone_from(&retained.operator_class);
            key.collation.clone_from(&retained.collation);
            key.collation_id = retained.collation_id;
        }
    }
}

impl IndexElementWithOrder {
    fn default_class<'a>(
        &self,
        method: &str,
        context: &'a impl ParseContext,
    ) -> Option<&'a OperatorClass> {
        let ty = self.input_type()?;
        Self::default_for_type(&ty, method, context)
    }

    pub(crate) fn input_type(&self) -> Option<TypeReference> {
        match &self.element {
            IndexElement::BoundColumn(binding) => binding.get_type(),
            IndexElement::Expr(expr) => expr.get_type(),
            IndexElement::ColumnName(_) => None,
        }
    }

    fn default_for_type<'a>(
        ty: &TypeReference,
        method: &str,
        context: &'a impl ParseContext,
    ) -> Option<&'a OperatorClass> {
        let ty = ty.domain_base_type(context)?;
        OperatorClasses::default_for(context, &ty, method).map(|(class, _)| class)
    }

    fn bind_operator_class(
        &mut self,
        syntax: &AstIndexExpression,
        method: &str,
        context: &impl ParseContext,
    ) {
        self.operator_class = if syntax.operator_class().is_empty() {
            self.default_class(method, context)
                .map(IndexOperatorClass::default_class)
        } else {
            FullName::from_ast_name(syntax.operator_class())
                .ok()
                .map(|name| {
                    IndexOperatorClass::explicit(
                        context.lookup_operator_class(&name, method),
                        method,
                        context,
                    )
                })
        };
    }

    fn has_default_class(&self, method: &str, context: &impl ParseContext) -> bool {
        let Some(binding) = &self.operator_class else {
            return false;
        };
        let Some(class) = binding.resolved_name() else {
            return false;
        };
        self.default_class(method, context)
            .is_some_and(|default| default.qualified_name() == *class)
    }
}

impl CreateIndex {
    pub(crate) fn elements_from_ast_in(
        elements: &[AstIndexExpression],
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<IndexElementCollection, AnalysisError> {
        let mut collection = IndexElementCollection::default();
        for element in elements {
            if element.using_order() {
                return AnalysisError::raise_unexpected_input("SortbyUsing in IndexElem");
            }
            let value = if let Some(expr) = &element.expression() {
                IndexElement::from(&SemScalarExpr::from_ast_in(expr, context, scope)?)
            } else {
                let Some(name) = element.name() else {
                    return AnalysisError::raise_unexpected_input("missing index column name");
                };
                let (binding, _) =
                    scope.resolve_column(context, None, &ColumnName::from(name.as_str()))?;
                let SemScalarExpr::ColumnRef(binding) = binding else {
                    return AnalysisError::raise_unexpected_input(
                        "expected index column reference",
                    );
                };
                IndexElement::BoundColumn(Box::new(binding))
            };
            let order = if element.descending() == Some(true) {
                SortOrder::Desc
            } else {
                SortOrder::Asc
            };
            collection.push(IndexElementWithOrder::new(&value, order, element.alias()));
        }
        Ok(collection)
    }
}

#[cfg(test)]
mod test_analyze_index_elem_collects_column_order_and_alias {
    use crate::{
        names::{ColumnName, FullName},
        sem::{
            ScalarConstExpr, SemScalarExpr,
            create_index::{IndexElement, SortOrder},
        },
        test_helpers,
    };

    #[test]
    fn analyze_index_elem_collects_column_order_and_alias() {
        let keys = test_helpers::aliased_index_keys().expect("index syntax");
        let (collection, context) =
            test_helpers::analyze_index_elements(&keys).expect("analyze index elem");

        assert_eq!(collection.0.len(), 2);

        let first = &collection.0[0];
        assert!(matches!(first.order, SortOrder::Desc));
        assert_eq!(first.col_name.as_deref(), Some("id_alias"));
        match &first.element {
            IndexElement::BoundColumn(binding) => {
                let column = binding
                    .table_column_reference()
                    .expect("bound table column");
                assert_eq!(
                    column.relation(&context),
                    Some(&FullName::with_schema("public", "items"))
                );
                assert_eq!(column.bound_column(), Some(&ColumnName::from("id")));
            }
            _ => panic!("expected column name"),
        }

        let second = &collection.0[1];
        assert!(matches!(second.order, SortOrder::Asc));
        assert!(second.col_name.is_none());
        match &second.element {
            IndexElement::BoundColumn(binding) => {
                let column = binding
                    .table_column_reference()
                    .expect("bound table column");
                assert_eq!(
                    column.relation(&context),
                    Some(&FullName::with_schema("public", "items"))
                );
                assert_eq!(column.bound_column(), Some(&ColumnName::from("name")));
            }
            _ => panic!("expected column name"),
        }
    }

    #[test]
    fn analyze_index_elem_collects_expression() {
        let keys = test_helpers::expression_index_key().expect("index syntax");
        let (collection, _) =
            test_helpers::analyze_index_elements(&keys).expect("analyze index elem");

        assert_eq!(collection.0.len(), 1);
        let item = &collection.0[0];
        assert!(matches!(item.order, SortOrder::Asc));
        match &item.element {
            IndexElement::Expr(expr) => match expr.as_ref() {
                SemScalarExpr::Const(ScalarConstExpr::Integer(value)) => {
                    assert_eq!(*value, 42);
                }
                _ => panic!("expected integer const expr"),
            },
            _ => panic!("expected expression element"),
        }
    }
}

impl CreateIndex {
    pub(crate) fn from_ast(
        ast: &AstIndex,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::from_ast_inner(ast, context);
        context.finish_analysis(result)
    }

    pub(crate) fn from_ast_inner(
        ast: &AstIndex,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let requested = FullName::from_ast_name(ast.relation().name())?;
        let (target, source) = IndexTargetBinding::resolve(context, &requested);
        let relation = target.current_name(context).unwrap_or(&requested);
        let name = FullName::new(
            &relation.catalog().cloned(),
            &relation.schema().cloned(),
            &LocalName::from(ast.name().as_str()),
        );
        let Some(source) = source else {
            target.report_rejection(context)?;
            return Ok(Self::from_resolved(
                &name,
                &target,
                &IndexElementCollection::default(),
                &IndexElementCollection::default(),
                ast.unique(),
            )
            .with_if_not_exists(ast.if_not_exists()));
        };
        name.name().lint_identifier_length(context)?;
        let with = WithClause::default();
        let mut from = FromClause::default();
        from.push(source);
        let scope = ScalarAnalysisContext::nested(&with, &from, None);
        let mut index = Self::analyze_definition(ast, context, &name, &target, &scope)?;
        if index.access_method() == "btree" {
            index.retain_ast_storage(ast, context)?;
        }
        Ok(index)
    }

    pub(crate) fn analyze_definition(
        ast: &AstIndex,
        context: &mut impl ParseContext,
        name: &FullName,
        target: &IndexTargetBinding,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Self, AnalysisError> {
        let keys = Self::elements_from_ast_in(ast.keys(), context, scope)?;
        let includes = Self::elements_from_ast_in(ast.includes(), context, scope)?;
        let predicate =
            SemScalarExpr::from_ast_predicate(ast.predicate(), context, scope, "WHERE")?;
        let mut index = Self::from_resolved(name, target, &keys, &includes, ast.unique());
        index = index.with_if_not_exists(ast.if_not_exists());
        index.set_predicate(predicate);
        index.nulls_not_distinct = ast.nulls_not_distinct();
        index.set_access_method(ast.access_method());
        index.tablespace = ast.tablespace().map(str::to_owned);
        if context.dialect() == Dialect::postgres() {
            index.bind_key_modifiers(ast, context)?;
        }
        index.applicable = index.validate_elements(context)?
            && index.predicate.as_ref().is_none_or(|value| {
                value
                    .get_type()
                    .is_some_and(|ty| ty.same_catalog_type(&PgBuiltInType::bool(), context))
            });
        if context.dialect() == Dialect::postgres()
            && let Some(temporary) = target.temporary_for_tablespace(context)
        {
            index.bind_tablespace(temporary, context)?;
        }
        Ok(index)
    }

    fn bind_key_modifiers(
        &mut self,
        ast: &AstIndex,
        context: &impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let unique_table = match self.target().table_id() {
            Some(id) if ast.unique() => context.get_table_by_id(id),
            _ => None,
        };
        for (syntax, key) in ast.keys().iter().zip(&mut self.key_columns.0) {
            key.nulls_first = syntax.nulls_first();
            key.options = IndexStorageParameter::from_ast_list(syntax.options())?.into();
            if !syntax.collation().is_empty()
                && let Ok(name) = FullName::from_ast_name(syntax.collation())
            {
                key.collation = Some(Box::new(context.lookup_collation(&name)));
                key.collation_id = if let Some(lookup) = key.collation.as_ref()
                    && let Some(name) = lookup.resolved_name()
                {
                    context.collation_id(name)
                } else {
                    None
                };
            }
            key.bind_operator_class(syntax, &self.access_method, context);
            if let Some((_, table)) = unique_table {
                let column = match key.element.column_name() {
                    Some(name) => table.get_column_def(name),
                    None => None,
                };
                self.nondefault_key_modifiers |=
                    Self::nondefault_key_modifiers(syntax, column, context)
                        || (!syntax.operator_class().is_empty()
                            && !key.has_default_class(&self.access_method, context));
            }
        }
        Ok(())
    }

    fn nondefault_key_modifiers(
        key: &AstIndexExpression,
        column: Option<&ColumnDefinition>,
        context: &impl ParseContext,
    ) -> bool {
        if key.descending() == Some(true)
            || key.nulls_first() == Some(true)
            || !key.options().is_empty()
        {
            return true;
        }
        if !key.collation().is_empty() {
            let Ok(name) = FullName::from_ast_name(key.collation()) else {
                return true;
            };
            let default = FullName::with_schema("pg_catalog", "default");
            let declared = match column {
                Some(column) => Self::declared_key_collation(column, context),
                None => None,
            };
            if context.lookup_collation(&name).resolved_name() != Some(declared.unwrap_or(&default))
            {
                return true;
            }
        }
        false
    }

    fn declared_key_collation<'a>(
        column: &'a ColumnDefinition,
        context: &'a impl ParseContext,
    ) -> Option<&'a FullName> {
        if let Some(lookup) = column.declaration_collation().lookup() {
            return lookup.resolved_name();
        }
        let mut ty = column.get_type()?;
        let mut seen = std::collections::HashSet::new();
        while let Some(definition) = ty.definition_from_catalog(context)
            && let Some(domain) = definition.as_domain()
        {
            if !seen.insert(ty) {
                return None;
            }
            if let Some(lookup) = domain.declaration_collation().lookup() {
                return lookup.resolved_name();
            }
            ty = domain.base_type()?;
        }
        None
    }

    pub(crate) fn from_ast_and_apply<TContext: ParseContext>(
        ast: &AstIndex,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let index = Self::from_ast(ast, &mut context)?;
        if index.is_applicable() {
            context = context.apply_create_index(&index)?;
        }
        Ok(AstAndContextPair::new(
            SemAst::create_index(&index),
            context,
        ))
    }
}

#[cfg(test)]
mod test_analyze_index_stmt {
    use crate::{
        ast::{Dialect, StatementNode},
        context::IndexInfoRead,
        names::{ColumnName, FullName},
        sem::{
            ColumnReferenceExpr, ParseContext, SemAst,
            create_index::{CreateIndex, IndexElement},
        },
        test_helpers,
        test_helpers::{
            TestParseContext, merge_views_column_definition as column_definition,
            public_analysis_statement as statement, source_span, test_context,
        },
    };

    #[rstest::rstest]
    fn analyze_index_stmt_composes_keys_and_applies_index(mut test_context: TestParseContext) {
        let columns = ["id", "name", "metadata"].map(column_definition);
        test_context.setup_table("items", &columns, &source_span());
        let syntax = test_helpers::index_statement().expect("index syntax");
        let (ast, context) = CreateIndex::from_ast_and_apply(&syntax, test_context)
            .expect("analyze index")
            .into_parts();

        let SemAst::CreateIndex(create_index) = ast else {
            panic!("expected create index ast");
        };

        assert_eq!(
            create_index.name,
            FullName::with_schema("public", "idx_items")
        );
        assert!(matches!(
            create_index.target().current_name(&context).unwrap().schema(),
            Some(schema) if schema.as_str() == "public"
        ));
        assert!(!create_index.unique);
        assert_eq!(create_index.key_columns.0.len(), 2);
        assert_eq!(create_index.include_columns.0.len(), 1);

        assert_eq!(context.create_indexes_len(), 1);
        let applied = context.last_create_index().expect("applied create index");
        assert_eq!(applied.name(), create_index.name());
    }
    #[test]
    fn materialized_index_binding_survives_catalog_layers_and_rename() -> testresult::TestResult {
        use crate::{sem::Kind, test_helpers::apply_ownership_sql};

        let context = test_helpers::schema(&[
            "CREATE TABLE public.items(id integer, payload integer)",
            "CREATE MATERIALIZED VIEW public.projection AS SELECT id, payload FROM public.items",
        ])?;
        let (statement, context) = apply_ownership_sql(
            context,
            "CREATE UNIQUE INDEX projection_id ON public.projection (id) INCLUDE (payload)",
        )?
        .into_parts();
        let SemAst::CreateIndex(index) = statement else {
            panic!("expected a retained index");
        };
        assert_eq!(index.target().kind(), Some(Kind::materialized_view()));
        assert_eq!(
            index.target().current_name(&context),
            Some(&test_helpers::name("projection"))
        );
        assert!(index.is_applicable());
        assert!(matches!(
            &index.key_columns.0[0].element,
            IndexElement::BoundColumn(binding)
                if matches!(binding.as_ref(), ColumnReferenceExpr::ViewColumn(_))
        ));

        let frozen = context.freeze();
        let context = apply_ownership_sql(
            test_helpers::child(&frozen),
            "ALTER INDEX public.projection_id RENAME TO projection_key",
        )?
        .into_context();
        let renamed = test_helpers::name("projection_key");
        let original = test_helpers::name("projection_id");
        assert!(context.get_index_impl(&original).is_none());
        let index = context.get_index_impl(&renamed).expect("renamed index");
        assert_eq!(
            index.target().current_name(&context),
            Some(&test_helpers::name("projection"))
        );
        let indexes = context.indexes_for_relation(index.target().current_name(&context).unwrap());
        assert_eq!(indexes.len(), 1);
        assert_eq!(indexes[0].name(), &renamed);
        assert!(index.is_unique());
        assert_eq!(
            index.key_column_names().collect::<Vec<_>>(),
            [&ColumnName::from("id")]
        );
        assert!(!index.has_expression_keys());
        assert!(frozen.get_index_impl(&original).is_some());
        Ok(())
    }

    #[test]
    fn explicit_indexes_on_partitioned_and_ordinary_tables_register_separately()
    -> testresult::TestResult {
        use crate::test_helpers::apply_ownership_sql;

        let context = test_helpers::schema(&[
            "CREATE TABLE public.parent(id integer) PARTITION BY RANGE (id)",
            "CREATE TABLE public.independent(id integer)",
            "CREATE INDEX parent_id ON public.parent (id)",
        ])?;
        let parent = context
            .get_index_impl(&test_helpers::name("parent_id"))
            .expect("explicit parent index");
        assert!(parent.target().is_partitioned());
        let independent = test_helpers::name("independent");
        assert!(context.indexes_for_relation(&independent).is_empty());

        let context = apply_ownership_sql(
            context,
            "CREATE INDEX independent_id ON public.independent (id)",
        )?
        .into_context();
        let indexes = context.indexes_for_relation(&independent);
        assert_eq!(indexes.len(), 1);
        assert_eq!(
            indexes[0].target().current_name(&context),
            Some(&independent)
        );
        assert!(!indexes[0].target().is_partitioned());
        Ok(())
    }

    #[test]
    fn ineligible_target_shadows_later_table() -> testresult::TestResult {
        use crate::{names::SchemaName, sem::Kind, test_helpers::apply_ownership_sql};

        let mut context = test_helpers::schema(&[
            "CREATE TABLE public.items(id integer)",
            "CREATE VIEW earlier.items AS SELECT id FROM public.items",
        ])?;
        context.set_search_path(&[SchemaName::from("earlier"), SchemaName::from("public")]);
        let (statement, context) =
            apply_ownership_sql(context, "CREATE INDEX items_id ON items (id)")?.into_parts();
        let SemAst::CreateIndex(index) = statement else {
            panic!("expected a retained index rejection");
        };
        assert_eq!(index.target().kind(), Some(Kind::view()));
        assert_eq!(
            index.target().current_name(&context),
            Some(&FullName::with_schema("earlier", "items"))
        );
        assert!(!index.is_applicable());
        assert!(context.get_index_impl(index.name()).is_none());
        assert_eq!(context.problems()[0].code(), "index_invalid_create_target");

        let context = apply_ownership_sql(context, "CREATE INDEX items_id ON public.items (id)")?
            .into_context();
        assert!(
            context
                .get_index_impl(&test_helpers::name("items_id"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn missing_include_retains_binding_without_applying_index() -> testresult::TestResult {
        let mut context = test_helpers::schema(&["CREATE TABLE public.items(id integer)"])?;
        let invalid = statement(
            "CREATE INDEX idx_items ON public.items (id) INCLUDE (missing)",
            Dialect::postgres(),
        );
        let StatementNode::Index(syntax) = invalid.node() else {
            panic!("expected index syntax");
        };
        context.begin_parameter_type_analysis();
        let result = CreateIndex::from_ast_inner(syntax, &mut context);
        let problems = context.analysis_state_mut().take_problems();
        let index = context.finish_analysis(result)?;
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].code(), "column_not_found_in_source");
        assert!(context.problems().is_empty());

        assert!(!index.is_applicable());
        let context = context.apply_create_index(&index)?;
        assert!(context.get_index_impl(index.name()).is_none());
        assert!(context.problems().is_empty());
        assert!(matches!(
            &index.include_columns.0[0].element,
            IndexElement::BoundColumn(binding)
                if matches!(binding.as_ref(), ColumnReferenceExpr::UndefinedColumn(name) if name == &ColumnName::from("missing"))
        ));

        let valid = statement(
            "CREATE INDEX idx_items ON public.items (id)",
            Dialect::postgres(),
        );
        let StatementNode::Index(syntax) = valid.node() else {
            panic!("expected index syntax");
        };
        let (_, context) = CreateIndex::from_ast_and_apply(syntax, context)?.into_parts();
        assert!(context.get_index_impl(index.name()).is_some());
        Ok(())
    }
    #[test]
    fn non_boolean_predicate_does_not_publish_index() -> testresult::TestResult {
        let context = test_helpers::schema(&["CREATE TABLE public.items(id integer)"])?;
        let statement = statement(
            "CREATE INDEX idx_items ON public.items (id) WHERE id",
            Dialect::postgres(),
        );
        let StatementNode::Index(syntax) = statement.node() else {
            panic!("expected index syntax");
        };
        let (ast, context) = CreateIndex::from_ast_and_apply(syntax, context)?.into_parts();
        let SemAst::CreateIndex(index) = ast else {
            panic!("expected retained index");
        };
        assert!(!index.is_applicable());
        assert!(context.get_index_impl(index.name()).is_none());
        assert_eq!(context.problems()[0].code(), "query_predicate_type");
        Ok(())
    }
}

impl CreateIndex {
    fn validate_elements(&self, context: &mut impl ParseContext) -> Result<bool, AnalysisError> {
        let mut validation = IndexValidation {
            context,
            valid: true,
            illegal: self
                .include_columns
                .0
                .iter()
                .any(|item| item.element.is_expression()),
        };
        for entry in self.key_columns.0.iter().chain(&self.include_columns.0) {
            if let IndexElement::BoundColumn(binding) = &entry.element {
                validation.valid &= binding.get_column_def().is_some();
                validation.illegal |= binding.system_column_reference().is_some();
            }
        }
        self.visit_references(&mut validation)?;
        let valid = validation.valid && !validation.illegal;
        if validation.illegal {
            context.report_analysis_problem(AnalysisProblem::index(&IndexProblem::target(
                self.name(),
                IndexProblemKind::InvalidExpression,
            )))?;
        }
        Ok(valid)
    }

    pub(crate) fn retain_ast_storage(
        &mut self,
        ast: &AstIndex,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        let parameters = IndexStorageParameter::from_ast_list(ast.options())?;
        for problem in IndexStorageChange::new(false, &parameters).evaluate_parameters(self) {
            self.applicable &= problem.is_warning();
            context.report_analysis_problem(AnalysisProblem::index(&problem))?;
        }
        Ok(())
    }
}

struct IndexValidation<'a, C> {
    context: &'a C,
    valid: bool,
    illegal: bool,
}

impl<C: ParseContext> SemanticVisitor for IndexValidation<'_, C> {
    fn enter_query(&mut self) {
        self.illegal = true;
    }

    fn walk_source_column_values(&self) -> bool {
        false
    }

    fn enter_expression(&mut self, value: &SemScalarExpr) -> Result<(), AnalysisError> {
        self.valid &= value.check_references_resolved();
        self.illegal |= value.system_column_reference().is_some()
            || value.is_window_or_set_returning_call(self.context)
            || matches!(value, SemScalarExpr::Grouping(_) | SemScalarExpr::Param(_));
        if let SemScalarExpr::FuncCall(call) = value {
            self.illegal |= call.is_aggregate(self.context);
        }
        Ok(())
    }
}
