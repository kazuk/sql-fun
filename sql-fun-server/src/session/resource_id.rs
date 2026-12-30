//! Exact identities shared by schema browsing requests.

use ::sql_fun_server_api::payloads::{
    ListObjectKind as Kind, decode_resource_component, decode_resource_id, decode_resource_name,
    encode_resource_component, encode_resource_name,
};
use ::sql_fun_sqlast::{
    catalog_objects::OperatorOperandIdentity,
    context::{BaseParseContext, NamedCatalogKind},
    names::{CatalogName, FullName, SchemaName},
    sem::{FunctionParam, TypeReference},
};

pub(super) enum ResourceKey {
    Schema(FullName),
    Language(FullName),
    Table(FullName),
    View(FullName),
    MaterializedView(FullName),
    Sequence(FullName),
    Type(FullName),
    Index(FullName),
    Extension(FullName),
    ForeignDataWrapper(FullName),
    ForeignServer(FullName),
    AccessMethod(FullName),
    Tablespace(FullName),
    Collation(FullName),
    Conversion(FullName),
    TextSearchParser(FullName),
    TextSearchConfiguration(FullName),
    TextSearchTemplate(FullName),
    TextSearchDictionary(FullName),
    Routine(RoutineKind, FullName, RoutineSignature),
    Operator(FullName, TypeIdentity, TypeIdentity),
    Cast(TypeIdentity, TypeIdentity),
    Rule(FullName, String),
    Trigger(Option<FullName>, FullName),
    OperatorClass(FullName, String),
    OperatorFamily(FullName, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RoutineKind {
    Function,
    Procedure,
    Aggregate,
}

impl RoutineKind {
    pub(super) fn of(definition: &::sql_fun_sqlast::catalog_objects::Function) -> Self {
        if definition.is_procedure() {
            Self::Procedure
        } else if definition.is_aggregate() {
            Self::Aggregate
        } else {
            Self::Function
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum TypeIdentity {
    Absent,
    Named(FullName, bool),
    AnonymousRecord(bool),
}

impl TypeIdentity {
    fn parse(value: &str) -> Option<Self> {
        if value == "!" {
            return Some(Self::Absent);
        }
        let element = value.strip_suffix("[]");
        let array = element.is_some();
        let name = element.unwrap_or(value);
        if name == "!record" {
            Some(Self::AnonymousRecord(array))
        } else {
            Some(Self::Named(full_name(name)?, array))
        }
    }

    pub(super) fn matches(
        &self,
        reference: &TypeReference,
        catalog: &dyn BaseParseContext,
    ) -> bool {
        let array = reference.is_array() == Some(true);
        match self {
            Self::Absent => false,
            Self::Named(name, expected_array) => {
                array == *expected_array && reference.name_in_catalog(catalog) == Some(name)
            }
            Self::AnonymousRecord(expected_array) => {
                array == *expected_array && reference.name_in_catalog(catalog).is_none()
            }
        }
    }
    pub(super) const fn operator_operand(&self) -> OperatorOperandIdentity<'_> {
        match self {
            Self::Absent => OperatorOperandIdentity::absent(),
            Self::Named(name, array) => OperatorOperandIdentity::named(name, *array),
            Self::AnonymousRecord(array) => OperatorOperandIdentity::unnamed(*array),
        }
    }

    pub(super) const fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    pub(super) fn matches_optional(
        &self,
        reference: Option<&TypeReference>,
        catalog: &dyn BaseParseContext,
    ) -> bool {
        match reference {
            Some(reference) => self.matches(reference, catalog),
            None => self.is_absent(),
        }
    }
}

#[derive(PartialEq, Eq)]
enum ParameterMode {
    In,
    Out,
    InOut,
    Variadic,
    Table,
}

impl ParameterMode {
    const fn of(parameter: &FunctionParam) -> Self {
        match parameter {
            FunctionParam::In(_) => Self::In,
            FunctionParam::Out(_) => Self::Out,
            FunctionParam::InOut(_) => Self::InOut,
            FunctionParam::Variadic(_) => Self::Variadic,
            FunctionParam::Table(_) => Self::Table,
        }
    }

    const fn token(&self) -> &'static str {
        match self {
            Self::In => "I",
            Self::Out => "O",
            Self::InOut => "B",
            Self::Variadic => "V",
            Self::Table => "T",
        }
    }
}

struct ParameterIdentity {
    mode: ParameterMode,
    defaulted: bool,
    ty: TypeIdentity,
}

impl ParameterIdentity {
    fn parse(value: &str) -> Option<Self> {
        let (mode, ty) = value.split_once('!')?;
        let prefix = mode.strip_suffix("D+");
        let mode = match prefix.unwrap_or(mode) {
            "I" => ParameterMode::In,
            "O" => ParameterMode::Out,
            "B" => ParameterMode::InOut,
            "V" => ParameterMode::Variadic,
            "T" => ParameterMode::Table,
            _ => return None,
        };
        Some(Self {
            mode,
            defaulted: prefix.is_some(),
            ty: TypeIdentity::parse(ty)?,
        })
    }

    fn matches(&self, parameter: &FunctionParam, catalog: &dyn BaseParseContext) -> bool {
        self.mode == ParameterMode::of(parameter)
            && self.defaulted == parameter.default_expression().is_some()
            && self.ty.matches_optional(parameter.get_type(), catalog)
    }
}

pub(super) struct RoutineSignature {
    parameters: Vec<ParameterIdentity>,
    result: TypeIdentity,
}

impl RoutineSignature {
    fn parse(count: &str, fields: &[&str]) -> Option<Self> {
        let (result, parameters) = fields.split_last()?;
        if count != parameters.len().to_string() {
            return None;
        }
        Some(Self {
            parameters: parameters
                .iter()
                .map(|value| ParameterIdentity::parse(value))
                .collect::<Option<_>>()?,
            result: TypeIdentity::parse(result)?,
        })
    }

    pub(super) fn matches(
        &self,
        overload: &::sql_fun_sqlast::sem::OverloadVariant,
        catalog: &dyn BaseParseContext,
    ) -> bool {
        let params = overload.params();
        self.parameters.len() == params.len()
            && self
                .parameters
                .iter()
                .zip(params)
                .all(|(key, parameter)| key.matches(parameter, catalog))
            && self
                .result
                .matches_optional(overload.ret_type().as_ref(), catalog)
    }
}

impl ResourceKey {
    pub(super) fn parse(wire: &str) -> Option<Self> {
        let resource = decode_resource_id(wire)?;
        let fields: Vec<_> = resource.identity().split(':').collect();
        Some(match (resource.kind(), fields.as_slice()) {
            (Kind::Function, [name, count, rest @ ..]) => Self::Routine(
                RoutineKind::Function,
                full_name(name)?,
                RoutineSignature::parse(count, rest)?,
            ),
            (Kind::Procedure, [name, count, rest @ ..]) => Self::Routine(
                RoutineKind::Procedure,
                full_name(name)?,
                RoutineSignature::parse(count, rest)?,
            ),
            (Kind::Aggregate, [name, count, rest @ ..]) => Self::Routine(
                RoutineKind::Aggregate,
                full_name(name)?,
                RoutineSignature::parse(count, rest)?,
            ),
            (Kind::Operator, [name, left, right]) if !(*left == "!" && *right == "!") => {
                Self::Operator(
                    full_name(name)?,
                    TypeIdentity::parse(left)?,
                    TypeIdentity::parse(right)?,
                )
            }
            (Kind::Cast, [source, target]) => {
                let source = TypeIdentity::parse(source)?;
                let target = TypeIdentity::parse(target)?;
                if !matches!(source, TypeIdentity::Named(..))
                    || !matches!(target, TypeIdentity::Named(..))
                {
                    return None;
                }
                Self::Cast(source, target)
            }
            (Kind::Rule, [parent, name]) => {
                Self::Rule(full_name(parent)?, decode_resource_component(name)?)
            }
            (Kind::Trigger, [parent, name]) => {
                let parent = if *parent == "!" {
                    None
                } else {
                    Some(full_name(parent)?)
                };
                Self::Trigger(parent, full_name(name)?)
            }
            (Kind::OperatorClass, [name, method]) => {
                Self::OperatorClass(full_name(name)?, decode_resource_component(method)?)
            }
            (Kind::OperatorFamily, [name, method]) => {
                Self::OperatorFamily(full_name(name)?, decode_resource_component(method)?)
            }
            (Kind::Schema, [name]) => Self::Schema(full_name(name)?),
            (Kind::Language, [name]) => Self::Language(full_name(name)?),
            (Kind::Table, [name]) => Self::Table(full_name(name)?),
            (Kind::View, [name]) => Self::View(full_name(name)?),
            (Kind::MaterializedView, [name]) => Self::MaterializedView(full_name(name)?),
            (Kind::Sequence, [name]) => Self::Sequence(full_name(name)?),
            (Kind::Type, [name]) => Self::Type(full_name(name)?),
            (Kind::Index, [name]) => Self::Index(full_name(name)?),
            (Kind::Extension, [name]) => Self::Extension(full_name(name)?),
            (Kind::ForeignDataWrapper, [name]) => Self::ForeignDataWrapper(full_name(name)?),
            (Kind::ForeignServer, [name]) => Self::ForeignServer(full_name(name)?),
            (Kind::AccessMethod, [name]) => Self::AccessMethod(full_name(name)?),
            (Kind::Tablespace, [name]) => Self::Tablespace(full_name(name)?),
            (Kind::Collation, [name]) => named_key(name, Self::Collation)?,
            (Kind::Conversion, [name]) => named_key(name, Self::Conversion)?,
            (Kind::TextSearchParser, [name]) => named_key(name, Self::TextSearchParser)?,
            (Kind::TextSearchConfiguration, [name]) => {
                named_key(name, Self::TextSearchConfiguration)?
            }
            (Kind::TextSearchTemplate, [name]) => Self::TextSearchTemplate(full_name(name)?),
            (Kind::TextSearchDictionary, [name]) => Self::TextSearchDictionary(full_name(name)?),
            _ => return None,
        })
    }
}

fn named_key(name: &str, construct: fn(FullName) -> ResourceKey) -> Option<ResourceKey> {
    full_name(name).map(construct)
}

#[cfg(test)]
mod parse_tests {
    use crate::session::resource_id::ResourceKey;

    #[test]
    fn decodes_identity_structure_before_literal_components() {
        let id = ResourceKey::parse("rule:db.a%2Eb.items:with%3Acolon").unwrap();
        let ResourceKey::Rule(parent, rule) = id else {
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
            assert!(ResourceKey::parse(wire).is_some(), "{wire}");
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
            assert!(ResourceKey::parse(wire).is_none(), "{wire}");
        }
    }
}

fn full_name(value: &str) -> Option<FullName> {
    let name = decode_resource_name(value)?;
    match (name.catalog(), name.schema()) {
        (Some(catalog), Some(schema)) => {
            Some(FullName::with_catalog(catalog, schema, name.local()))
        }
        (None, Some(schema)) => Some(FullName::with_schema(schema, name.local())),
        (None, None) => Some(FullName::from_local_name(name.local())),
        (Some(_), None) => None,
    }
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
    catalog: &dyn BaseParseContext,
) -> String {
    let mut fields = vec![
        kind.resource_token().to_owned(),
        resource_name(name),
        params.len().to_string(),
    ];
    fields.extend(
        params
            .iter()
            .map(|parameter| resource_parameter(parameter, catalog)),
    );
    fields.push(resource_type(result, catalog));
    fields.join(":")
}

fn resource_parameter(parameter: &FunctionParam, catalog: &dyn BaseParseContext) -> String {
    let mode = ParameterMode::of(parameter).token();
    let default = if parameter.default_expression().is_some() {
        "D+"
    } else {
        ""
    };
    format!(
        "{mode}{default}!{}",
        resource_type(parameter.get_type(), catalog)
    )
}

pub(super) fn resource_type(
    reference: Option<&TypeReference>,
    catalog: &dyn BaseParseContext,
) -> String {
    let Some(reference) = reference else {
        return "!".to_owned();
    };
    let mut name = reference
        .name_in_catalog(catalog)
        .map_or_else(|| "!record".to_owned(), resource_name);
    if reference.is_array() == Some(true) {
        name.push_str("[]");
    }
    name
}

pub(super) fn operator_name(name: &FullName) -> String {
    name.schema().map_or_else(
        || name.name().as_str().to_owned(),
        |schema| {
            format!(
                r#""{}".{}"#,
                schema.as_str().replace('"', r#""""#),
                name.name().as_str()
            )
        },
    )
}

pub(super) fn operator_id(name: &FullName, left: &str, right: &str) -> String {
    format!(
        "{}:{}:{left}:{right}",
        Kind::Operator.resource_token(),
        resource_name(name)
    )
}

pub(super) fn cast_id(source: &str, target: &str) -> String {
    format!("{}:{source}:{target}", Kind::Cast.resource_token())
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
