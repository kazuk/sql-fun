use crate::{context::ParseContext, names::SchemaName};

pub(crate) fn set_search_path(context: &mut impl ParseContext, path: &[&str]) {
    let schemas: Vec<_> = path.iter().map(|name| SchemaName::from(name)).collect();
    context.set_search_path(&schemas);
}
