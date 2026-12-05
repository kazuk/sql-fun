//! Project layer-local catalog identities into paged schema summaries.

use crate::session::facade::Session;
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{
        ListObjectArgs, ListObjectKind, ObjectSummary, encode_resource_component,
        encode_resource_name,
    },
};
use ::sql_fun_sqlast::{
    ast::Dialect,
    context::{BaseParseContext, NamedCatalogKind},
    names::{CatalogName, FullName, SchemaName},
    sem::{FunctionParam, Kind, TypeReference},
};

impl Session<'_, '_> {
    pub(super) fn list_object(
        &mut self,
        args: &ListObjectArgs,
    ) -> Result<::serde_json::Value, SqlFunServerApiError> {
        let schema = self
            .context(&args.context_handle)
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
    catalog: &impl BaseParseContext,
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
            .then_with(|| left_summary.resource_id.cmp(&right_summary.resource_id))
    });
    summaries.dedup_by(|(_, left), (_, right)| left.resource_id == right.resource_id);
    summaries.into_iter().map(|(_, summary)| summary).collect()
}

fn named_summaries(
    catalog: &impl BaseParseContext,
    args: &ListObjectArgs,
    dialect: Dialect,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_named_objects(&mut |kind_identity, name| {
        let (kind, token) = named_kind(kind_identity);
        if selected(args, kind, name) {
            let qualified_name = name.to_sql(dialect).unwrap_or_else(|_| name.to_string());
            let resource_id = named_resource_id(kind_identity, token, name);
            summaries.push((
                name.clone(),
                ObjectSummary {
                    qualified_name,
                    display_hint: String::new(),
                    resource_id,
                },
            ));
        }
    });
}

fn routine_summaries(
    catalog: &impl BaseParseContext,
    args: &ListObjectArgs,
    dialect: Dialect,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_routines(&mut |name, definition| {
        let (kind, token) = if definition.is_procedure() {
            (ListObjectKind::Procedure, "proc")
        } else if definition.is_aggregate() {
            (ListObjectKind::Aggregate, "aggregate")
        } else {
            (ListObjectKind::Function, "func")
        };
        if !selected(args, kind, name) {
            return;
        }
        let qualified_name = name.to_sql(dialect).unwrap_or_else(|_| name.to_string());
        for overload in definition.overloads() {
            let params = overload.params();
            let mut fields = vec![
                token.to_owned(),
                resource_name(name),
                params.len().to_string(),
            ];
            fields.extend(params.iter().map(resource_parameter));
            fields.push(resource_type(overload.ret_type().as_ref()));
            let display_hint = params
                .iter()
                .filter_map(FunctionParam::get_type)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            summaries.push((
                name.clone(),
                ObjectSummary {
                    qualified_name: qualified_name.clone(),
                    display_hint: format!("({display_hint})"),
                    resource_id: fields.join(":"),
                },
            ));
        }
    });
}

fn operator_summaries(
    catalog: &impl BaseParseContext,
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
            let left = resource_type(left);
            let right = resource_type(right);
            summaries.push((
                name.clone(),
                ObjectSummary {
                    qualified_name,
                    display_hint: format!("({left}, {right})"),
                    resource_id: format!("operator:{}:{left}:{right}", resource_name(name)),
                },
            ));
        }
    });
}

fn cast_summaries(
    catalog: &impl BaseParseContext,
    args: &ListObjectArgs,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    for source in catalog.local_cast_sources() {
        let Some(name) = source.full_name() else {
            continue;
        };
        if !selected(args, ListObjectKind::Cast, name) {
            continue;
        }
        for target in catalog.local_cast_targets(&source) {
            let source_key = resource_type(Some(&source));
            let target_key = resource_type(Some(&target));
            summaries.push((
                name.clone(),
                ObjectSummary {
                    qualified_name: format!("({source} AS {target})"),
                    display_hint: String::new(),
                    resource_id: format!("cast:{source_key}:{target_key}"),
                },
            ));
        }
    }
}

const fn named_kind(kind: NamedCatalogKind<'_>) -> (ListObjectKind, &'static str) {
    use ListObjectKind as Wire;
    match kind {
        NamedCatalogKind::Extension => (Wire::Extension, "extension"),
        NamedCatalogKind::ForeignDataWrapper => (Wire::ForeignDataWrapper, "foreign-data-wrapper"),
        NamedCatalogKind::ForeignServer => (Wire::ForeignServer, "foreign-server"),
        NamedCatalogKind::AccessMethod => (Wire::AccessMethod, "access-method"),
        NamedCatalogKind::TextSearchTemplate => (Wire::TextSearchTemplate, "text-search-template"),
        NamedCatalogKind::TextSearchDictionary => {
            (Wire::TextSearchDictionary, "text-search-dictionary")
        }
        NamedCatalogKind::Rule(..) => (Wire::Rule, "rule"),
        NamedCatalogKind::Trigger(..) => (Wire::Trigger, "trigger"),
        NamedCatalogKind::OperatorClass(..) => (Wire::OperatorClass, "operator-class"),
        NamedCatalogKind::OperatorFamily(..) => (Wire::OperatorFamily, "operator-family"),
        NamedCatalogKind::Schema => (Wire::Schema, "schema"),
        NamedCatalogKind::Type | NamedCatalogKind::Relation(Kind::CompositeType) => {
            (Wire::Type, "type")
        }
        NamedCatalogKind::Relation(Kind::Table) => (Wire::Table, "table"),
        NamedCatalogKind::Relation(Kind::View) => (Wire::View, "view"),
        NamedCatalogKind::Relation(Kind::MaterializedView) => {
            (Wire::MaterializedView, "materialized-view")
        }
        NamedCatalogKind::Relation(Kind::Sequence) => (Wire::Sequence, "sequence"),
        NamedCatalogKind::Relation(Kind::Index) => (Wire::Index, "index"),
    }
}

fn named_resource_id(kind: NamedCatalogKind<'_>, token: &str, name: &FullName) -> String {
    match kind {
        NamedCatalogKind::Rule(parent) => format!(
            "{token}:{}:{}",
            resource_name(parent),
            encode_resource_component(name.name().as_str())
        ),
        NamedCatalogKind::Trigger(parent) => {
            let parent = parent.map_or_else(|| "!".to_owned(), resource_name);
            format!("{token}:{parent}:{}", resource_name(name))
        }
        NamedCatalogKind::OperatorClass(method) | NamedCatalogKind::OperatorFamily(method) => {
            format!(
                "{token}:{}:{}",
                resource_name(name),
                encode_resource_component(method)
            )
        }
        _ => format!("{token}:{}", resource_name(name)),
    }
}

fn selected(args: &ListObjectArgs, kind: ListObjectKind, name: &FullName) -> bool {
    let local = name.name().as_str();
    let schema = if kind == ListObjectKind::Schema {
        Some(local)
    } else {
        name.schema().map(SchemaName::as_str)
    };
    (args.object_kinds.is_empty() || args.object_kinds.contains(&kind))
        && args
            .name_prefix
            .as_ref()
            .is_none_or(|prefix| local.starts_with(prefix))
        && args
            .name_contains
            .as_ref()
            .is_none_or(|needle| local.contains(needle))
        && args
            .schema
            .as_deref()
            .is_none_or(|selected| schema == Some(selected))
}

fn name_order(name: &FullName) -> (Option<&str>, Option<&str>, &str) {
    (
        name.catalog().map(CatalogName::as_str),
        name.schema().map(SchemaName::as_str),
        name.name().as_str(),
    )
}

fn resource_name(name: &FullName) -> String {
    let (catalog, schema, local) = name_order(name);
    encode_resource_name(catalog, schema, local)
}

fn resource_parameter(parameter: &FunctionParam) -> String {
    let mode = match parameter {
        FunctionParam::In(_) => "I",
        FunctionParam::Out(_) => "O",
        FunctionParam::InOut(_) => "B",
        FunctionParam::Variadic(_) => "V",
        FunctionParam::Table(_) => "T",
    };
    let default = if parameter.default_expression().is_some() {
        "D+"
    } else {
        ""
    };
    format!("{mode}{default}!{}", resource_type(parameter.get_type()))
}

fn resource_type(reference: Option<&TypeReference>) -> String {
    let Some(reference) = reference else {
        return "!".to_owned();
    };
    let mut name = match reference.full_name() {
        Some(name) => resource_name(name),
        // An anonymous return row is described by the encoded output parameters.
        None => "!record".to_owned(),
    };
    if reference.is_array() == Some(true) {
        name.push_str("[]");
    }
    name
}
