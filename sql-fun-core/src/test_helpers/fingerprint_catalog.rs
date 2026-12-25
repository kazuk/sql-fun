use crate::{
    PlaceholderedSql,
    cte_catalog::{CteAlias, CteName, CteParameterCollection, ResolvedCteCatalog},
};
use ::indexmap::IndexMap;

pub(crate) fn fingerprint_catalog(ctes: &[(&str, &str)], definition: &str) -> ResolvedCteCatalog {
    let mut parameters = CteParameterCollection::default();
    let mut queries = IndexMap::new();
    for (alias, sql) in ctes {
        let query = PlaceholderedSql::from_query(sql);
        for (name, hints) in query.parameters() {
            parameters.push_query_parameter(&CteName::new(definition), name, hints);
        }
        queries.insert(CteAlias::new(alias), query);
    }
    ResolvedCteCatalog::new(&parameters, &queries)
}
