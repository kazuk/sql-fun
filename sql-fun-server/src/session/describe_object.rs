//! Resolve catalog identities and dispatch to kind-specific description providers.

use crate::json_rpc::JsonRpcError;
use crate::session::{
    describe_resolution::{ResolvedTarget, resolve},
    facade::Session,
    resource_id::{ResourceKey, resource_name},
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        DescribeConstraintReference, DescribeDefinition, DescribeInlineForeignKeyReference,
        DescribeLocation, DescribeMetadata, DescribeObjectArgs, DescribeObjectReference,
        DescribeObjectResponse, DescribeReference, DescribeTableAttributes, DescribeTableChildren,
        DescribeTableColumn, DescribeTableConstraint, DescribeTableConstraintKind,
    },
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, GetSourcePathWithSpan, dependency::DependencyIdentity},
    names::FullName,
    sem::{Constraint, CreateTable, Kind},
};

/// Adapter for one exact resolved catalog object.
pub(super) trait DescribeTarget {
    fn creation(&self) -> DescribeMetadata<DescribeLocation>;
    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>>;
    fn definition(&self) -> DescribeDefinition;
    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>>;
    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>>;
}

impl Session<'_, '_> {
    pub(super) fn describe_object(
        &self,
        args: &DescribeObjectArgs,
    ) -> Result<DescribeObjectResponse, JsonRpcError> {
        let schema = self
            .context(args.context_handle())
            .ok_or(SqlFunServerApiError::InvalidContextHandle)?;
        describe(schema.base_context(), args.resource_id())
    }
}

fn describe(
    catalog: &dyn BaseParseContext,
    wire: &str,
) -> Result<DescribeObjectResponse, JsonRpcError> {
    let key = ResourceKey::parse(wire)
        .ok_or_else(|| JsonRpcError::describe_error(-32602, "invalid resource ID"))?;
    let resolved = resolve(catalog, &key)?;
    let adapter: Box<dyn DescribeTarget + '_> = match (&key, resolved) {
        (ResourceKey::Table(name), ResolvedTarget::Table(table)) => Box::new(TableTarget {
            catalog,
            name,
            table,
        }),
        _ => {
            return Err(JsonRpcError::describe_error(
                -32031,
                "description unavailable for resource kind",
            ));
        }
    };
    Ok(DescribeObjectResponse::new(
        wire,
        adapter.creation(),
        adapter.alterations(),
        adapter.definition(),
        adapter.dependencies(),
        adapter.dependents(),
    ))
}

struct TableTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    table: &'a CreateTable,
}

impl DescribeTarget for TableTarget<'_> {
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

    fn definition(&self) -> DescribeDefinition {
        DescribeDefinition::Table {
            attributes: DescribeMetadata::Present(DescribeTableAttributes {
                temporary: self.table.temporary(),
            }),
            children: DescribeMetadata::Present(DescribeTableChildren {
                columns: self
                    .table
                    .columns()
                    .filter_map(|column| {
                        Some(DescribeTableColumn {
                            name: column.name().as_ref()?.as_str().to_owned(),
                            sql_type: column.get_type().map(ToString::to_string),
                            not_null: column.is_not_null(),
                        })
                    })
                    .collect(),
                constraints: self
                    .table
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
                        DescribeTableConstraint {
                            name: name.to_owned(),
                            kind,
                        }
                    })
                    .collect(),
            }),
        }
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let relation = DependencyIdentity::Relation(self.name.clone());
        let constraints =
            self.table.named_constraints().into_iter().map(|(name, _)| {
                DependencyIdentity::Constraint(self.name.clone(), name.to_owned())
            });
        retained_subset(
            std::iter::once(relation)
                .chain(constraints)
                .flat_map(|identity| self.catalog.dependency_targets(&identity))
                .filter_map(|target| reference(self.catalog, target))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let relation = DependencyIdentity::Relation(self.name.clone());
        let constraints =
            self.table.named_constraints().into_iter().map(|(name, _)| {
                DependencyIdentity::Constraint(self.name.clone(), name.to_owned())
            });
        retained_subset(
            std::iter::once(relation)
                .chain(constraints)
                .flat_map(|identity| self.catalog.registered_dependents(&identity))
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}

fn location(statement: &impl GetSourcePathWithSpan) -> Option<DescribeLocation> {
    let path = statement.get_source_path().to_str()?;
    let span = statement.get_span();
    (!path.is_empty() && !span.is_empty())
        .then(|| DescribeLocation::new(path, span.offset(), span.offset() + span.len()))
}

fn retained_subset<T>(values: Vec<T>) -> DescribeMetadata<Vec<T>> {
    if values.is_empty() {
        DescribeMetadata::NotRetained
    } else {
        DescribeMetadata::Partial(values)
    }
}

fn reference(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<DescribeReference> {
    let (kind, name) = match identity {
        DependencyIdentity::Constraint(owner, name) => {
            return Some(DescribeReference::Constraint(
                DescribeConstraintReference::new(&format!("table:{}", resource_name(owner)), name),
            ));
        }
        DependencyIdentity::InlineForeignKey(owner, slot) => {
            return Some(DescribeReference::InlineForeignKey(
                DescribeInlineForeignKeyReference::new(
                    &format!("table:{}", resource_name(owner)),
                    *slot,
                ),
            ));
        }
        DependencyIdentity::Index(name) => ("index", name),
        DependencyIdentity::Relation(name) | DependencyIdentity::ViewDefault(name) => {
            let kind = match catalog.object_kind(name)? {
                Kind::Table => "table",
                Kind::View => "view",
                Kind::MaterializedView => "materialized-view",
                Kind::Sequence => "sequence",
                Kind::Index => "index",
                Kind::CompositeType => "type",
            };
            (kind, name)
        }
    };
    Some(DescribeReference::Object(DescribeObjectReference::from(
        format!("{kind}:{}", resource_name(name)).as_str(),
    )))
}
