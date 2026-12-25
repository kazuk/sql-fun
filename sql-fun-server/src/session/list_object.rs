//! Project layer-local catalog identities into paged schema summaries.

use crate::session::{
    facade::Session,
    resource_id::{
        cast_id, name_order, named_resource_id, operator_id, operator_name, resource_type,
        routine_id,
    },
};
use ::sql_fun_server_api::{
    SqlFunServerApiError,
    payloads::{ListObjectArgs, ListObjectKind, ObjectSummary},
};
use ::sql_fun_sqlast::{
    ast::Dialect,
    context::{BaseParseContext, CastInfoRead, FrozenBaseContext, ListingKind, NamedObjectQuery},
    names::{FullName, SchemaName},
    sem::{FunctionParam, TypeReference},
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
    let kinds = args
        .object_kinds()
        .iter()
        .filter_map(|kind| listing_kind(*kind))
        .collect::<Vec<_>>();
    let selection = if args.object_kinds().is_empty() {
        None
    } else {
        Some(kinds.as_slice())
    };
    let query = NamedObjectQuery::new(
        selection,
        args.schema(),
        args.name_prefix(),
        args.name_contains(),
    );
    for item in catalog.list_named_objects(&query) {
        let name = item.name();
        let kind = named_kind(item.kind().listing_kind());
        let qualified_name = name.to_sql(dialect).unwrap_or_else(|_| name.to_string());
        let resource_id = named_resource_id(item.kind(), kind.resource_token(), name);
        summaries.push((
            name.clone(),
            ObjectSummary::new(qualified_name, String::new(), resource_id),
        ));
    }
}
#[cfg(test)]
mod test_named_summaries {
    use crate::{schema_cache::test_helpers::SchemaProject, session::list_object::named_summaries};
    use ::sql_fun_server_api::payloads::{ListObjectArgs, ListObjectKind};
    use ::sql_fun_sqlast::{
        PostgresDialect,
        ast::Dialect,
        context::{BaseContext, TypeInfoRead},
        names::FullName,
    };

    #[test]
    fn type_listing_uses_current_local_bindings_before_pagination() {
        let project = SchemaProject::new();
        let (args, metadata) = project.schema_environment();
        let base = BaseContext::new(&args, &metadata).unwrap().into();
        let parent = project.schema(
            "parent.sql",
            "
            CREATE SCHEMA src;
            CREATE TYPE src.mood AS ENUM ('ok');
            CREATE TYPE public.retired AS ENUM ('old');
            CREATE TYPE public.shared AS ENUM ('old');
            CREATE TYPE public.untouched AS ENUM ('parent');",
        );
        let parent =
            PostgresDialect::parse_schema_file(&parent, &base, &mut None, &args, &metadata)
                .unwrap();
        let parent = parent.base_context();
        let child = project.schema(
            "child.sql",
            "
            ALTER SCHEMA src RENAME TO dst;
            ALTER TYPE public.shared ADD VALUE 'new';
            DROP TYPE public.retired;
            CREATE TYPE public.retired AS ENUM ('new');
            CREATE TYPE public.transient AS ENUM ('temporary');
            DROP TYPE public.transient;",
        );
        let child = PostgresDialect::parse_schema_file(&child, parent, &mut None, &args, &metadata)
            .unwrap();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let child = child.base_context();
        let shared = FullName::with_schema("public", "shared");
        assert_eq!(
            child.type_id_impl(&shared).unwrap(),
            parent.type_id_impl(&shared).unwrap()
        );
        assert_ne!(child.get_type_impl(&shared), parent.get_type_impl(&shared));
        let moved = FullName::with_schema("dst", "mood");
        let original = FullName::with_schema("src", "mood");
        let reused = FullName::with_schema("public", "retired");
        let old = parent.type_id_impl(&reused).unwrap();
        assert_eq!(
            child.type_id_impl(&moved).unwrap(),
            parent.type_id_impl(&original).unwrap()
        );
        assert_ne!(child.type_id_impl(&reused).unwrap(), old);
        assert!(child.type_name_impl(old).is_none());
        let filter = ListObjectArgs::new(
            String::from("fixture").into(),
            vec![ListObjectKind::Type],
            None,
            None,
            None,
        );
        for (catalog, expected) in [
            (child, vec!["dst.mood", "public.retired", "public.shared"]),
            (
                parent,
                vec![
                    "public.retired",
                    "public.shared",
                    "public.untouched",
                    "src.mood",
                ],
            ),
        ] {
            let mut listed = Vec::new();
            named_summaries(catalog, &filter, Dialect::postgres(), &mut listed);
            listed.sort_by(|(_, a), (_, b)| a.qualified_name().cmp(b.qualified_name()));
            assert_eq!(listed.len(), expected.len());
            for ((_, summary), name) in listed.iter().zip(expected) {
                let (schema, local) = name.split_once('.').unwrap();
                assert_eq!(summary.qualified_name(), format!(r#""{schema}"."{local}""#));
                assert_eq!(summary.resource_id(), format!("type:{name}"));
            }
        }
    }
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

#[cfg(test)]
mod test_routine_summaries {
    use crate::{
        schema_cache::test_helpers::SchemaProject, session::list_object::routine_summaries,
    };
    use ::sql_fun_server_api::payloads::{ListObjectArgs, ListObjectKind};
    use ::sql_fun_sqlast::{PostgresDialect, ast::Dialect, context::BaseContext};

    #[test]
    fn lists_each_local_signature_once_after_inherited_edits() {
        let project = SchemaProject::new();
        let (args, metadata) = project.schema_environment();
        let base = BaseContext::new(&args, &metadata).unwrap().into();
        let parent = project.schema(
            "parent.sql",
            "
            CREATE PROCEDURE public.p(integer) LANGUAGE sql AS 'SELECT 1';
            CREATE PROCEDURE public.p(integer, integer) LANGUAGE sql AS 'SELECT 2';
            CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1';
            CREATE FUNCTION public.f(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';",
        );
        let parent =
            PostgresDialect::parse_schema_file(&parent, &base, &mut None, &args, &metadata)
                .unwrap();
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.base_context();
        let child = project.schema(
            "child.sql",
            "
            ALTER PROCEDURE public.p(integer) RENAME TO q;
            DROP FUNCTION public.f(integer);
            CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 2';
            CREATE OR REPLACE FUNCTION public.f(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1';",
        );
        let child = PostgresDialect::parse_schema_file(&child, parent, &mut None, &args, &metadata)
            .unwrap();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        let filter = ListObjectArgs::new(
            String::from("fixture").into(),
            vec![ListObjectKind::Function, ListObjectKind::Procedure],
            None,
            None,
            None,
        );
        let functions = [
            "func:public.f:1:I!pg_catalog.int4:pg_catalog.int4",
            "func:public.f:2:I!pg_catalog.int4:I!pg_catalog.int4:pg_catalog.int4",
        ];
        for (catalog, expected) in [
            (
                child.base_context(),
                vec![
                    functions[0],
                    functions[1],
                    "proc:public.q:1:I!pg_catalog.int4:!",
                ],
            ),
            (
                parent,
                vec![
                    functions[0],
                    functions[1],
                    "proc:public.p:1:I!pg_catalog.int4:!",
                    "proc:public.p:2:I!pg_catalog.int4:I!pg_catalog.int4:!",
                ],
            ),
        ] {
            let mut listed = Vec::new();
            routine_summaries(catalog, &filter, Dialect::postgres(), &mut listed);
            listed.sort_by(|(_, a), (_, b)| a.resource_id().cmp(b.resource_id()));
            assert_eq!(
                listed
                    .iter()
                    .map(|(_, summary)| summary.resource_id())
                    .collect::<Vec<_>>(),
                expected
            );
            for (name, summary) in listed {
                assert_eq!(
                    summary.qualified_name(),
                    format!(r#""public"."{}""#, name.name().as_str())
                );
            }
        }
    }
}

fn operator_summaries(
    catalog: &FrozenBaseContext,
    args: &ListObjectArgs,
    summaries: &mut Vec<(FullName, ObjectSummary)>,
) {
    catalog.local_operators(&mut |name, left, right| {
        if selected(args, ListObjectKind::Operator, name) {
            let qualified_name = operator_name(name);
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

const fn listing_kind(kind: ListObjectKind) -> Option<ListingKind> {
    match kind {
        ListObjectKind::Extension => Some(ListingKind::Extension),
        ListObjectKind::ForeignDataWrapper => Some(ListingKind::ForeignDataWrapper),
        ListObjectKind::ForeignServer => Some(ListingKind::ForeignServer),
        ListObjectKind::AccessMethod => Some(ListingKind::AccessMethod),
        ListObjectKind::TextSearchTemplate => Some(ListingKind::TextSearchTemplate),
        ListObjectKind::TextSearchParser => Some(ListingKind::TextSearchParser),
        ListObjectKind::TextSearchConfiguration => Some(ListingKind::TextSearchConfiguration),
        ListObjectKind::TextSearchDictionary => Some(ListingKind::TextSearchDictionary),
        ListObjectKind::Rule => Some(ListingKind::Rule),
        ListObjectKind::Trigger => Some(ListingKind::Trigger),
        ListObjectKind::OperatorClass => Some(ListingKind::OperatorClass),
        ListObjectKind::OperatorFamily => Some(ListingKind::OperatorFamily),
        ListObjectKind::Schema => Some(ListingKind::Schema),
        ListObjectKind::Language => Some(ListingKind::Language),
        ListObjectKind::Type => Some(ListingKind::Type),
        ListObjectKind::Table => Some(ListingKind::Table),
        ListObjectKind::View => Some(ListingKind::View),
        ListObjectKind::MaterializedView => Some(ListingKind::MaterializedView),
        ListObjectKind::Sequence => Some(ListingKind::Sequence),
        ListObjectKind::Index => Some(ListingKind::Index),
        _ => None,
    }
}
const fn named_kind(kind: ListingKind) -> ListObjectKind {
    match kind {
        ListingKind::Extension => ListObjectKind::Extension,
        ListingKind::ForeignDataWrapper => ListObjectKind::ForeignDataWrapper,
        ListingKind::ForeignServer => ListObjectKind::ForeignServer,
        ListingKind::AccessMethod => ListObjectKind::AccessMethod,
        ListingKind::TextSearchTemplate => ListObjectKind::TextSearchTemplate,
        ListingKind::TextSearchParser => ListObjectKind::TextSearchParser,
        ListingKind::TextSearchConfiguration => ListObjectKind::TextSearchConfiguration,
        ListingKind::TextSearchDictionary => ListObjectKind::TextSearchDictionary,
        ListingKind::Rule => ListObjectKind::Rule,
        ListingKind::Trigger => ListObjectKind::Trigger,
        ListingKind::OperatorClass => ListObjectKind::OperatorClass,
        ListingKind::OperatorFamily => ListObjectKind::OperatorFamily,
        ListingKind::Schema => ListObjectKind::Schema,
        ListingKind::Language => ListObjectKind::Language,
        ListingKind::Type => ListObjectKind::Type,
        ListingKind::Table => ListObjectKind::Table,
        ListingKind::View => ListObjectKind::View,
        ListingKind::MaterializedView => ListObjectKind::MaterializedView,
        ListingKind::Sequence => ListObjectKind::Sequence,
        ListingKind::Index => ListObjectKind::Index,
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
