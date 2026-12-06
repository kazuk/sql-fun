//! Exact identities shared by schema browsing requests.

use ::sql_fun_server_api::payloads::{
    ListObjectKind as Kind, ResourceName, decode_resource_component, decode_resource_name,
    encode_resource_component, encode_resource_name,
};
use ::sql_fun_sqlast::{
    context::NamedCatalogKind,
    names::{CatalogName, FullName, SchemaName},
    sem::{FunctionParam, TypeReference},
};

pub(super) enum ResourceKey {
    Named(FullName),
    Routine(FullName),
    Operator(FullName, bool, bool),
    Cast(String, String),
    Rule(FullName, String),
    Trigger(Option<FullName>, FullName),
    AccessMethodMember(FullName, String),
}

pub(super) struct ResourceId<'a> {
    kind: Kind,
    key: ResourceKey,
    wire: &'a str,
}

impl<'a> ResourceId<'a> {
    pub(super) const fn kind(&self) -> Kind {
        self.kind
    }

    pub(super) const fn key(&self) -> &ResourceKey {
        &self.key
    }

    pub(super) const fn wire(&self) -> &'a str {
        self.wire
    }

    pub(super) fn parse(wire: &'a str) -> Option<Self> {
        use ResourceKey as Key;
        let (token, fields) = wire.split_once(':')?;
        let kind = KINDS.iter().find(|(_, value)| *value == token)?.0;
        let fields: Vec<_> = fields.split(':').collect();
        let key = match (kind, fields.as_slice()) {
            (Kind::Function | Kind::Procedure | Kind::Aggregate, [name, count, rest @ ..]) => {
                let (result, parameters) = rest.split_last()?;
                if count.parse::<usize>().ok()? != parameters.len()
                    || *count != parameters.len().to_string()
                    || !parameters.iter().all(|field| valid_parameter(field))
                    || !valid_type(result)
                {
                    return None;
                }
                Key::Routine(full_name(name)?)
            }
            (Kind::Operator, [name, left, right])
                if valid_type(left) && valid_type(right) && !(*left == "!" && *right == "!") =>
            {
                Key::Operator(full_name(name)?, *left != "!", *right != "!")
            }
            (Kind::Cast, [source, target]) if named_type(source) && named_type(target) => {
                Key::Cast((*source).to_owned(), (*target).to_owned())
            }
            (Kind::Rule, [parent, name]) => {
                Key::Rule(full_name(parent)?, decode_resource_component(name)?)
            }
            (Kind::Trigger, [parent, name]) => {
                let parent = if *parent == "!" {
                    None
                } else {
                    Some(full_name(parent)?)
                };
                Key::Trigger(parent, full_name(name)?)
            }
            (Kind::OperatorClass | Kind::OperatorFamily, [name, method]) => {
                Key::AccessMethodMember(full_name(name)?, decode_resource_component(method)?)
            }
            (
                Kind::Function
                | Kind::Procedure
                | Kind::Aggregate
                | Kind::Operator
                | Kind::Cast
                | Kind::Rule
                | Kind::Trigger
                | Kind::OperatorClass
                | Kind::OperatorFamily,
                _,
            ) => return None,
            (_, [name]) => Key::Named(full_name(name)?),
            _ => return None,
        };
        Some(Self { kind, key, wire })
    }
}

#[cfg(test)]
mod parse_tests {
    use crate::session::resource_id::{ResourceId, ResourceKey};
    use ::sql_fun_server_api::payloads::ListObjectKind;

    #[test]
    fn decodes_identity_structure_before_literal_components() {
        let id = ResourceId::parse("rule:db.a%2Eb.items:with%3Acolon").unwrap();
        assert_eq!(id.kind, ListObjectKind::Rule);
        let ResourceKey::Rule(parent, rule) = id.key else {
            panic!("expected rule key");
        };
        assert_eq!(parent.catalog().unwrap().as_str(), "db");
        assert_eq!(parent.schema().unwrap().as_str(), "a.b");
        assert_eq!(rule, "with:colon");

        for wire in [
            "func:public.f:2:ID+!pg_catalog.int4:T!pg_catalog.text[]:!record",
            "operator:public.%23%23:!:pg_catalog.int4",
            "trigger:!:main.some_trigger",
        ] {
            assert!(ResourceId::parse(wire).is_some(), "{wire}");
        }
    }

    #[test]
    fn rejects_invalid_grammar_and_noncanonical_components() {
        for wire in [
            "func:public.f:2:I!pg_catalog.int4:!",
            "func:public.f:1:X!pg_catalog.int4:!",
            "func:public.f:00:!",
            "operator:public.%23:!:!",
            "table:public.order%2eitems",
            "table:public.order%FF",
            "unknown:public.items",
        ] {
            assert!(ResourceId::parse(wire).is_none(), "{wire}");
        }
    }
}

const KINDS: &[(Kind, &str)] = &[
    (Kind::Schema, "schema"),
    (Kind::Table, "table"),
    (Kind::View, "view"),
    (Kind::MaterializedView, "materialized-view"),
    (Kind::Sequence, "sequence"),
    (Kind::Type, "type"),
    (Kind::Index, "index"),
    (Kind::Function, "func"),
    (Kind::Procedure, "proc"),
    (Kind::Aggregate, "aggregate"),
    (Kind::Operator, "operator"),
    (Kind::Cast, "cast"),
    (Kind::Rule, "rule"),
    (Kind::Trigger, "trigger"),
    (Kind::OperatorClass, "operator-class"),
    (Kind::OperatorFamily, "operator-family"),
    (Kind::Extension, "extension"),
    (Kind::ForeignDataWrapper, "foreign-data-wrapper"),
    (Kind::ForeignServer, "foreign-server"),
    (Kind::AccessMethod, "access-method"),
    (Kind::TextSearchTemplate, "text-search-template"),
    (Kind::TextSearchDictionary, "text-search-dictionary"),
];

pub(super) fn token(kind: Kind) -> &'static str {
    KINDS
        .iter()
        .find(|(candidate, _)| *candidate == kind)
        .expect("every list kind has an ID token")
        .1
}

fn full_name(value: &str) -> Option<FullName> {
    let ResourceName {
        catalog,
        schema,
        local,
    } = decode_resource_name(value)?;
    match (catalog, schema) {
        (Some(catalog), Some(schema)) => Some(FullName::with_catalog(&catalog, &schema, &local)),
        (None, Some(schema)) => Some(FullName::with_schema(&schema, &local)),
        (None, None) => Some(FullName::from_local_name(&local)),
        (Some(_), None) => None,
    }
}

fn named_type(value: &str) -> bool {
    decode_resource_name(value.strip_suffix("[]").unwrap_or(value)).is_some()
}

fn valid_type(value: &str) -> bool {
    matches!(value, "!" | "!record" | "!record[]") || named_type(value)
}

fn valid_parameter(value: &str) -> bool {
    let Some((mode, ty)) = value.split_once('!') else {
        return false;
    };
    matches!(
        mode.strip_suffix("D+").unwrap_or(mode),
        "I" | "O" | "B" | "V" | "T"
    ) && valid_type(ty)
}

pub(super) fn name_order(name: &FullName) -> (Option<&str>, Option<&str>, &str) {
    (
        name.catalog().map(CatalogName::as_str),
        name.schema().map(SchemaName::as_str),
        name.name().as_str(),
    )
}

pub(super) fn resource_name(name: &FullName) -> String {
    let (catalog, schema, local) = name_order(name);
    encode_resource_name(catalog, schema, local)
}

pub(super) fn routine_id(
    kind: Kind,
    name: &FullName,
    params: &[FunctionParam],
    result: Option<&TypeReference>,
) -> String {
    let mut fields = vec![
        token(kind).to_owned(),
        resource_name(name),
        params.len().to_string(),
    ];
    fields.extend(params.iter().map(resource_parameter));
    fields.push(resource_type(result));
    fields.join(":")
}

fn resource_parameter(parameter: &FunctionParam) -> String {
    let mode = match parameter {
        FunctionParam::In(_) => "I",
        FunctionParam::Out(_) => "O",
        FunctionParam::InOut(_) => "B",
        FunctionParam::Variadic(_) => "V",
        FunctionParam::Table(_) => "T",
    };
    let default = if parameter.default_expression().is_some() {
        "D+"
    } else {
        ""
    };
    format!("{mode}{default}!{}", resource_type(parameter.get_type()))
}

pub(super) fn resource_type(reference: Option<&TypeReference>) -> String {
    let Some(reference) = reference else {
        return "!".to_owned();
    };
    let mut name = reference
        .full_name()
        .map_or_else(|| "!record".to_owned(), resource_name);
    if reference.is_array() == Some(true) {
        name.push_str("[]");
    }
    name
}

pub(super) fn operator_id(name: &FullName, left: &str, right: &str) -> String {
    format!(
        "{}:{}:{left}:{right}",
        token(Kind::Operator),
        resource_name(name)
    )
}

pub(super) fn cast_id(source: &str, target: &str) -> String {
    format!("{}:{source}:{target}", token(Kind::Cast))
}

pub(super) fn named_resource_id(
    kind: NamedCatalogKind<'_>,
    token: &str,
    name: &FullName,
) -> String {
    match kind {
        NamedCatalogKind::Rule(parent) => format!(
            "{token}:{}:{}",
            resource_name(parent),
            encode_resource_component(name.name().as_str())
        ),
        NamedCatalogKind::Trigger(parent) => {
            let parent = parent.map_or_else(|| "!".to_owned(), resource_name);
            format!("{token}:{parent}:{}", resource_name(name))
        }
        NamedCatalogKind::OperatorClass(method) | NamedCatalogKind::OperatorFamily(method) => {
            format!(
                "{token}:{}:{}",
                resource_name(name),
                encode_resource_component(method)
            )
        }
        _ => format!("{token}:{}", resource_name(name)),
    }
}
