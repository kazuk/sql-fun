use std::collections::{BTreeMap, BTreeSet};

use ::anyhow::Context;
use ::sql_fun_client::{
    Collection, TcpJsonRpcClientAsync,
    payloads::{ContextHandle, ListObjectArgs, ListObjectKind, ObjectSummary},
};

use crate::{analysis::request_typed, list_object::parse_kind};

use crate::direct_sql::report::Case;

#[derive(Default)]
pub(super) struct Preconditions {
    declarations: BTreeMap<String, BTreeSet<String>>,
    kinds: BTreeMap<String, ListObjectKind>,
}

impl Preconditions {
    pub(super) fn add(&mut self, name: &str, ids: &[String]) -> Result<(), ::anyhow::Error> {
        if self.declarations.contains_key(name) {
            return Ok(());
        }
        ::anyhow::ensure!(!ids.is_empty(), "exists must contain a resource ID");
        for id in ids {
            let (prefix, _) = id
                .split_once(':')
                .filter(|(_, path)| !path.is_empty())
                .with_context(|| format!("expected a complete resource ID, got {id:?}"))?;
            let kind = parse_kind(prefix).map_err(::anyhow::Error::msg)?;
            self.kinds.insert(prefix.to_owned(), kind);
        }
        self.declarations
            .insert(name.to_owned(), ids.iter().cloned().collect());
        Ok(())
    }

    pub(super) async fn evaluate(
        &self,
        client: &mut TcpJsonRpcClientAsync,
        handle: &ContextHandle,
    ) -> BTreeMap<String, Case> {
        let mut listings = BTreeMap::new();
        for (prefix, kind) in &self.kinds {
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
                prefix.as_str(),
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
                for id in ids {
                    let (kind, _) = id.split_once(':').expect("validated resource ID");
                    match &listings[kind] {
                        Ok(found) if found.contains(id) => {}
                        Ok(_) => missing.push(id.as_str()),
                        Err(error) => {
                            errors.insert(kind, error);
                        }
                    }
                }
                let mut case = Case::new(&format!("precondition {name}"));
                if !errors.is_empty() {
                    for (kind, error) in errors {
                        case.append_error(&format!("cannot list {kind} objects: {error:#}"));
                    }
                } else if !missing.is_empty() {
                    case.set_failure_message(format!(
                        "Missing resource IDs:\n{}",
                        missing.join("\n")
                    ));
                }
                (name.clone(), case)
            })
            .collect()
    }
}
