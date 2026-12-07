use super::{DescribeTarget, location, reference, resource_name, retained_subset};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTableAttributes,
    DescribeTableChildren, DescribeTableColumn, DescribeTableConstraint,
    DescribeTableConstraintKind, DescribeTypeReference,
};
use ::sql_fun_sqlast::{
    context::BaseParseContext,
    names::FullName,
    sem::{Constraint, CreateTable},
};

pub(super) struct TableTarget<'a> {
    pub(super) catalog: &'a dyn BaseParseContext,
    pub(super) name: &'a FullName,
    pub(super) table: &'a CreateTable,
}

impl DescribeTarget for TableTarget<'_> {
    type Attributes = DescribeTableAttributes;
    type Children = DescribeTableChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        location(self.table).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        let history = self.table.alter_statements();
        let locations: Vec<_> = history.iter().filter_map(location).collect();
        if history.len() == locations.len() {
            DescribeMetadata::Present(locations)
        } else {
            retained_subset(locations)
        }
    }

    fn attributes(&self) -> DescribeMetadata<Self::Attributes> {
        DescribeMetadata::Present(DescribeTableAttributes::new(self.table.temporary()))
    }

    fn children(&self) -> DescribeMetadata<Self::Children> {
        DescribeMetadata::Present(DescribeTableChildren::new(
            self.table
                .columns()
                .filter_map(|column| {
                    Some(DescribeTableColumn::new(
                        column.name().as_ref()?.as_str().to_owned(),
                        column.get_type().map(|data_type| {
                            let resource = data_type
                                .full_name()
                                .filter(|name| self.catalog.get_type_impl(name).is_some())
                                .map(|name| format!("type:{}", resource_name(name)));
                            DescribeTypeReference::new(
                                resource,
                                data_type.to_string(),
                                data_type.is_array(),
                                column
                                    .requested_type()
                                    .map(|declaration| declaration.arguments().to_vec()),
                            )
                        }),
                        column.is_not_null(),
                    ))
                })
                .collect(),
            self.table
                .named_constraints()
                .into_iter()
                .map(|(name, constraint)| {
                    use DescribeTableConstraintKind as Wire;
                    let kind = match constraint {
                        Constraint::Check(_) => Wire::Check,
                        Constraint::NotNull(..) => Wire::NotNull,
                        Constraint::PrimaryKey(_) => Wire::PrimaryKey,
                        Constraint::Unique(_) => Wire::Unique,
                        Constraint::Foreign(_) => Wire::ForeignKey,
                    };
                    DescribeTableConstraint::new(name.to_owned(), kind)
                })
                .collect(),
        ))
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        retained_subset(
            self.table
                .dependency_identities(self.name)
                .flat_map(|identity| self.catalog.dependency_targets(&identity))
                .filter_map(|target| reference(self.catalog, target))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        retained_subset(
            self.table
                .dependency_identities(self.name)
                .flat_map(|identity| self.catalog.registered_dependents(&identity))
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}
