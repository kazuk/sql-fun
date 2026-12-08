//! Parse snapshot declarations and select a node from the description response.

use crate::{
    analysis::request_typed,
    direct_sql::{expectation::Difference, report::Case, snapshot_difference::SnapshotChange},
};
use std::collections::BTreeSet;
use std::time::Instant;

use ::anyhow::Context;
use ::serde::Deserialize;
use ::serde_json::Value;
use ::serde_json_path::JsonPath;
use ::sql_fun_client::{
    TcpJsonRpcClientAsync,
    payloads::{ContextHandle, DescribeObjectArgs, DescribeObjectResponse},
};

#[derive(Deserialize)]
struct Declaration {
    name: String,
    resource_id: String,
    path: String,
    #[serde(deserialize_with = "Value::deserialize")]
    expected: Value,
}

pub(super) struct SchemaSnapshot {
    declaration: Declaration,
    selector: JsonPath,
}

impl SchemaSnapshot {
    pub(super) fn parse_all(values: Vec<Value>) -> Result<Vec<Self>, ::anyhow::Error> {
        let mut names = BTreeSet::new();
        values
            .into_iter()
            .enumerate()
            .map(|(index, value)| {
                let declaration: Declaration = ::serde_json::from_value(value)
                    .with_context(|| format!("invalid schema_snapshots[{index}]"))?;
                ::anyhow::ensure!(
                    !declaration.name.is_empty(),
                    "snapshot name must not be empty"
                );
                ::anyhow::ensure!(
                    !declaration.resource_id.is_empty(),
                    "snapshot {:?} resource_id must not be empty",
                    declaration.name
                );
                ::anyhow::ensure!(
                    names.insert(declaration.name.clone()),
                    "duplicate schema snapshot name {:?}",
                    declaration.name
                );
                let selector = JsonPath::parse(&declaration.path).with_context(|| {
                    format!("invalid JSONPath for snapshot {:?}", declaration.name)
                })?;
                Ok(Self {
                    declaration,
                    selector,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod test_parse_all {
    use crate::direct_sql::schema_snapshots::SchemaSnapshot;
    use ::serde_json::json;

    #[test]
    fn expected_is_required_and_accepts_null() -> ::testresult::TestResult {
        let mut declaration = json!({"name":"null","resource_id":"table:public.orders","path":"$"});
        assert!(SchemaSnapshot::parse_all(vec![declaration.clone()]).is_err());
        declaration["expected"] = json!(null);
        let snapshots = SchemaSnapshot::parse_all(vec![declaration])?;
        assert!(snapshots[0].expected().is_null());
        Ok(())
    }
}

impl SchemaSnapshot {
    fn case(&self) -> Case {
        Case::new(&self.declaration.name)
    }

    pub(super) fn setup_error(&self, error: &::anyhow::Error) -> Case {
        let mut case = self.case();
        case.append_error(&format!("{}\nschema setup: {error:#}", self.description()));
        case
    }

    pub(super) async fn evaluate(
        &self,
        client: &mut TcpJsonRpcClientAsync,
        handle: &ContextHandle,
    ) -> Case {
        let start = Instant::now();
        let mut case = self.case();
        match self.describe(client, handle).await {
            Ok(response) => {
                if let Some(problem) = self.compare(&response) {
                    case.set_failures(vec![Difference::snapshot(problem)]);
                }
            }
            Err(error) => case.append_error(&format!(
                "{}\ndescribe_object: {error:#}",
                self.description()
            )),
        }
        case.set_duration(start.elapsed());
        case
    }

    fn compare(&self, response: &Value) -> Option<SnapshotDifference> {
        let detail = match self.select(response) {
            Ok(actual) if actual == self.expected() => return None,
            Ok(actual) => {
                SnapshotMismatch::Values(SnapshotChange::between(self.expected(), actual))
            }
            Err(0) => SnapshotMismatch::Missing(self.expected().clone()),
            Err(count) => SnapshotMismatch::Multiple(count),
        };
        Some(SnapshotDifference {
            description: self.description(),
            detail,
        })
    }

    fn description(&self) -> String {
        format!(
            "Resource {}\nSelection {}",
            self.declaration.resource_id, self.declaration.path,
        )
    }

    const fn expected(&self) -> &Value {
        &self.declaration.expected
    }

    fn select<'a>(&self, response: &'a Value) -> Result<&'a Value, usize> {
        let matches = self.selector.query(response);
        let count = matches.len();
        matches.exactly_one().map_err(|_| count)
    }
}

#[cfg(test)]
mod test_select {
    use crate::direct_sql::schema_snapshots::SchemaSnapshot;
    use ::serde_json::json;

    #[test]
    fn distinguishes_matched_null_from_zero_and_multiple_matches() -> ::testresult::TestResult {
        let snapshots = SchemaSnapshot::parse_all(vec![
            json!({"name":"null","resource_id":"table:public.orders","path":"$.values[*]","expected":null}),
        ])?;
        let snapshot = &snapshots[0];
        let null = json!(null);
        assert_eq!(snapshot.select(&json!({"values":[null]})), Ok(&null));
        assert_eq!(snapshot.select(&json!({"values":[]})), Err(0));
        assert_eq!(snapshot.select(&json!({"values":[null,null]})), Err(2));
        Ok(())
    }
}

impl SchemaSnapshot {
    async fn describe(
        &self,
        client: &mut TcpJsonRpcClientAsync,
        handle: &ContextHandle,
    ) -> Result<Value, ::anyhow::Error> {
        let args = DescribeObjectArgs::new(handle, &self.declaration.resource_id);
        let result: DescribeObjectResponse =
            request_typed(client, "describe_object", &args).await?;
        Ok(::serde_json::to_value(result)?)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SnapshotDifference {
    description: String,
    detail: SnapshotMismatch,
}

#[derive(Debug, PartialEq, Eq)]
enum SnapshotMismatch {
    Missing(Value),
    Multiple(usize),
    Values(Vec<SnapshotChange>),
}

impl SnapshotDifference {
    pub(super) fn format(&self, color: bool) -> String {
        let detail = match &self.detail {
            SnapshotMismatch::Missing(expected) => {
                format!("Selection matched no nodes. Expected {expected}.")
            }
            SnapshotMismatch::Multiple(count) => format!(
                "Selection matched {count} nodes. Select exactly one value or its containing array."
            ),
            SnapshotMismatch::Values(changes) => {
                let mut message = "Within the selected value".to_owned();
                for change in changes {
                    message.push('\n');
                    message.push_str(&change.format(color));
                }
                message
            }
        };
        format!("{}\n{detail}", self.description)
    }
}
