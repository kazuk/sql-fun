//! Project retained view metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, related_references, retained_location, retained_locations, type_reference,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeViewAttributes,
    DescribeViewCheckOption, DescribeViewColumn, DescribeViewOption, DescribeViewQuery,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext,
        dependency::{DependencyIdentity, DependencyRegistration},
    },
    names::{ColumnName, FullName},
    sem::{CreateView, ViewCheckOption, ViewLike, ViewOption},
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
}

impl DescribeTarget for ViewTarget<'_> {
    type Attributes = DescribeViewAttributes;
    type Children = DescribeViewQuery;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        let Some(source) = self.definition.creation_location() else {
            return DescribeMetadata::NotRetained;
        };
        retained_location(source).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        retained_locations(self.definition.alter_statements(), |alteration| {
            retained_location(alteration.source_location()?)
        })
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
        let owner = if let Some(owner) = self.view.owner() {
            owner.name().or(owner.session_keyword()).map(str::to_owned)
        } else {
            None
        };
        Ok(DescribeMetadata::Present(DescribeViewAttributes::new(
            options, check, owner,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        // The existing query encoding omits nested output expressions (#1447).
        describe_query(self.catalog, self.view).map(DescribeMetadata::Partial)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let relation = DependencyIdentity::Relation(self.name.clone());
        let defaults = DependencyIdentity::ViewDefault(self.name.clone());
        related_references(
            self.catalog,
            &relation,
            self.catalog
                .dependency_targets(&relation)
                .iter()
                .chain(self.catalog.dependency_targets(&defaults)),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let relation = DependencyIdentity::Relation(self.name.clone());
        related_references(
            self.catalog,
            &relation,
            self.catalog
                .registered_dependents(&relation)
                .iter()
                .map(DependencyRegistration::dependent),
        )
    }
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
            Ok(DescribeViewColumn::new(
                column.column_name().as_ref().map(ColumnName::as_str),
                sql_type,
                column
                    .expression()
                    .map(::serde_json::to_value)
                    .transpose()?,
            ))
        })
        .collect::<Result<_, JsonRpcError>>()?;
    Ok(DescribeViewQuery::new(
        columns,
        ::serde_json::to_value(query)?,
    ))
}
