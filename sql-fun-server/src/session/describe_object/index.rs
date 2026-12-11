//! Project the retained index definition through the shared describe contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, reference, related_references},
};
use ::sql_fun_server_api::payloads::{
    DescribeIndexAttributes, DescribeIndexChildren, DescribeIndexElement, DescribeIndexEntry,
    DescribeIndexOrder, DescribeIndexSettings, DescribeIndexStatisticsTarget,
    DescribeIndexStorageValue, DescribeLocation, DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext,
        dependency::{DependencyIdentity, DependencyRegistration},
    },
    sem::{CreateIndex, IndexElement, IndexElementWithOrder, IndexStorageValue, SortOrder},
};

pub(super) struct IndexTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    index: &'a CreateIndex,
}

impl<'a> IndexTarget<'a> {
    pub(super) const fn new(catalog: &'a dyn BaseParseContext, index: &'a CreateIndex) -> Self {
        Self { catalog, index }
    }

    fn relation(&self) -> DependencyIdentity {
        DependencyIdentity::Relation(self.index.target().name().clone())
    }
}

impl DescribeTarget for IndexTarget<'_> {
    type Attributes = DescribeIndexAttributes;
    type Children = DescribeIndexChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        // Index provenance is tracked in #1507.
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let relation = match reference(self.catalog, &self.relation()) {
            Some(reference) => DescribeMetadata::Present(reference),
            None => DescribeMetadata::NotRetained,
        };
        let owning_constraint = if let Some((owner, name)) = self.index.owning_constraint() {
            reference(
                self.catalog,
                &DependencyIdentity::Constraint(owner.clone(), name.to_owned()),
            )
        } else {
            None
        };
        let predicate = self
            .index
            .predicate()
            .map(|expr| ::serde_json::to_value(expr.definition()))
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
        Ok(DescribeMetadata::Partial(DescribeIndexAttributes::new(
            relation,
            self.index.is_unique(),
            self.index.is_deferrable(),
            owning_constraint,
            predicate,
            settings,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let keys = self.index.keys().map(entry).collect::<Result<_, _>>()?;
        let includes = self.index.includes().map(entry).collect::<Result<_, _>>()?;
        Ok(DescribeMetadata::Partial(DescribeIndexChildren::new(
            keys, includes,
        )))
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let identity = DependencyIdentity::Index(self.index.name().clone());
        let relation = self.relation();
        related_references(
            self.catalog,
            &identity,
            std::iter::once(&relation).chain(self.catalog.dependency_targets(&identity)),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let identity = DependencyIdentity::Index(self.index.name().clone());
        related_references(
            self.catalog,
            &identity,
            self.catalog
                .registered_dependents(&identity)
                .iter()
                .map(DependencyRegistration::dependent),
        )
    }
}

fn entry(value: &IndexElementWithOrder) -> Result<DescribeIndexEntry, JsonRpcError> {
    let element = match value.element() {
        IndexElement::ColumnName(name) => DescribeIndexElement::ColumnName(name.to_string()),
        IndexElement::BoundColumn(column) => {
            DescribeIndexElement::BoundColumn(::serde_json::to_value(column.definition())?)
        }
        IndexElement::Expr(expression) => {
            DescribeIndexElement::Expression(::serde_json::to_value(expression.definition())?)
        }
    };
    let order = match value.order() {
        SortOrder::Asc => DescribeIndexOrder::Asc,
        SortOrder::Desc => DescribeIndexOrder::Desc,
    };
    Ok(DescribeIndexEntry::new(
        element,
        value.declared_name(),
        order,
    ))
}

const fn storage_value(value: &IndexStorageValue) -> DescribeIndexStorageValue {
    match value {
        IndexStorageValue::Integer(value) => DescribeIndexStorageValue::Integer(*value),
        IndexStorageValue::Boolean(value) => DescribeIndexStorageValue::Boolean(*value),
        IndexStorageValue::Real(value) => DescribeIndexStorageValue::Real(*value),
    }
}
