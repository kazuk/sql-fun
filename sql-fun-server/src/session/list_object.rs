//! Project layer-local catalog identities into paged schema summaries.

use crate::session::{
    facade::Session,
    resource_id::{cast_id, name_order, named_resource_id, operator_id, resource_type, routine_id},
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{ListObjectArgs, ListObjectKind, ObjectSummary},
};
use ::sql_fun_sqlast::{
    ast::Dialect,
    context::{BaseParseContext, CastInfoRead, FrozenBaseContext, NamedCatalogKind},
    names::{FullName, SchemaName},
    sem::{FunctionParam, Kind, TypeReference},
};

impl Session<'_, '_> {
    pub(super) fn list_object(
        &mut self,
        args: &ListObjectArgs,
    ) -> Result<::serde_json::Value, SqlFunServerApiError> {
        let schema = self
            .context(args.context_handle())
            .ok_or(SqlFunServerApiError::InvalidContextHandle)?;
        let catalog = schema.base_context();
        let dialect = match catalog.get_args().sql_dialect(catalog.metadata()) {
            Ok(::sql_fun_core::SqlDialect::PostgreSQL) => Dialect::postgres(),
            #[cfg(feature = "sqlite")]
            Ok(::sql_fun_core::SqlDialect::SQLite) => Dialect::sqlite(),
            Err(error) => return Err(SqlFunServerApiError::new_unexpected(&error.to_string())),
        };
        let values = summaries(catalog, args, dialect);
        let handle = self.register_collection(values, Vec::len, |value| {
            ::serde_json::to_value(value).expect("summary contains only strings")
        })?;
        self.read_collection(&::sql_fun_server_api::payloads::ReadCollectionArgs::new(
            &handle, 0, None,
        ))
    }
}

fn summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    dialect: Dialect,
) -> Vec<ObjectSummary> {
    let mut summaries = Vec::new();
    named_summaries(catalog, args, dialect, &mut summaries);
    routine_summaries(catalog, args, dialect, &mut summaries);
    operator_summaries(catalog, args, &mut summaries);
    cast_summaries(catalog, args, &mut summaries);
    summaries.sort_by(|(left, left_summary), (right, right_summary)| {
        name_order(left)
            .cmp(&name_order(right))
            .then_with(|| left_summary.resource_id().cmp(right_summary.resource_id()))
    });
    summaries.dedup_by(|(_, left), (_, right)| left.resource_id() == right.resource_id());
    summaries.into_iter().map(|(_, summary)| summary).collect()
}

fn named_summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    dialect: Dialect,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_named_objects(&mut |kind_identity, name| {
        let kind = named_kind(kind_identity);
        if selected(args, kind, name) {
            let qualified_name = name.to_sql(dialect).unwrap_or_else(|_| name.to_string());
            let resource_id = named_resource_id(kind_identity, kind.resource_token(), name);
            summaries.push((
                name.clone(),
                ObjectSummary::new(qualified_name, String::new(), resource_id),
            ));
        }
    });
}

fn routine_summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    dialect: Dialect,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_routines(&mut |name, definition| {
        let kind = if definition.is_procedure() {
            ListObjectKind::Procedure
        } else if definition.is_aggregate() {
            ListObjectKind::Aggregate
        } else {
            ListObjectKind::Function
        };
        if !selected(args, kind, name) {
            return;
        }
        let qualified_name = name.to_sql(dialect).unwrap_or_else(|_| name.to_string());
        for overload in definition.overloads() {
            let params = overload.params();
            let display_hint = params
                .iter()
                .filter_map(FunctionParam::get_type)
                .map(|ty| display_type(ty, catalog))
                .collect::<Vec<_>>()
                .join(", ");
            summaries.push((
                name.clone(),
                ObjectSummary::new(
                    qualified_name.clone(),
                    format!("({display_hint})"),
                    routine_id(kind, name, params, overload.ret_type().as_ref(), catalog),
                ),
            ));
        }
    });
}

fn operator_summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_operators(&mut |name, left, right| {
        if selected(args, ListObjectKind::Operator, name) {
            let qualified_name = name.schema().map_or_else(
                || name.name().as_str().to_owned(),
                |schema| {
                    format!(
                        r#""{}".{}"#,
                        schema.as_str().replace('"', r#""""#),
                        name.name().as_str()
                    )
                },
            );
            let left = resource_type(left, catalog);
            let right = resource_type(right, catalog);
            summaries.push((
                name.clone(),
                ObjectSummary::new(
                    qualified_name,
                    format!("({left}, {right})"),
                    operator_id(name, &left, &right),
                ),
            ));
        }
    });
}

fn cast_summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    for source in catalog.local_cast_sources() {
        let Some(name) = catalog.type_reference_name(&source) else {
            continue;
        };
        if !selected(args, ListObjectKind::Cast, name) {
            continue;
        }
        for target in catalog.local_cast_targets(&source) {
            let source_key = resource_type(Some(&source), catalog);
            let target_key = resource_type(Some(&target), catalog);
            summaries.push((
                name.clone(),
                ObjectSummary::new(
                    format!(
                        "({} AS {})",
                        display_type(&source, catalog),
                        display_type(&target, catalog)
                    ),
                    String::new(),
                    cast_id(&source_key, &target_key),
                ),
            ));
        }
    }
}

const fn named_kind(kind: NamedCatalogKind<'_>) -> ListObjectKind {
    use ListObjectKind as Wire;
    match kind {
        NamedCatalogKind::Extension => Wire::Extension,
        NamedCatalogKind::ForeignDataWrapper => Wire::ForeignDataWrapper,
        NamedCatalogKind::ForeignServer => Wire::ForeignServer,
        NamedCatalogKind::AccessMethod => Wire::AccessMethod,
        NamedCatalogKind::TextSearchTemplate => Wire::TextSearchTemplate,
        NamedCatalogKind::TextSearchParser => Wire::TextSearchParser,
        NamedCatalogKind::TextSearchConfiguration => Wire::TextSearchConfiguration,
        NamedCatalogKind::TextSearchDictionary => Wire::TextSearchDictionary,
        NamedCatalogKind::Rule(..) => Wire::Rule,
        NamedCatalogKind::Trigger(..) => Wire::Trigger,
        NamedCatalogKind::OperatorClass(..) => Wire::OperatorClass,
        NamedCatalogKind::OperatorFamily(..) => Wire::OperatorFamily,
        NamedCatalogKind::Schema => Wire::Schema,
        NamedCatalogKind::Language => Wire::Language,
        NamedCatalogKind::Type | NamedCatalogKind::Relation(Kind::CompositeType) => Wire::Type,
        NamedCatalogKind::Relation(Kind::Table | Kind::ForeignTable) => Wire::Table,
        NamedCatalogKind::Relation(Kind::View) => Wire::View,
        NamedCatalogKind::Relation(Kind::MaterializedView) => Wire::MaterializedView,
        NamedCatalogKind::Relation(Kind::Sequence) => Wire::Sequence,
        NamedCatalogKind::Relation(Kind::Index) => Wire::Index,
    }
}

fn selected(args: &ListObjectArgs, kind: ListObjectKind, name: &FullName) -> bool {
    let local = name.name().as_str();
    let schema = if kind == ListObjectKind::Schema {
        Some(local)
    } else {
        name.schema().map(SchemaName::as_str)
    };
    (args.object_kinds().is_empty() || args.object_kinds().contains(&kind))
        && args
            .name_prefix()
            .is_none_or(|prefix| local.starts_with(prefix))
        && args
            .name_contains()
            .is_none_or(|needle| local.contains(needle))
        && args
            .schema()
            .is_none_or(|selected| schema == Some(selected))
}

fn display_type(reference: &TypeReference, catalog: &FrozenBaseContext) -> String {
    if let Some(name) = catalog.type_reference_name(reference) {
        let mut display = name.to_string();
        if reference.is_array() == Some(true) {
            display.push_str("[]");
        }
        display
    } else {
        reference.to_string()
    }
}
