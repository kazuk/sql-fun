use crate::{
    TrieMap,
    catalog_objects::Operator,
    context::{
        base_context::deserialize_from_path, operator_info::OperatorIdentities, type_info::TypeMap,
    },
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, BinaryOperatorDefinition, OperatorIdentity, OperatorLinks, TypeReference,
        UnaryOperatorDefinition,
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
    restriction: Option<String>,
    join: Option<String>,
    join_arity: Option<usize>,
    #[serde(default, deserialize_with = "present_link")]
    commutator: Option<Option<CommutatorName>>,
    #[serde(default, deserialize_with = "present_link")]
    negator: Option<Option<String>>,
    hashes: bool,
    merges: bool,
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
    ) -> OperatorLinks {
        let function = |name: &str| FullName::with_schema("pg_catalog", name);
        let commutator = match (self.commutator.as_ref(), left) {
            (Some(Some(name)), Some(left)) => ids
                .id(&OperatorIdentity::from_signature(
                    name.operator_name(),
                    Some(right.clone()),
                    left.clone(),
                ))
                .map(Some),
            (Some(None), _) => Some(None),
            _ => None,
        };
        let negator = match self.negator.as_ref() {
            Some(Some(name)) => ids
                .id(&OperatorIdentity::builtin_signature(
                    name,
                    left.cloned(),
                    right.clone(),
                ))
                .map(Some),
            Some(None) => Some(None),
            None => None,
        };
        OperatorLinks::new(
            self.restriction.as_deref().map(|name| (function(name), 4)),
            self.join
                .as_deref()
                .zip(self.join_arity)
                .map(|(name, arity)| (function(name), arity)),
            commutator,
            negator,
            self.hashes,
            self.merges,
        )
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
                overloads.push(
                    BinaryOperatorDefinition::new(&left, &right, &result, strict).with_settings(
                        overload
                            .settings
                            .as_ref()
                            .map(|settings| settings.resolve(Some(&left), &right, ids)),
                    ),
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
                overloads.push(
                    UnaryOperatorDefinition::new(&input, &result, strict).with_settings(
                        overload
                            .settings
                            .as_ref()
                            .map(|settings| settings.resolve(None, &input, ids)),
                    ),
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
