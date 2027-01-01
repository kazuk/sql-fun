use crate::{
    ast::Dialect,
    context::ObjectInfoRead,
    names::{FullName, OperatorName, SchemaName},
    sem::{SearchPathAssignment, SearchPathValue},
};

/// search path
pub trait SearchPathRead {
    /// SQL dialect used to expand the current search path.
    #[doc(hidden)]
    fn search_path_dialect(&self) -> Dialect;

    /// get search path
    fn get_search_path(&self) -> &[SchemaName];

    /// gets default schema.
    ///
    /// # Note
    ///
    /// returns first item of current search path
    fn get_default_schema(&self) -> Option<SchemaName>;
}

/// Update the active analysis search path.
pub trait SearchPathWrite: SearchPathRead + Sized {
    /// Apply a SQL search path assignment to subsequent statements in the current context.
    fn apply_search_path_assignment(mut self, assignment: &SearchPathAssignment) -> Self {
        if !assignment.is_local()
            && let SearchPathValue::Names(names) = assignment.value()
            && !names.iter().any(|name| name == "$user")
        {
            // Each argument is one name, even when it contains commas.
            let path: Vec<_> = names.iter().map(|name| SchemaName::from(name)).collect();
            self.set_search_path(&path);
        }
        self
    }

    /// Replace the search path for subsequent statements.
    fn set_search_path(&mut self, search_path: &[SchemaName]);
}

/// Look up an unqualified routine name in its effective search path.
/// Qualified names are looked up directly.
pub fn expand_search_path_inst<TContext, TResult, F>(
    context: &TContext,
    key: &FullName,
    getter: F,
) -> Option<TResult>
where
    TContext: SearchPathRead + ?Sized,
    F: Fn(&FullName) -> Option<TResult>,
{
    expand(context, key, getter, false, |_| false)
}

/// Relations use temporary schemas and share one name-shadowing domain.
pub(crate) fn expand_relation_search_path<TContext, TResult, F>(
    context: &TContext,
    key: &FullName,
    getter: F,
) -> Option<TResult>
where
    TContext: ObjectInfoRead + ?Sized,
    F: Fn(&FullName) -> Option<TResult>,
{
    expand(context, key, getter, true, |key| {
        context.object_kind(key).is_some()
    })
}

/// Types search temporary schemas, independently of relation-name occupancy.
pub(crate) fn expand_type_search_path<TContext, TResult, F>(
    context: &TContext,
    key: &FullName,
    getter: F,
) -> Option<TResult>
where
    TContext: SearchPathRead + ?Sized,
    F: Fn(&FullName) -> Option<TResult>,
{
    expand(context, key, getter, true, |_| false)
}

fn expand<TContext, TResult, F>(
    context: &TContext,
    key: &FullName,
    getter: F,
    temporary: bool,
    occupied: impl Fn(&FullName) -> bool,
) -> Option<TResult>
where
    TContext: SearchPathRead + ?Sized,
    F: Fn(&FullName) -> Option<TResult>,
{
    if key.schema().is_some() {
        return getter(key);
    }
    for schema in search_schemas(context, temporary) {
        let name = key.replace_schema(&schema);
        let result = getter(&name);
        if result.is_some() || occupied(&name) {
            return result;
        }
    }
    None
}

pub(crate) fn search_schemas(
    context: &(impl SearchPathRead + ?Sized),
    temporary: bool,
) -> Vec<SchemaName> {
    let postgres = context.search_path_dialect() == Dialect::postgres();
    let temp = SchemaName::from(if postgres { "pg_temp" } else { "temp" });
    let catalog = SchemaName::from("pg_catalog");
    let path = context.get_search_path();
    let mut schemas = Vec::new();
    if temporary && !path.contains(&temp) {
        schemas.push(temp.clone());
    }
    if postgres && !path.contains(&catalog) {
        schemas.push(catalog);
    }
    for schema in path {
        // PostgreSQL never searches the temporary schema for routines.
        if temporary || !postgres || schema != &temp {
            schemas.push(schema.clone());
        }
    }
    schemas
}

/// Operators share routine search-path rules; SQLite operator tokens are local.
pub(crate) fn expand_operator_search_path<TContext, TResult, F>(
    context: &TContext,
    name: &OperatorName,
    getter: F,
) -> Option<TResult>
where
    TContext: SearchPathRead + ?Sized,
    F: Fn(&OperatorName) -> Option<TResult>,
{
    operator_search_keys(context, name).iter().find_map(getter)
}

pub(crate) fn operator_search_keys(
    context: &(impl SearchPathRead + ?Sized),
    name: &OperatorName,
) -> Vec<OperatorName> {
    let Some(full_name) = name.full_name() else {
        return Vec::new();
    };
    if full_name.schema().is_some() || context.search_path_dialect() == Dialect::sqlite() {
        return vec![name.clone()];
    }
    search_schemas(context, false)
        .into_iter()
        .map(|schema| OperatorName::from_full_name(&full_name.replace_schema(&schema)))
        .collect()
}
