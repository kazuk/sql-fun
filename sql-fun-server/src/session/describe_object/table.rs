use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{
            DescribeTarget, constraint_reference, index::entry, location, operator_reference,
            privilege::declaration, reference, retained_locations, retained_subset, type_reference,
        },
        resource_id::{named_resource_id, resource_name},
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeCheckConstraint, DescribeColumnDeclaration, DescribeColumnStatistics,
    DescribeExclusionConstraint, DescribeForeignKeyAction, DescribeForeignKeyActions,
    DescribeForeignKeyConstraint, DescribeForeignKeyMatch, DescribeForeignKeyOptions,
    DescribeGeneratedColumn, DescribeKeyConstraint, DescribeLocation, DescribeMetadata,
    DescribeNullabilityConstraint, DescribeReference, DescribeReplicaIdentity,
    DescribeTableAttributes, DescribeTableChildren, DescribeTableColumn, DescribeTableConstraint,
    DescribeTableConstraintKind, DescribeTableLinks, DescribeTablePartitioning,
    DescribeTableRowSecurity, DescribeTableStorage,
};
use ::sql_fun_sqlast::{
    ast::{Deferrability, Dialect, ForeignKeyAction, ForeignKeyMatchType, GeneratedColumnMode},
    catalog_objects::{ForeignTable, RelationDependencies, Table},
    context::{BaseParseContext, NamedCatalogKind, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName},
    sem::{
        CheckConstraint, ColumnConstraint, ColumnConstraintTrait, ColumnDefinition,
        ColumnNullabilityConstraint, Constraint, ExclusionConstraint, ForeignKeyConstraint,
        PrimaryKeyColumnConstraint, PrimaryKeyConstraint, ReplicaIdentity, SemScalarExpr, TableId,
        UniqueConstraint,
    },
};

pub(super) struct TableTarget<'a, C: ParseContext> {
    catalog: &'a C,
    name: &'a FullName,
    table: &'a Table,
}

impl<'a, C: ParseContext> TableTarget<'a, C> {
    pub(super) const fn new(catalog: &'a C, name: &'a FullName, table: &'a Table) -> Self {
        Self {
            catalog,
            name,
            table,
        }
    }
}

impl<C: ParseContext> DescribeTarget for TableTarget<'_, C> {
    type Attributes = DescribeTableAttributes;
    type Children = DescribeTableChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        location(self.table).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        retained_locations(self.table.alter_statements(), location)
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let owner = if let Some(owner) = self.table.owner() {
            owner.name().or(owner.session_keyword()).map(str::to_owned)
        } else {
            None
        };
        Ok(DescribeMetadata::Present(DescribeTableAttributes::new(
            self.table.temporary(),
            DescribeTablePartitioning::new(self.table.is_partitioned(), self.table.is_partition()),
            DescribeTableRowSecurity::new(
                self.table.row_security_enabled(),
                self.table.row_security_forced(),
            ),
            owner,
            DescribeTableStorage::new(
                self.table.clustered_on().map(str::to_owned),
                replica_identity(self.table.replica_identity()),
            ),
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Present(DescribeTableChildren::new(
            self.table
                .effective_columns(self.catalog)
                .columns()
                .filter_map(|column| column.name().as_ref().map(|name| (name, column)))
                .map(|(name, column)| describe_column(self.catalog, name, column))
                .collect::<Result<_, JsonRpcError>>()?,
            self.table
                .effective_constraints(self.catalog)
                .map_err(|_| {
                    JsonRpcError::describe_error(-32603, "could not bind partition constraints")
                })?
                .iter()
                .map(|constraint| self.constraint(constraint.name(), constraint))
                .collect::<Result<_, JsonRpcError>>()?,
            self.table
                .privilege_declarations()
                .iter()
                .map(declaration)
                .collect(),
            self.table
                .row_type_privilege_declarations()
                .iter()
                .map(declaration)
                .collect(),
            self.links()?,
        )))
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(targets) = self.catalog.table_dependency_targets(self.table.id()) else {
            return DescribeMetadata::NotRetained;
        };
        retained_subset(
            targets
                .iter()
                .filter_map(|target| reference(self.catalog, target))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        retained_subset(
            self.table
                .dependency_identities()
                .flat_map(|identity| self.catalog.registered_dependents(&identity))
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}

pub(super) struct ForeignTableTarget<'a, C: ParseContext> {
    catalog: &'a C,
    name: &'a FullName,
    table: &'a ForeignTable,
}

impl<'a, C: ParseContext> ForeignTableTarget<'a, C> {
    pub(super) const fn new(catalog: &'a C, name: &'a FullName, table: &'a ForeignTable) -> Self {
        Self {
            catalog,
            name,
            table,
        }
    }
}

impl<C: ParseContext> DescribeTarget for ForeignTableTarget<'_, C> {
    type Attributes = DescribeTableAttributes;
    type Children = DescribeTableChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        Ok(DescribeMetadata::NotRetained)
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let id = DependencyIdentity::ForeignTable(self.table.id());
        let links = DescribeTableLinks::new(
            vec![],
            vec![],
            trigger_ids(self.catalog, self.name, self.table)?,
            vec![],
            inheritance_ids(self.catalog, self.table.parents()),
            inheritance_ids(self.catalog, self.catalog.inheritance_children(&id)),
            None,
        )
        .with_partitions(
            match self.table.partition_parent() {
                Some(parent) => inheritance_ids(self.catalog, std::slice::from_ref(parent)).pop(),
                None => None,
            },
            vec![],
        );
        let columns = self
            .table
            .columns()
            .columns()
            .filter_map(|column| {
                column
                    .name()
                    .as_ref()
                    .map(|name| describe_column(self.catalog, name, column))
            })
            .collect::<Result<_, _>>()?;
        Ok(DescribeMetadata::Partial(DescribeTableChildren::new(
            columns,
            vec![],
            vec![],
            vec![],
            links,
        )))
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let id = DependencyIdentity::ForeignTable(self.table.id());
        retained_subset(
            self.catalog
                .dependency_targets(&id)
                .iter()
                .filter_map(|target| reference(self.catalog, target))
                .collect(),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let id = DependencyIdentity::ForeignTable(self.table.id());
        retained_subset(
            self.catalog
                .registered_dependents(&id)
                .iter()
                .filter_map(|edge| reference(self.catalog, edge.dependent()))
                .collect(),
        )
    }
}

const fn foreign_key_action(action: &ForeignKeyAction) -> DescribeForeignKeyAction {
    use self::DescribeForeignKeyAction as Wire;
    match action {
        ForeignKeyAction::NoAction => Wire::NoAction,
        ForeignKeyAction::Restrict => Wire::Restrict,
        ForeignKeyAction::SetNull => Wire::SetNull,
        ForeignKeyAction::SetDefault => Wire::SetDefault,
        ForeignKeyAction::Cascade => Wire::Cascade,
    }
}

fn expression(
    catalog: &dyn BaseParseContext,
    value: &SemScalarExpr,
) -> Result<::serde_json::Value, JsonRpcError> {
    ::serde_json::to_value(value.definition_in(catalog)).map_err(|error| {
        tracing::error!(%error, "could not serialize retained expression");
        JsonRpcError::describe_error(-32603, "could not serialize retained expression")
    })
}

fn column_declaration(
    catalog: &dyn BaseParseContext,
    column: &ColumnDefinition,
) -> Result<DescribeColumnDeclaration, JsonRpcError> {
    let mut identity_always = None;
    let mut generated = None;
    let mut collation = column.declaration_collation().lookup().map(|lookup| {
        lookup
            .resolved_name()
            .unwrap_or(lookup.requested())
            .to_string()
    });
    for constraint in column.constraints() {
        match constraint {
            ColumnConstraint::Identity(identity) => identity_always = Some(identity.is_always()),
            ColumnConstraint::Generated(definition) => {
                generated = Some(DescribeGeneratedColumn::new(
                    expression(catalog, definition.expression())?,
                    definition
                        .mode()
                        .map(|mode| *mode == GeneratedColumnMode::Stored),
                ));
            }
            ColumnConstraint::Collate(definition) if collation.is_none() => {
                collation = Some(definition.collation_name().to_owned());
            }
            _ => {}
        }
    }
    Ok(DescribeColumnDeclaration::new(
        column
            .default_expression()
            .map(|value| expression(catalog, value))
            .transpose()?,
        identity_always,
        generated,
        collation,
        DescribeColumnStatistics::new(
            column.statistics_target(),
            column.distinct_estimate(),
            column.inherited_distinct_estimate(),
        ),
    ))
}

trait DescribeNullabilityConstraintConversion {
    fn from_nullability(value: &ColumnNullabilityConstraint) -> Self;
}

impl DescribeNullabilityConstraintConversion for DescribeNullabilityConstraint {
    fn from_nullability(value: &ColumnNullabilityConstraint) -> Self {
        Self::new(
            value.column_name().to_string(),
            value.no_inherit(),
            value.is_validated(),
        )
    }
}

fn inline_constraints(
    catalog: &dyn BaseParseContext,
    column: &ColumnDefinition,
) -> Result<Vec<DescribeTableConstraint>, JsonRpcError> {
    use self::DescribeTableConstraintKind as Wire;
    let mut result = Vec::new();
    for (position, constraint) in column.constraints().iter().enumerate() {
        let (name, definition) = match constraint {
            ColumnConstraint::Check(check) => (
                check.name(),
                Wire::Check(DescribeCheckConstraint::new(
                    expression(catalog, check.expr())?,
                    check.no_inherit(),
                    check.enforced(),
                    None,
                )),
            ),
            ColumnConstraint::Nullability(value) => {
                let definition = DescribeNullabilityConstraint::from_nullability(value);
                let kind = if value.is_not_null() {
                    Wire::NotNull(definition)
                } else {
                    Wire::Null(definition)
                };
                (value.name(), kind)
            }
            ColumnConstraint::PrimaryKey(key) => (
                None,
                Wire::PrimaryKey(inline_primary_key(
                    key,
                    &column.constraints()[position + 1..],
                )),
            ),
            ColumnConstraint::Unique(key) => (
                None,
                Wire::Unique(DescribeKeyConstraint::new(
                    vec![key.column_name().to_string()],
                    None,
                    None,
                    None,
                    None,
                )),
            ),
            ColumnConstraint::ForeignKey(key) => (
                key.name(),
                Wire::ForeignKey(DescribeForeignKeyConstraint::new(
                    vec![key.column_name().to_string()],
                    table_resource_id(catalog, key.primary_key_table_id()),
                    key.primary_key_column().map(|name| vec![name.to_string()]),
                    key.supporting_index()
                        .map(|name| format!("index:{}", resource_name(name))),
                    DescribeForeignKeyActions::new(
                        key.delete_action().map(foreign_key_action),
                        key.update_action().map(foreign_key_action),
                        Vec::new(),
                    ),
                    foreign_options(
                        key.match_type(),
                        key.deferrability(),
                        Some(key.is_validated()),
                    ),
                    None,
                )),
            ),
            _ => continue,
        };
        result.push(DescribeTableConstraint::new(
            name.map(str::to_owned),
            definition,
        ));
    }
    Ok(result)
}

pub(super) fn replica_identity(value: &ReplicaIdentity) -> DescribeReplicaIdentity {
    match value {
        ReplicaIdentity::Default => DescribeReplicaIdentity::Default,
        ReplicaIdentity::Full => DescribeReplicaIdentity::Full,
        ReplicaIdentity::Nothing => DescribeReplicaIdentity::Nothing,
        ReplicaIdentity::UsingIndex(index) => DescribeReplicaIdentity::UsingIndex(
            index
                .as_deref()
                .map(|name| format!("index:{}", resource_name(name))),
        ),
    }
}

fn table_resource_id(catalog: &dyn BaseParseContext, table: Option<TableId>) -> Option<String> {
    let (name, _) = catalog.get_table_by_id(table?)?;
    Some(format!("table:{}", resource_name(name)))
}

fn describe_column(
    catalog: &dyn BaseParseContext,
    name: &ColumnName,
    column: &ColumnDefinition,
) -> Result<DescribeTableColumn, JsonRpcError> {
    Ok(DescribeTableColumn::new(
        name.as_str().to_owned(),
        column
            .get_type()
            .map(|data_type| type_reference(catalog, data_type, column.requested_type())),
        column.is_not_null(),
        column_declaration(catalog, column)?,
        inline_constraints(catalog, column)?,
    ))
}

trait DescribeCheckConstraintConversion: Sized {
    fn from_check(
        check: &CheckConstraint,
        catalog: &impl ParseContext,
    ) -> Result<Self, JsonRpcError>;
}

impl DescribeCheckConstraintConversion for DescribeCheckConstraint {
    fn from_check(
        check: &CheckConstraint,
        catalog: &impl ParseContext,
    ) -> Result<Self, JsonRpcError> {
        Ok(Self::new(
            expression(catalog, check.expression())?,
            check.no_inherit(),
            check.enforced(),
            Some(check.validated()),
        ))
    }
}

trait DescribeKeyConstraintConversion {
    fn from_primary_key(
        key: &PrimaryKeyConstraint,
        name: &str,
        target: &TableTarget<'_, impl ParseContext>,
    ) -> Self;

    fn from_unique(
        key: &UniqueConstraint,
        name: &str,
        target: &TableTarget<'_, impl ParseContext>,
    ) -> Self;
}

impl DescribeKeyConstraintConversion for DescribeKeyConstraint {
    fn from_primary_key(
        key: &PrimaryKeyConstraint,
        name: &str,
        target: &TableTarget<'_, impl ParseContext>,
    ) -> Self {
        Self::new(
            key.keys().map(ToString::to_string).collect(),
            Some(key.is_deferrable()),
            None,
            key.period_column().map(ToString::to_string),
            target.owned_index(name),
        )
    }

    fn from_unique(
        key: &UniqueConstraint,
        name: &str,
        target: &TableTarget<'_, impl ParseContext>,
    ) -> Self {
        Self::new(
            key.key_columns().iter().map(ToString::to_string).collect(),
            Some(key.is_deferrable()),
            None,
            key.period_column().map(ToString::to_string),
            target.owned_index(name),
        )
    }
}

trait DescribeExclusionConstraintConversion: Sized {
    fn from_exclusion(
        value: &ExclusionConstraint,
        catalog: &impl ParseContext,
    ) -> Result<Self, JsonRpcError>;
}

impl DescribeExclusionConstraintConversion for DescribeExclusionConstraint {
    fn from_exclusion(
        value: &ExclusionConstraint,
        catalog: &impl ParseContext,
    ) -> Result<Self, JsonRpcError> {
        let index = value
            .current_index(catalog)
            .ok_or_else(|| JsonRpcError::describe_error(-32603, "missing exclusion index"))?;
        let keys = index
            .keys()
            .map(|key| entry(catalog, key))
            .collect::<Result<_, _>>()?;
        let operators = value
            .operators()
            .map(|operator| match operator.identity() {
                Some(id) => operator_reference(catalog, id),
                None => None,
            })
            .collect();
        let owned = index
            .sql_name()
            .map(|name| format!("index:{}", resource_name(name)));
        Ok(Self::new(
            keys,
            operators,
            index.access_method(),
            index.is_deferrable(),
            value.initially_deferred(),
            owned,
            value.tablespace(),
        ))
    }
}

trait DescribeForeignKeyConstraintConversion {
    fn from_foreign_key(key: &ForeignKeyConstraint, catalog: &impl ParseContext) -> Self;
}

impl DescribeForeignKeyConstraintConversion for DescribeForeignKeyConstraint {
    fn from_foreign_key(key: &ForeignKeyConstraint, catalog: &impl ParseContext) -> Self {
        Self::new(
            key.source_columns()
                .iter()
                .map(ToString::to_string)
                .collect(),
            table_resource_id(catalog, key.target_table_id()),
            key.target_columns()
                .map(|columns| columns.iter().map(ToString::to_string).collect()),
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
            foreign_options(key.match_type(), key.deferrability(), key.validated()),
            if let Some(Some(constraint)) = key.temporal_key()
                && let Some(owner) = key.target_table_id()
            {
                constraint_reference(catalog, owner, constraint)
            } else {
                None
            },
        )
    }
}

impl<C: ParseContext> TableTarget<'_, C> {
    fn constraint(
        &self,
        name: &str,
        constraint: &Constraint,
    ) -> Result<DescribeTableConstraint, JsonRpcError> {
        use self::DescribeTableConstraintKind as Wire;
        let kind = match constraint {
            Constraint::Check(check) => {
                Wire::Check(DescribeCheckConstraint::from_check(check, self.catalog)?)
            }
            Constraint::NotNull(value, _) => {
                Wire::NotNull(DescribeNullabilityConstraint::from_nullability(value))
            }
            Constraint::PrimaryKey(key) => {
                Wire::PrimaryKey(DescribeKeyConstraint::from_primary_key(key, name, self))
            }
            Constraint::Exclusion(value) => Wire::Exclusion(
                DescribeExclusionConstraint::from_exclusion(value, self.catalog)?,
            ),
            Constraint::Unique(key) => {
                Wire::Unique(DescribeKeyConstraint::from_unique(key, name, self))
            }
            Constraint::Foreign(key) => Wire::ForeignKey(
                DescribeForeignKeyConstraint::from_foreign_key(key, self.catalog),
            ),
        };
        let name = if constraint.name().is_empty() {
            None
        } else {
            Some(constraint.name().to_owned())
        };
        Ok(DescribeTableConstraint::new(name, kind))
    }

    fn owned_index(&self, constraint: &str) -> Option<String> {
        self.catalog
            .indexes_for_relation(self.name)
            .into_iter()
            .find(|index| index.owning_constraint() == Some(constraint))
            .map(|index| format!("index:{}", resource_name(index.name())))
    }

    fn links(&self) -> Result<DescribeTableLinks, JsonRpcError> {
        let mut indexes: Vec<_> = self
            .catalog
            .indexes_for_relation(self.name)
            .into_iter()
            .filter_map(|index| index.sql_name())
            .map(|name| format!("index:{}", resource_name(name)))
            .collect();
        indexes.sort_unstable();
        let sequences = self
            .catalog
            .serial_sequences_for_table(self.table)
            .into_iter()
            .map(|sequence| format!("sequence:{}", resource_name(sequence.name())))
            .collect();

        let triggers = trigger_ids(self.catalog, self.name, self.table)?;
        let rules = self
            .table
            .owned_rules(self.catalog)
            .map_err(|_| JsonRpcError::describe_error(-32603, "could not resolve owned rules"))?
            .into_iter()
            .map(|rule| {
                named_resource_id(
                    NamedCatalogKind::Rule(self.name),
                    "rule",
                    rule.identity().name(),
                )
            })
            .collect();
        let parents = if self.table.is_partition() {
            Vec::new()
        } else {
            inheritance_ids(self.catalog, self.table.parents())
        };
        let children = self
            .catalog
            .inheritance_children(&DependencyIdentity::Table(self.table.id()));
        let ty = self
            .table
            .of_type()
            .map(|ty| type_reference(self.catalog, ty, None));
        Ok(DescribeTableLinks::new(
            indexes,
            sequences,
            triggers,
            rules,
            parents,
            inheritance_ids(self.catalog, children),
            ty,
        )
        .with_partitions(
            if self.table.is_partition() {
                inheritance_ids(self.catalog, self.table.parents()).pop()
            } else {
                None
            },
            inheritance_ids(
                self.catalog,
                self.catalog
                    .partition_children(&DependencyIdentity::Table(self.table.id())),
            ),
        ))
    }
}

fn trigger_ids(
    catalog: &impl ParseContext,
    owner: &FullName,
    identity: &impl RelationDependencies,
) -> Result<Vec<String>, JsonRpcError> {
    let sqlite = Dialect::from(catalog.metadata()) == Dialect::sqlite();
    Ok(identity
        .owned_triggers(catalog)
        .map_err(|_| JsonRpcError::describe_error(-32603, "could not resolve owned triggers"))?
        .into_iter()
        .map(|trigger| {
            named_resource_id(
                NamedCatalogKind::Trigger(if sqlite { None } else { Some(owner) }),
                "trigger",
                trigger.identity().name(),
            )
        })
        .collect())
}
fn inheritance_ids(
    catalog: &dyn BaseParseContext,
    identities: &[DependencyIdentity],
) -> Vec<String> {
    identities
        .iter()
        .filter_map(|id| match reference(catalog, id)? {
            DescribeReference::Object(object) => Some(object.resource_id().to_owned()),
            _ => None,
        })
        .collect()
}

fn foreign_options(
    match_type: Option<&ForeignKeyMatchType>,
    deferrability: Option<&Deferrability>,
    validated: Option<bool>,
) -> DescribeForeignKeyOptions {
    DescribeForeignKeyOptions::new(
        match_type.map(|mode| match mode {
            ForeignKeyMatchType::Simple => DescribeForeignKeyMatch::Simple,
            ForeignKeyMatchType::Full => DescribeForeignKeyMatch::Full,
            ForeignKeyMatchType::Partial => DescribeForeignKeyMatch::Partial,
        }),
        deferrability.map(Deferrability::is_deferrable),
        deferrability.map(Deferrability::is_initially_deferred),
        validated,
    )
}

fn inline_primary_key(
    key: &PrimaryKeyColumnConstraint,
    following: &[ColumnConstraint],
) -> DescribeKeyConstraint {
    // Deferrable represents only DEFERRABLE keys. Its bool records initial timing.
    // PostgreSQL can also retain the attributes as adjacent column constraints.
    let (mut deferrable, mut initially_deferred) = match key.deferrability() {
        Some(value) => (Some(true), Some(value.is_initially_deferred())),
        None => (None, None),
    };
    for attribute in following {
        match attribute {
            ColumnConstraint::AttrDeferrability(value) => {
                deferrable = Some(value.is_deferrable());
            }
            ColumnConstraint::AttrDeferred(_) => initially_deferred = Some(true),
            ColumnConstraint::AttrImmediate(_) => initially_deferred = Some(false),
            _ => break,
        }
    }
    DescribeKeyConstraint::new(
        vec![key.column_name().to_string()],
        deferrable,
        initially_deferred,
        None,
        None,
    )
}

#[cfg(test)]
mod tests {
    use crate::session::describe_object::table::inline_primary_key;
    use ::sql_fun_sqlast::{
        ast::Deferrable,
        names::{ColumnName, FullName, TableName},
        sem::{AttrDeferrabilityColumnConstraint, ColumnConstraint, PrimaryKeyColumnConstraint},
    };

    #[test]
    fn inline_primary_key_preserves_retained_initial_timing() {
        let table = TableName::from(FullName::with_schema("public", "items"));
        let column = ColumnName::from("id");
        for (retained, expected) in [
            (None, (None, None)),
            (Some(Deferrable::new(false)), (Some(true), Some(false))),
            (Some(Deferrable::new(true)), (Some(true), Some(true))),
        ] {
            let key = PrimaryKeyColumnConstraint::new(&table, &column, None, retained);
            let description = inline_primary_key(&key, &[]);
            assert_eq!(
                (description.deferrable(), description.initially_deferred()),
                expected
            );
        }
    }
    #[test]
    fn inline_primary_key_preserves_explicit_not_deferrable() {
        let table = TableName::from(FullName::with_schema("public", "items"));
        let column = ColumnName::from("id");
        let key = PrimaryKeyColumnConstraint::new(&table, &column, None, None);
        let attribute = ColumnConstraint::attr_deferrability(
            AttrDeferrabilityColumnConstraint::new(&table, &column, false),
        );
        let description = inline_primary_key(&key, &[attribute]);
        assert_eq!(description.deferrable(), Some(false));
        assert_eq!(description.initially_deferred(), None);
    }
}
