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
    context::{
        BaseParseContext, NamedCatalogKind,
        dependency::{DependencyIdentity, DependencyRegistration},
    },
    names::{ColumnName, FullName},
    sem::{
        AlterView, CreateTableAs, CreateView, SemScalarExpr, SourcePathWithSpan, ViewCheckOption,
        ViewLike, ViewOption,
    },
};

pub(super) struct ViewTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    view: &'a ViewLike,
    definition: &'a CreateView,
}

impl<'a> ViewTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        view: &'a ViewLike,
    ) -> Option<Self> {
        Some(Self {
            catalog,
            name,
            view,
            definition: view.ordinary_definition()?,
        })
    }
    fn rule_references(&self) -> Vec<DescribeReference> {
        self.definition
            .rules()
            .resolve(self.catalog)
            .into_iter()
            .map(|rule| {
                let identity = rule.identity();
                attachment_reference(
                    NamedCatalogKind::Rule(self.name),
                    ListObjectKind::Rule,
                    identity.name(),
                )
            })
            .collect()
    }

    fn trigger_references(&self) -> Vec<DescribeReference> {
        self.definition
            .triggers()
            .resolve(self.catalog, self.name)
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
            .collect()
    }
}

impl DescribeTarget for ViewTarget<'_> {
    type Attributes = DescribeViewAttributes;
    type Children = DescribeViewQuery;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        creation(self.definition.creation_location())
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        alterations(self.definition.alter_statements())
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let options = self
            .definition
            .options()
            .iter()
            .map(view_option)
            .collect::<Result<_, _>>()?;
        let check = match self.definition.check_option() {
            ViewCheckOption::None => DescribeViewCheckOption::None,
            ViewCheckOption::Local => DescribeViewCheckOption::Local,
            ViewCheckOption::Cascaded => DescribeViewCheckOption::Cascaded,
        };
        let privilege_declarations = self
            .definition
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        Ok(DescribeMetadata::Present(DescribeViewAttributes::new(
            options,
            check,
            view_owner(self.view),
            self.rule_references(),
            self.trigger_references(),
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
    view: &'a ViewLike,
    definition: &'a CreateTableAs,
}

impl<'a> MaterializedViewTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, view: &'a ViewLike) -> Option<Self> {
        Some(Self {
            catalog,
            view,
            definition: view.materialized_definition()?,
        })
    }
}

impl DescribeTarget for MaterializedViewTarget<'_> {
    type Attributes = DescribeMaterializedViewAttributes;
    type Children = DescribeViewQuery;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        creation(self.definition.creation_location())
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        alterations(self.definition.alter_statements())
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let definition = self.definition;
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
                definition.if_not_exists(),
                method,
                view_owner(self.view),
                replica_identity(definition.replica_identity()),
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

fn view_owner(view: &ViewLike) -> Option<String> {
    let owner = view.owner()?;
    owner.name().or(owner.session_keyword()).map(str::to_owned)
}

fn dependencies(
    catalog: &dyn BaseParseContext,
    view: &ViewLike,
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
    view: &ViewLike,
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
    view: &ViewLike,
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
            let default = match (name, view.ordinary_definition()) {
                (Some(name), Some(view)) => view.column_default(name),
                _ => None,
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
    use crate::{
        schema_cache::test_helpers::SchemaProject, session::describe_object::view::describe_query,
    };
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
