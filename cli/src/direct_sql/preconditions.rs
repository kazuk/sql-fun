use std::collections::{BTreeMap, BTreeSet};

use ::anyhow::Context;
use ::sql_fun_client::{
    Collection, TcpJsonRpcClientAsync,
    payloads::{ContextHandle, ListObjectArgs, ListObjectKind, ObjectSummary, decode_resource_id},
};

use crate::analysis::request_typed;

use crate::direct_sql::report::Case;

#[derive(Default)]
pub(super) struct Preconditions {
    declarations: BTreeMap<String, BTreeSet<(ListObjectKind, String)>>,
    kinds: BTreeSet<ListObjectKind>,
}

impl Preconditions {
    pub(super) fn add(&mut self, name: &str, ids: &[String]) -> Result<(), ::anyhow::Error> {
        if self.declarations.contains_key(name) {
            return Ok(());
        }
        ::anyhow::ensure!(!ids.is_empty(), "exists must contain a resource ID");
        let resources = ids
            .iter()
            .map(|id| {
                let resource = decode_resource_id(id)
                    .with_context(|| format!("expected a complete resource ID, got {id:?}"))?;
                Ok((resource.kind, id.clone()))
            })
            .collect::<Result<BTreeSet<_>, ::anyhow::Error>>()?;
        self.kinds.extend(resources.iter().map(|(kind, _)| *kind));
        self.declarations.insert(name.to_owned(), resources);
        Ok(())
    }

    pub(super) async fn evaluate(
        &self,
        client: &mut TcpJsonRpcClientAsync,
        handle: &ContextHandle,
    ) -> BTreeMap<String, Case> {
        let mut listings = BTreeMap::new();
        for kind in &self.kinds {
            let request = ListObjectArgs {
                context_handle: handle.clone(),
                object_kinds: vec![*kind],
                name_prefix: None,
                name_contains: None,
                schema: None,
            };
            let response: Result<Collection<ObjectSummary>, _> =
                request_typed(client, "list_object", &request).await;
            listings.insert(
                *kind,
                response.map(|collection| {
                    collection
                        .items()
                        .iter()
                        .map(|item| item.resource_id.clone())
                        .collect::<BTreeSet<_>>()
                }),
            );
        }
        self.declarations
            .iter()
            .map(|(name, ids)| {
                let mut missing = Vec::new();
                let mut errors = BTreeMap::new();
                for (kind, id) in ids {
                    match &listings[kind] {
                        Ok(found) if found.contains(id) => {}
                        Ok(_) => missing.push(id.as_str()),
                        Err(error) => {
                            errors.insert(kind, error);
                        }
                    }
                }
                let mut case = Case::new(&format!("precondition {name}"));
                if !missing.is_empty() {
                    missing.sort_unstable();
                    case.set_failure_message(format!(
                        "Missing resource IDs:\n{}",
                        missing.join("\n")
                    ));
                }
                for (kind, error) in errors {
                    case.append_error(&format!(
                        "cannot list {} objects: {error:#}",
                        kind.resource_token()
                    ));
                }
                (name.clone(), case)
            })
            .collect()
    }
}
