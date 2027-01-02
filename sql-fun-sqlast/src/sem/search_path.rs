pub(crate) use crate::context::{
    expand_operator_search_path, expand_relation_search_path, expand_search_path_inst,
    search_schemas,
};

use crate::{
    context::{BaseParseContext, ParseContext},
    names::{FullName, SchemaName},
};

/// Select an existing schema for a PostgreSQL declaration.
pub(crate) fn postgres_creation_schema(
    context: &impl BaseParseContext,
    requested: Option<&SchemaName>,
) -> Option<SchemaName> {
    let exists = |schema: &SchemaName| {
        matches!(
            schema.as_str(),
            "public" | "pg_catalog" | "information_schema"
        ) || context.schema_definition(schema.as_str()).is_some()
    };

    if let Some(schema) = requested {
        if exists(schema) {
            Some(schema.clone())
        } else {
            None
        }
    } else {
        context
            .get_search_path()
            .iter()
            .find(|schema| exists(schema))
            .cloned()
    }
}

/// SQLite DDL searches temp, main, then the catalog's attached schemas.
pub(crate) fn sqlite_ddl_search_schemas(context: &impl ParseContext) -> Vec<SchemaName> {
    let mut schemas = vec![SchemaName::from("temp"), SchemaName::from("main")];
    for schema in context.get_search_path() {
        if !schemas
            .iter()
            .any(|existing| existing.as_str().eq_ignore_ascii_case(schema.as_str()))
        {
            schemas.push(schema.clone());
        }
    }
    schemas
}

/// Failure to select the local database namespace.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum DatabaseNameError<'a> {
    #[error("invalid qualified name")]
    InvalidName,
    #[error("cross-database reference to related database {0} is not supported")]
    Related(&'a str),
    #[error("unknown database {0}")]
    Unknown(&'a str),
}

pub(crate) fn postgres_database<'a>(
    database: Option<&'a str>,
    context: &impl ParseContext,
) -> Result<(), DatabaseNameError<'a>> {
    let Some(database) = database else {
        return Ok(());
    };
    let metadata = context.metadata();
    if metadata.database_name() == Some(database) {
        Ok(())
    } else if metadata
        .related_database_names()
        .iter()
        .any(|name| name == database)
    {
        Err(DatabaseNameError::Related(database))
    } else {
        Err(DatabaseNameError::Unknown(database))
    }
}

pub(crate) fn postgres_local_name<'a>(
    parts: &'a [String],
    context: &impl ParseContext,
) -> Result<FullName, DatabaseNameError<'a>> {
    match parts {
        [local] => Ok(FullName::from_local_name(local)),
        [schema, local] => Ok(FullName::with_schema(schema, local)),
        [database, schema, local] => {
            postgres_database(Some(database), context)?;
            Ok(FullName::with_schema(schema, local))
        }
        _ => Err(DatabaseNameError::InvalidName),
    }
}
