use super::{DescribeTarget, location, reference, resource_name, retained_subset};
use ::sql_fun_server_api::payloads::{
    DescribeForeignKeyAction, DescribeForeignKeyActions, DescribeForeignKeyConstraint,
    DescribeKeyConstraint, DescribeLocation, DescribeMetadata, DescribeReference,
    DescribeTableAttributes, DescribeTableChildren, DescribeTableColumn, DescribeTableConstraint,
    DescribeTableConstraintKind, DescribeTypeReference,
};
use ::sql_fun_sqlast::{
    ast::ForeignKeyAction,
    context::BaseParseContext,
    names::FullName,
    sem::{Constraint, CreateTable, Kind},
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
        DescribeMetadata::Present(DescribeTableAttributes::new(
            self.table.temporary(),
            self.table.is_partitioned(),
            self.table.is_partition(),
            self.table.row_security_enabled(),
            self.table.row_security_forced(),
            self.table
                .owner()
                .and_then(|owner| owner.name().or_else(|| owner.session_keyword()))
                .map(str::to_owned),
        ))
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
                        Constraint::PrimaryKey(key) => {
                            Wire::PrimaryKey(DescribeKeyConstraint::new(
                                key.keys().iter().map(ToString::to_string).collect(),
                                key.is_deferrable(),
                                key.period_column().map(ToString::to_string),
                            ))
                        }
                        Constraint::Unique(key) => Wire::Unique(DescribeKeyConstraint::new(
                            key.key_columns().iter().map(ToString::to_string).collect(),
                            key.is_deferrable(),
                            key.period_column().map(ToString::to_string),
                        )),
                        Constraint::Foreign(key) => {
                            Wire::ForeignKey(DescribeForeignKeyConstraint::new(
                                key.source_columns()
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect(),
                                key.target_table()
                                    .map(|table| table.full_name())
                                    .filter(|name| {
                                        self.catalog.object_kind(name) == Some(Kind::Table)
                                    })
                                    .map(|name| format!("table:{}", resource_name(name))),
                                key.target_columns().map(|columns| {
                                    columns.iter().map(ToString::to_string).collect()
                                }),
                                key.supporting_index()
                                    .map(|name| format!("index:{}", resource_name(name))),
                                DescribeForeignKeyActions::new(
                                    key.delete_action().map(foreign_key_action),
                                    key.update_action().map(foreign_key_action),
                                    key.delete_columns()
                                        .iter()
                                        .map(ToString::to_string)
                                        .collect(),
                                ),
                            ))
                        }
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

fn foreign_key_action(action: &ForeignKeyAction) -> DescribeForeignKeyAction {
    use DescribeForeignKeyAction as Wire;
    match action {
        ForeignKeyAction::NoAction => Wire::NoAction,
        ForeignKeyAction::Restrict => Wire::Restrict,
        ForeignKeyAction::SetNull => Wire::SetNull,
        ForeignKeyAction::SetDefault => Wire::SetDefault,
        ForeignKeyAction::Cascade => Wire::Cascade,
    }
}
