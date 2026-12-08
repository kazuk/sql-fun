//! Structural differences within a selected description value.

use ::serde_json::Value;
use ::similar::algorithms::{Capture, Replace, myers};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct SnapshotChange {
    path: String,
    expected: Option<Value>,
    actual: Option<Value>,
    array_context: Vec<(String, Value)>,
}

impl SnapshotChange {
    pub(super) fn between(expected: &Value, actual: &Value) -> Vec<Self> {
        let mut changes = Vec::new();
        Self::collect("$", Some(expected), Some(actual), &mut changes);
        changes
    }

    fn collect(
        path: &str,
        expected: Option<&Value>,
        actual: Option<&Value>,
        changes: &mut Vec<Self>,
    ) {
        if expected == actual {
            return;
        }
        match (expected, actual) {
            (Some(Value::Object(expected)), Some(Value::Object(actual))) => {
                for key in expected
                    .keys()
                    .chain(actual.keys().filter(|key| !expected.contains_key(*key)))
                {
                    Self::collect(
                        &format!("{path}[{}]", Value::String(key.clone())),
                        expected.get(key),
                        actual.get(key),
                        changes,
                    );
                }
            }
            (Some(Value::Array(expected)), Some(Value::Array(actual))) => {
                Self::collect_array(path, expected, actual, changes);
            }
            _ => changes.push(Self {
                path: path.to_owned(),
                expected: expected.cloned(),
                actual: actual.cloned(),
                array_context: Vec::new(),
            }),
        }
    }

    fn collect_array(path: &str, expected: &[Value], actual: &[Value], changes: &mut Vec<Self>) {
        let mut capture = Replace::new(Capture::new());
        let Ok(()) = myers::diff(
            &mut capture,
            expected,
            0..expected.len(),
            actual,
            0..actual.len(),
        );
        for operation in capture.into_inner().into_ops() {
            let (tag, old, new) = operation.as_tag_tuple();
            if tag == ::similar::DiffTag::Equal {
                continue;
            }
            let first_change = changes.len();
            let len = old.len().max(new.len());
            for offset in 0..len {
                let expected_index = old.clone().nth(offset);
                let actual_index = new.clone().nth(offset);
                let location = match (expected_index, actual_index) {
                    (Some(old), Some(new)) if old == new => format!("{path}[{old}]"),
                    (Some(_), Some(new)) => format!("{path}[{new}]"),
                    (Some(old), None) => format!("{path}[{old}] expected"),
                    (None, Some(new)) => format!("{path}[{new}] actual"),
                    (None, None) => unreachable!("nonempty edit"),
                };
                Self::collect(
                    &location,
                    expected_index.map(|index| &expected[index]),
                    actual_index.map(|index| &actual[index]),
                    changes,
                );
            }
            if let Some(change) = changes.get_mut(first_change) {
                for index in [new.start.checked_sub(1), Some(new.end)]
                    .into_iter()
                    .flatten()
                {
                    if let Some(value) = actual.get(index) {
                        change
                            .array_context
                            .push((format!("{path}[{index}]"), value.clone()));
                    }
                }
            }
        }
    }

    pub(super) fn format(&self, color: bool) -> String {
        let line = |sign: &str, label: &str, value: Option<&Value>, ansi: &str| {
            let value = value.map_or_else(|| "<missing>".to_owned(), Value::to_string);
            let text = format!("{sign} {label} {value}");
            if color {
                format!("\x1b[{ansi}m{text}\x1b[0m")
            } else {
                text
            }
        };
        let mut message = format!(
            "{}\n    {}\n    {}",
            self.path,
            line("-", "expected", self.expected.as_ref(), "31"),
            line("+", "actual", self.actual.as_ref(), "32"),
        );
        for (path, value) in &self.array_context {
            use std::fmt::Write;
            let _ = write!(message, "\n    nearby actual {path} {value}");
        }
        message
    }
}

#[cfg(test)]
mod tests {
    use crate::direct_sql::snapshot_difference::SnapshotChange;
    use ::serde_json::json;

    #[test]
    fn aligns_array_edits_and_distinguishes_missing_from_null() {
        let old = json!({"columns": ["id", "total"], "owner": null, "tags": ["a", "b", "c"]});
        let new = json!({"columns": ["id", "status", "total"], "note": null, "tags": ["a", "c"]});
        let changes = SnapshotChange::between(&old, &new);
        assert_eq!(changes.len(), 4);
        let text = changes
            .iter()
            .map(|change| change.format(false))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(
            "$[\"columns\"][1] actual\n    - expected <missing>\n    + actual \"status\""
        ));
        assert!(text.contains("$[\"owner\"]\n    - expected null\n    + actual <missing>"));
        assert!(
            text.contains("$[\"tags\"][1] expected\n    - expected \"b\"\n    + actual <missing>")
        );
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn renders_every_change_with_full_values_and_escaped_member_paths() {
        let old = json!({"deep": {"a.b": vec![json!(true); 24]}});
        let long = "new value ".repeat(100);
        let new = json!({"deep": {"a.b": vec![json!(long); 24]}});
        let changes = SnapshotChange::between(&old, &new);
        assert_eq!(changes.len(), 24);
        let last = changes[23].format(false);
        assert!(last.contains("$[\"deep\"][\"a.b\"][23]"));
        assert!(last.contains(&format!("+ actual {}", json!(long))));
        assert!(changes[23].format(true).contains('\x1b'));
    }
}
