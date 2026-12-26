//! Project the retained index definition through the shared describe contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, reference, retained_location, retained_locations, retained_subset,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeIndexAttributes, DescribeIndexChildren, DescribeIndexElement, DescribeIndexEntry,
    DescribeIndexOrder, DescribeIndexSettings, DescribeIndexStatisticsTarget,
    DescribeIndexStorageValue, DescribeLocation, DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::{
    catalog_objects::Index,
    context::{BaseParseContext, dependency::DependencyIdentity},
    sem::{IndexElement, IndexElementWithOrder, IndexStorageValue, SortOrder},
};

pub(super) struct IndexTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    index: &'a Index,
}

impl<'a> IndexTarget<'a> {
    pub(super) const fn new(catalog: &'a dyn BaseParseContext, index: &'a Index) -> Self {
        Self { catalog, index }
    }

    fn relation(&self) -> Option<DependencyIdentity> {
        let target = self.index.target();
        if let Some(id) = target.table_id() {
            Some(DependencyIdentity::Table(id))
        } else {
            target.view_id().map(DependencyIdentity::View)
        }
    }
}

impl DescribeTarget for IndexTarget<'_> {
    type Attributes = DescribeIndexAttributes;
    type Children = DescribeIndexChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        let Some(source) = self.index.creation_location() else {
            return DescribeMetadata::NotRetained;
        };
        retained_location(source).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        let history = self.index.applied_alter_locations();
        if self.index.alter_history_complete() {
            retained_locations(history, retained_location)
        } else {
            retained_subset(history.iter().filter_map(retained_location).collect())
        }
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let relation = if let Some(identity) = self.relation()
            && let Some(relation) = reference(self.catalog, &identity)
        {
            DescribeMetadata::Present(relation)
        } else {
            DescribeMetadata::NotRetained
        };
        let owning_constraint = if let Some(name) = self.index.owning_constraint()
            && let Some(owner) = self.index.target().table_id()
        {
            reference(
                self.catalog,
                &DependencyIdentity::Constraint(owner, name.into()),
            )
        } else {
            None
        };
        let predicate = self
            .index
            .predicate()
            .map(|expr| ::serde_json::to_value(expr.definition_in(self.catalog)))
            .transpose()?;
        let storage_parameters = self
            .index
            .storage_parameters()
            .map(|(name, value)| (name.to_owned(), storage_value(value)))
            .collect();
        let settings = DescribeIndexSettings::new(
            self.index.access_method(),
            storage_parameters,
            self.index
                .statistics_targets()
                .map(|(column, target)| DescribeIndexStatisticsTarget::new(column, target))
                .collect(),
        );

        // Additional index modifiers are tracked in #547.
        Ok(DescribeMetadata::Partial(
            DescribeIndexAttributes::new(
                relation,
                self.index.is_unique(),
                self.index.is_deferrable(),
                owning_constraint,
                predicate,
                settings,
            )
            .with_partition_parent(match self.index.partition_parent() {
                Some(id) => reference(self.catalog, &DependencyIdentity::Index(*id)),
                None => None,
            }),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let keys = self
            .index
            .keys()
            .map(|value| entry(self.catalog, value))
            .collect::<Result<_, _>>()?;
        let includes = self
            .index
            .includes()
            .map(|value| entry(self.catalog, value))
            .collect::<Result<_, _>>()?;
        Ok(DescribeMetadata::Partial(DescribeIndexChildren::new(
            keys, includes,
        )))
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let identity = DependencyIdentity::Index(self.index.id());
        retained_subset(
            self.catalog
                .direct_dependencies(&identity)
                .iter()
                .filter_map(|edge| reference(self.catalog, edge.target()))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let identity = DependencyIdentity::Index(self.index.id());
        retained_subset(
            self.catalog
                .direct_dependents(&identity)
                .iter()
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}

pub(super) fn entry(
    catalog: &dyn BaseParseContext,
    value: &IndexElementWithOrder,
) -> Result<DescribeIndexEntry, JsonRpcError> {
    let element = match value.element() {
        IndexElement::ColumnName(name) => DescribeIndexElement::column_name(name.to_string()),
        IndexElement::BoundColumn(column) => DescribeIndexElement::bound_column(
            ::serde_json::to_value(column.definition_in(catalog))?,
        ),
        IndexElement::Expr(expression) => DescribeIndexElement::expression(::serde_json::to_value(
            expression.definition_in(catalog),
        )?),
    };
    let order = match value.order() {
        SortOrder::Asc => DescribeIndexOrder::asc(),
        SortOrder::Desc => DescribeIndexOrder::desc(),
    };
    Ok(DescribeIndexEntry::new(
        element,
        value.declared_name(),
        order,
    ))
}

fn storage_value(value: &IndexStorageValue) -> DescribeIndexStorageValue {
    match value {
        IndexStorageValue::Buffering(value) => DescribeIndexStorageValue::Buffering(value.clone()),
        IndexStorageValue::Integer(value) => DescribeIndexStorageValue::integer(*value),
        IndexStorageValue::Boolean(value) => DescribeIndexStorageValue::boolean(*value),
        IndexStorageValue::Real(value) => DescribeIndexStorageValue::real(*value),
    }
}
