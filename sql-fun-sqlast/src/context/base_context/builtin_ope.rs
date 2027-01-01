use crate::{
    TrieMap,
    catalog_objects::Operator,
    context::{
        base_context::deserialize_from_path, operator_info::OperatorIdentities, type_info::TypeMap,
    },
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, BinaryOperatorDefinition, OperatorId, OperatorIdentity, OperatorLinks,
        TypeReference, UnaryOperatorDefinition,
    },
};
use std::{collections::HashMap, path::Path};

#[derive(serde::Deserialize)]
struct BinaryOperatorTypeDecl {
    left: String,
    right: String,
    result: String,
    strict: bool,
    settings: Option<OperatorSettingsDecl>,
}

#[derive(serde::Deserialize)]
struct UnaryOperatorTypeDecl {
    input: String,
    result: String,
    strict: bool,
    settings: Option<OperatorSettingsDecl>,
}

#[derive(serde::Deserialize)]
struct OperatorSettingsDecl {
    #[serde(default, deserialize_with = "present_link")]
    restriction: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_link")]
    join: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_link")]
    join_arity: Option<Option<usize>>,
    #[serde(default, deserialize_with = "present_link")]
    commutator: Option<Option<CommutatorName>>,
    #[serde(default, deserialize_with = "present_link")]
    negator: Option<Option<String>>,
    hashes: Option<bool>,
    merges: Option<bool>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum CommutatorName {
    Qualified(String, String),
    Builtin(String),
}

impl CommutatorName {
    fn operator_name(&self) -> OperatorName {
        match self {
            Self::Qualified(schema, name) => OperatorName::from_parts(Some(schema), name),
            Self::Builtin(name) => OperatorName::from_parts(Some("pg_catalog"), name),
        }
    }
}

fn present_link<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(deserializer).map(Some)
}

impl OperatorSettingsDecl {
    fn resolve(
        &self,
        left: Option<&TypeReference>,
        right: &TypeReference,
        ids: &OperatorIdentities,
    ) -> Result<OperatorLinks, AnalysisError> {
        let (
            Some(commutator),
            Some(negator),
            Some(restriction),
            Some(join),
            Some(join_arity),
            Some(hashes),
            Some(merges),
        ) = (
            &self.commutator,
            &self.negator,
            &self.restriction,
            &self.join,
            self.join_arity,
            self.hashes,
            self.merges,
        )
        else {
            return AnalysisError::raise_unexpected_input("incomplete builtin operator settings");
        };
        let commutator = if let Some(name) = commutator {
            let Some(left) = left else {
                return AnalysisError::raise_unexpected_input(
                    "unary builtin operator has a commutator",
                );
            };
            Some(Self::bind(
                ids,
                OperatorIdentity::from_signature(
                    name.operator_name(),
                    Some(right.clone()),
                    left.clone(),
                ),
            )?)
        } else {
            None
        };
        let negator = if let Some(name) = negator {
            Some(Self::bind(
                ids,
                OperatorIdentity::builtin_signature(name, left.cloned(), right.clone()),
            )?)
        } else {
            None
        };
        let function = |name: &str| FullName::with_schema("pg_catalog", name);
        if join.is_some() != join_arity.is_some() {
            return AnalysisError::raise_unexpected_input(
                "inconsistent builtin operator join estimator",
            );
        }
        Ok(OperatorLinks::new(
            restriction.as_deref().map(|name| (function(name), 4)),
            join.as_deref()
                .zip(join_arity)
                .map(|(name, arity)| (function(name), arity)),
            commutator,
            negator,
            hashes,
            merges,
        ))
    }

    fn bind(
        ids: &OperatorIdentities,
        identity: OperatorIdentity,
    ) -> Result<OperatorId, AnalysisError> {
        if let Some(id) = ids.id(&identity) {
            Ok(id)
        } else {
            AnalysisError::raise_unexpected_input(&format!(
                "unbound builtin operator relationship: {identity:?}"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{
            base_context::builtin_ope::OperatorSettingsDecl, operator_info::OperatorIdentities,
        },
        sem::TypeReference,
    };

    #[rstest::rstest]
    #[case::missing_field("commutator", None, "incomplete builtin operator settings")]
    #[case::unbound_commutator("commutator", Some("%%"), "unbound builtin operator relationship")]
    #[case::unbound_negator("negator", Some("%%"), "unbound builtin operator relationship")]
    fn rejects_invalid_builtin_settings(
        #[case] field: &str,
        #[case] target: Option<&str>,
        #[case] message: &str,
    ) {
        let mut json = ::serde_json::json!({
            "commutator": null, "negator": null, "restriction": null, "join": null,
            "join_arity": null, "hashes": false, "merges": false
        });
        if let Some(target) = target {
            json[field] = ::serde_json::json!(target);
        } else {
            json.as_object_mut().unwrap().remove(field);
        }
        let decl: OperatorSettingsDecl = ::serde_json::from_value(json).unwrap();
        let result = std::panic::catch_unwind(|| {
            let integer = TypeReference::from_master_type_name("int4");
            decl.resolve(Some(&integer), &integer, &OperatorIdentities::default())
        });
        let panic = result.unwrap_err();
        assert!(panic.downcast_ref::<String>().unwrap().contains(message));
    }
}

/// Loads builtin operator definitions from the selected master files.
pub struct PgBuiltinOperators {}

impl PgBuiltinOperators {
    pub(super) fn load_binary<P>(
        path: P,
        types: &TypeMap,
        ids: &mut OperatorIdentities,
    ) -> Result<TrieMap<Operator>, AnalysisError>
    where
        P: AsRef<Path>,
    {
        let master_definitions: HashMap<String, Vec<BinaryOperatorTypeDecl>> =
            deserialize_from_path(path)?;

        for (name, overloads) in &master_definitions {
            let name = OperatorName::from_parts(Some("pg_catalog"), name);
            for overload in overloads {
                ids.insert(OperatorIdentity::bound(
                    &name,
                    Some(&types.bind_signature_type(&overload.left)),
                    &types.bind_signature_type(&overload.right),
                ));
            }
        }

        let mut master = TrieMap::new();
        for (k, v) in &master_definitions {
            let mut overloads = Vec::new();
            for overload in v {
                let left = types.bind_signature_type(&overload.left);
                let right = types.bind_signature_type(&overload.right);
                let result = types.bind_signature_type(&overload.result);
                let strict = overload.strict;
                let Some(settings) = &overload.settings else {
                    return AnalysisError::raise_unexpected_input(
                        "missing builtin operator settings",
                    );
                };
                let settings = settings.resolve(Some(&left), &right, ids)?;
                overloads.push(
                    BinaryOperatorDefinition::new(&left, &right, &result, strict)
                        .with_settings(Some(settings)),
                );
            }
            master.insert(
                &OperatorName::from_parts(Some("pg_catalog"), k).to_name_string(),
                Operator::binary(&overloads),
            );
        }
        assert!(!master.is_empty());
        Ok(master)
    }

    pub(super) fn load_left_unary<P>(
        path: P,
        types: &TypeMap,
    ) -> Result<TrieMap<Operator>, AnalysisError>
    where
        P: AsRef<Path>,
    {
        let master_definitions: HashMap<String, Vec<UnaryOperatorTypeDecl>> =
            deserialize_from_path(path)?;
        let mut master = TrieMap::new();
        for (k, v) in &master_definitions {
            let mut overloads = Vec::new();
            for overload in v {
                let input = types.bind_signature_type(&overload.input);
                let result = types.bind_signature_type(&overload.result);
                let strict = overload.strict;
                overloads.push(UnaryOperatorDefinition::new(&input, &result, strict));
            }
            master.insert(
                &OperatorName::from_parts(Some("pg_catalog"), k).to_name_string(),
                Operator::left_unary(&overloads),
            );
        }
        Ok(master)
    }

    pub(super) fn load_right_unary<P>(
        path: P,
        types: &TypeMap,
        ids: &mut OperatorIdentities,
    ) -> Result<TrieMap<Operator>, AnalysisError>
    where
        P: AsRef<Path>,
    {
        let master_definitions: HashMap<String, Vec<UnaryOperatorTypeDecl>> =
            deserialize_from_path(path)?;
        for (name, overloads) in &master_definitions {
            let name = OperatorName::from_parts(Some("pg_catalog"), name);
            for overload in overloads {
                ids.insert(OperatorIdentity::bound(
                    &name,
                    None,
                    &types.bind_signature_type(&overload.input),
                ));
            }
        }

        let mut master = TrieMap::new();
        for (k, v) in &master_definitions {
            let mut overloads = Vec::new();
            for overload in v {
                let input = types.bind_signature_type(&overload.input);
                let result = types.bind_signature_type(&overload.result);
                let strict = overload.strict;
                let Some(settings) = &overload.settings else {
                    return AnalysisError::raise_unexpected_input(
                        "missing builtin operator settings",
                    );
                };
                let settings = settings.resolve(None, &input, ids)?;
                overloads.push(
                    UnaryOperatorDefinition::new(&input, &result, strict)
                        .with_settings(Some(settings)),
                );
            }
            master.insert(
                &OperatorName::from_parts(Some("pg_catalog"), k).to_name_string(),
                Operator::right_unary(&overloads),
            );
        }
        Ok(master)
    }
}
