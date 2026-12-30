//! Project retained view metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, attachment_reference, privilege, reference, related_references,
        retained_location, retained_locations, table::replica_identity, type_reference,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMaterializedViewAttributes, DescribeMetadata, DescribeReference,
    DescribeViewAttributes, DescribeViewCheckOption, DescribeViewColumn, DescribeViewOption,
    DescribeViewQuery, ListObjectKind,
};
use ::sql_fun_sqlast::{
    ast::Dialect,
    catalog_objects::View,
    context::{
        BaseParseContext, NamedCatalogKind,
        dependency::{
            DependencyIdentity, DependencyRegistration, relation_rules, relation_triggers,
        },
    },
    names::{ColumnName, FullName},
    sem::{AlterView, SemScalarExpr, SourcePathWithSpan, ViewCheckOption, ViewOption},
};

pub(super) struct ViewTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    view: &'a View,
}

impl<'a> ViewTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        view: &'a View,
    ) -> Option<Self> {
        if view.is_materialized() {
            return None;
        }
        Some(Self {
            catalog,
            name,
            view,
        })
    }
    fn rule_references(&self) -> Result<Vec<DescribeReference>, JsonRpcError> {
        Ok(
            relation_rules(self.catalog, &DependencyIdentity::View(self.view.id()))
                .map_err(|_| JsonRpcError::describe_error(-32603, "could not resolve owned rules"))?
                .into_iter()
                .map(|rule| {
                    let identity = rule.identity();
                    attachment_reference(
                        NamedCatalogKind::Rule(self.name),
                        ListObjectKind::Rule,
                        identity.name(),
                    )
                })
                .collect(),
        )
    }

    fn trigger_references(&self) -> Result<Vec<DescribeReference>, JsonRpcError> {
        Ok(
            relation_triggers(self.catalog, &DependencyIdentity::View(self.view.id()))
                .map_err(|_| {
                    JsonRpcError::describe_error(-32603, "could not resolve owned triggers")
                })?
                .into_iter()
                .map(|trigger| {
                    let identity = trigger.identity();
                    attachment_reference(
                        NamedCatalogKind::Trigger(
                            if identity.relation().is_none()
                                && Dialect::from(self.catalog.metadata()) == Dialect::sqlite()
                            {
                                None
                            } else {
                                Some(self.name)
                            },
                        ),
                        ListObjectKind::Trigger,
                        identity.name(),
                    )
                })
                .collect(),
        )
    }
}

impl DescribeTarget for ViewTarget<'_> {
    type Attributes = DescribeViewAttributes;
    type Children = DescribeViewQuery;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        creation(self.view.creation_location())
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        alterations(self.view.alter_statements())
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let options = self
            .view
            .options()
            .expect("ordinary view")
            .iter()
            .map(view_option)
            .collect::<Result<_, _>>()?;
        let check = match self.view.check_option().expect("ordinary view") {
            ViewCheckOption::None => DescribeViewCheckOption::None,
            ViewCheckOption::Local => DescribeViewCheckOption::Local,
            ViewCheckOption::Cascaded => DescribeViewCheckOption::Cascaded,
        };
        let privilege_declarations = self
            .view
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        Ok(DescribeMetadata::Present(DescribeViewAttributes::new(
            options,
            check,
            view_owner(self.view),
            self.rule_references()?,
            self.trigger_references()?,
            privilege_declarations,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        describe_query(self.catalog, self.view).map(DescribeMetadata::Present)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        dependencies(self.catalog, self.view)
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        dependents(self.catalog, self.view)
    }
}

pub(super) struct MaterializedViewTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    view: &'a View,
}

impl<'a> MaterializedViewTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, view: &'a View) -> Option<Self> {
        if !view.is_materialized() {
            return None;
        }
        Some(Self { catalog, view })
    }
}

impl DescribeTarget for MaterializedViewTarget<'_> {
    type Attributes = DescribeMaterializedViewAttributes;
    type Children = DescribeViewQuery;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        creation(self.view.creation_location())
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        alterations(self.view.alter_statements())
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let definition = self.view;
        let method = if let Some(name) = definition.access_method() {
            reference(
                self.catalog,
                &DependencyIdentity::AccessMethod(name.to_owned()),
            )
        } else {
            None
        };
        let privileges = definition
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        Ok(DescribeMetadata::Present(
            DescribeMaterializedViewAttributes::new(
                definition
                    .materialized_if_not_exists()
                    .expect("materialized view"),
                method,
                view_owner(self.view),
                replica_identity(definition.replica_identity().expect("materialized view")),
                privileges,
            ),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        describe_query(self.catalog, self.view).map(DescribeMetadata::Present)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        dependencies(self.catalog, self.view)
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        dependents(self.catalog, self.view)
    }
}

fn creation(source: Option<&SourcePathWithSpan>) -> DescribeMetadata<DescribeLocation> {
    let Some(source) = source else {
        return DescribeMetadata::NotRetained;
    };
    retained_location(source).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
}

fn alterations(history: &[AlterView]) -> DescribeMetadata<Vec<DescribeLocation>> {
    retained_locations(history, |alteration| {
        retained_location(alteration.source_location()?)
    })
}

fn view_owner(view: &View) -> Option<String> {
    let owner = view.owner()?;
    owner.name().or(owner.session_keyword()).map(str::to_owned)
}

fn dependencies(
    catalog: &dyn BaseParseContext,
    view: &View,
) -> DescribeMetadata<Vec<DescribeReference>> {
    let relation = DependencyIdentity::View(view.id());
    let defaults = view
        .default_identities()
        .flat_map(|id| catalog.dependency_targets(&id));
    related_references(
        catalog,
        &relation,
        catalog.dependency_targets(&relation).iter().chain(defaults),
    )
}

fn dependents(
    catalog: &dyn BaseParseContext,
    view: &View,
) -> DescribeMetadata<Vec<DescribeReference>> {
    let relation = DependencyIdentity::View(view.id());
    related_references(
        catalog,
        &relation,
        catalog
            .registered_dependents(&relation)
            .iter()
            .chain(
                view.column_dependencies()
                    .flat_map(|id| catalog.registered_dependents(&id)),
            )
            .map(DependencyRegistration::dependent),
    )
}

fn view_option(option: &ViewOption) -> Result<DescribeViewOption, JsonRpcError> {
    Ok(DescribeViewOption::new(
        option.namespace(),
        option.name(),
        option.value().map(::serde_json::to_value).transpose()?,
    ))
}

// Both view kinds expose the same SQL query and result-column contract.
pub(super) fn describe_query(
    catalog: &dyn BaseParseContext,
    view: &View,
) -> Result<DescribeViewQuery, JsonRpcError> {
    let query = view.query();
    let columns = query
        .result_columns()
        .columns()
        .map(|column| {
            let sql_type = column
                .col_type()
                .as_ref()
                .map(|value| type_reference(catalog, value, None));
            let name = column.column_name().as_ref();
            let default = if let Some(name) = name {
                view.column_default(name)
            } else {
                None
            };
            Ok(DescribeViewColumn::new(
                name.map(ColumnName::as_str),
                sql_type,
                expression_definition(catalog, column.expression())?,
                expression_definition(catalog, default)?,
            ))
        })
        .collect::<Result<_, JsonRpcError>>()?;
    Ok(DescribeViewQuery::new(
        columns,
        ::serde_json::to_value(query.definition_in(catalog))?,
    ))
}

#[cfg(test)]
mod test_describe_query {
    use crate::{schema_cache::SchemaProject, session::describe_object::view::describe_query};
    use ::sql_fun_sqlast::{
        PostgresDialect,
        context::{BaseContext, ViewInfoRead},
        names::FullName,
    };

    #[test]
    fn ordinary_and_materialized_views_share_the_query_projection() {
        let project = SchemaProject::new();
        let (args, metadata) = project.schema_environment();
        let base = BaseContext::new(&args, &metadata).unwrap().into();
        let dump = project.schema(
            "view.sql",
            "CREATE VIEW a AS SELECT 1 AS n UNION ALL SELECT 2 AS n;
             CREATE MATERIALIZED VIEW b AS SELECT 1 AS n UNION ALL SELECT 2 AS n;",
        );
        let parsed =
            PostgresDialect::parse_schema_file(&dump, &base, &mut None, &args, &metadata).unwrap();
        let catalog = parsed.base_context();
        let a = catalog
            .get_view_impl(&FullName::with_schema("public", "a"))
            .unwrap();
        let b = catalog
            .get_view_impl(&FullName::with_schema("public", "b"))
            .unwrap();
        assert!(b.is_materialized());
        let (Ok(ordinary), Ok(materialized)) =
            (describe_query(catalog, a), describe_query(catalog, b))
        else {
            panic!("expected query descriptions for both view kinds");
        };
        assert_eq!(ordinary.query(), materialized.query());
        assert_eq!(
            materialized.query()["Query"]["body"]["Set"]["right"]["Query"]["body"]["Simple"]["result_columns"]
                [0]["expression"]["Const"]["Integer"],
            2,
        );
    }
}

fn expression_definition(
    catalog: &dyn BaseParseContext,
    expression: Option<&SemScalarExpr>,
) -> Result<Option<::serde_json::Value>, ::serde_json::Error> {
    expression
        .map(|value| ::serde_json::to_value(value.definition_in(catalog)))
        .transpose()
}
