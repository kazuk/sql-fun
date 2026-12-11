use crate::{
    context::{ParseContext as _, SchemaFileContext},
    names::SchemaName,
};

pub(crate) fn set_search_path(context: &mut SchemaFileContext, path: &[&str]) {
    let mut schemas = Vec::new();
    for schema in path {
        schemas.push(SchemaName::from(schema));
    }
    context.set_search_path(&schemas);
}
