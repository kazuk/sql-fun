//! The wire contract for exploring one initialized schema layer.

use crate::payloads::{CollectionTraversal, ContextHandle};

/// Filters for schema object enumeration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(::serde::Deserialize, ::serde::Serialize)]
pub struct ListObjectArgs {
    /// Session handle of the schema layer to enumerate.
    context_handle: ContextHandle,
    /// Match any of these concrete kinds. Omission and an empty list match all kinds.
    #[serde(default)]
    object_kinds: Vec<ListObjectKind>,
    /// Literal case-sensitive prefix of the stored local name.
    name_prefix: Option<String>,
    /// Literal case-sensitive substring of the stored local name.
    name_contains: Option<String>,
    /// Exact stored schema name.
    schema: Option<String>,
}

impl ListObjectArgs {
    /// Construct an instance with the supplied filters.
    #[must_use]
    pub const fn new(
        context_handle: ContextHandle,
        object_kinds: Vec<ListObjectKind>,
        name_prefix: Option<String>,
        name_contains: Option<String>,
        schema: Option<String>,
    ) -> Self {
        Self {
            context_handle,
            object_kinds,
            name_prefix,
            name_contains,
            schema,
        }
    }

    /// Return the context handle.
    #[must_use]
    pub const fn context_handle(&self) -> &ContextHandle {
        &self.context_handle
    }

    /// Return the object kinds.
    #[must_use]
    pub const fn object_kinds(&self) -> &[ListObjectKind] {
        self.object_kinds.as_slice()
    }

    /// Return the name prefix.
    #[must_use]
    pub fn name_prefix(&self) -> Option<&str> {
        self.name_prefix.as_deref()
    }

    /// Return the name contains.
    #[must_use]
    pub fn name_contains(&self) -> Option<&str> {
        self.name_contains.as_deref()
    }

    /// Return the schema.
    #[must_use]
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }
}

/// Concrete kinds accepted by schema enumeration.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, ::serde::Deserialize, ::serde::Serialize,
)]
pub enum ListObjectKind {
    /// Schema definition.
    Schema,
    /// Table definition.
    Table,
    /// View definition.
    View,
    /// Materialized view definition.
    MaterializedView,
    /// Sequence definition.
    Sequence,
    /// Type definition.
    Type,
    /// Index definition.
    Index,
    /// Function definition.
    Function,
    /// Aggregate definition.
    Aggregate,
    /// Procedural language definition.
    Language,
    /// Procedure definition.
    Procedure,
    /// Operator definition.
    Operator,
    /// A extension definition.
    Extension,
    /// A foreign data wrapper definition.
    ForeignDataWrapper,
    /// A foreign server definition.
    ForeignServer,
    /// A access method definition.
    AccessMethod,
    /// PostgreSQL tablespace.
    Tablespace,
    /// A collation definition.
    Collation,
    /// An encoding conversion definition.
    Conversion,
    /// A text search template definition.
    TextSearchTemplate,
    /// A text search parser definition.
    TextSearchParser,
    /// A text search configuration definition.
    TextSearchConfiguration,
    /// A text search dictionary definition.
    TextSearchDictionary,
    /// A cast definition.
    Cast,
    /// A rule definition.
    Rule,
    /// A trigger definition.
    Trigger,
    /// A operator class definition.
    OperatorClass,
    /// A operator family definition.
    OperatorFamily,
}

// Define the wire tokens once for both encoding and decoding. The encoder's
// exhaustive match requires a token for every new listable kind.
macro_rules! resource_kind_tokens {
    ($($kind:ident => $token:literal),+ $(,)?) => {
        impl ListObjectKind {
            /// Return the kind token used in a resource ID.
            #[must_use]
            pub const fn resource_token(self) -> &'static str {
                match self {
                    $(Self::$kind => $token,)+
                }
            }

            fn from_resource_token(token: &str) -> Option<Self> {
                match token {
                    $($token => Some(Self::$kind),)+
                    _ => None,
                }
            }
        }
    };
}

resource_kind_tokens! {
    Schema => "schema",
    Table => "table",
    View => "view",
    MaterializedView => "materialized-view",
    Sequence => "sequence",
    Type => "type",
    Index => "index",
    Function => "func",
    Aggregate => "aggregate",
    Language => "language",
    Procedure => "proc",
    Operator => "operator",
    Extension => "extension",
    ForeignDataWrapper => "foreign-data-wrapper",
    ForeignServer => "foreign-server",
    AccessMethod => "access-method",
    Tablespace => "tablespace",
    Collation => "collation",
    Conversion => "conversion",
    TextSearchTemplate => "text-search-template",
    TextSearchParser => "text-search-parser",
    TextSearchConfiguration => "text-search-configuration",
    TextSearchDictionary => "text-search-dictionary",
    Cast => "cast",
    Rule => "rule",
    Trigger => "trigger",
    OperatorClass => "operator-class",
    OperatorFamily => "operator-family",
}

/// The kind and untouched identity fields of a resource ID.
#[derive(Debug, Eq, PartialEq)]
pub struct ResourceId<'a> {
    /// The concrete kind encoded by the resource token.
    kind: ListObjectKind,
    /// The exact part of the ID following the kind token and delimiter.
    identity: &'a str,
}

impl<'a> ResourceId<'a> {
    /// Return the kind.
    #[must_use]
    pub const fn kind(&self) -> ListObjectKind {
        self.kind
    }

    /// Return the identity.
    #[must_use]
    pub const fn identity(&self) -> &'a str {
        self.identity
    }
}

/// Decode the resource ID envelope. Consumers interpreting kind-specific
/// fields must validate those fields separately.
#[must_use]
pub fn decode_resource_id(value: &str) -> Option<ResourceId<'_>> {
    let (token, identity) = value.split_once(':')?;
    if identity.is_empty() {
        return None;
    }
    Some(ResourceId {
        kind: ListObjectKind::from_resource_token(token)?,
        identity,
    })
}

/// A lightweight selectable schema object.
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[derive(Clone, Debug, ::serde::Deserialize, ::serde::Serialize)]
pub struct ObjectSummary {
    /// SQL-qualified display name.
    qualified_name: String,
    /// Presentation-only disambiguation hint, possibly empty.
    display_hint: String,
    /// Exact identity within the selected schema context.
    resource_id: String,
}

impl ObjectSummary {
    /// Construct an instance with the supplied display values and resource ID.
    #[must_use]
    pub const fn new(qualified_name: String, display_hint: String, resource_id: String) -> Self {
        Self {
            qualified_name,
            display_hint,
            resource_id,
        }
    }

    /// Return the qualified name.
    #[must_use]
    pub fn qualified_name(&self) -> &str {
        &self.qualified_name
    }

    /// Return the display hint.
    #[must_use]
    pub fn display_hint(&self) -> &str {
        &self.display_hint
    }

    /// Return the resource id.
    #[must_use]
    pub fn resource_id(&self) -> &str {
        &self.resource_id
    }
}

impl CollectionTraversal for ObjectSummary {}

/// SQL name components within a resource ID, after percent-decoding.
#[derive(Debug, Eq, PartialEq)]
pub struct ResourceName {
    /// Catalog component, when explicitly retained.
    catalog: Option<String>,
    /// Schema component, when retained.
    schema: Option<String>,
    /// Local identifier or operator symbol.
    local: String,
}

impl ResourceName {
    /// Return the catalog.
    #[must_use]
    pub fn catalog(&self) -> Option<&str> {
        self.catalog.as_deref()
    }

    /// Return the schema.
    #[must_use]
    pub fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// Return the local.
    #[must_use]
    pub fn local(&self) -> &str {
        &self.local
    }
}

/// Encode qualified resource-name components in their retained order.
#[must_use]
pub fn encode_resource_name(catalog: Option<&str>, schema: Option<&str>, local: &str) -> String {
    [catalog, schema, Some(local)]
        .into_iter()
        .flatten()
        .map(encode_resource_component)
        .collect::<Vec<_>>()
        .join(".")
}

/// Decode one complete qualified resource name without interpreting SQL.
#[must_use]
pub fn decode_resource_name(value: &str) -> Option<ResourceName> {
    let components = value
        .split('.')
        .map(decode_resource_component)
        .collect::<Option<Vec<_>>>()?;
    let mut fields = components.into_iter().rev();
    let local = fields.next()?;
    let schema = fields.next();
    let catalog = fields.next();
    if fields.next().is_some() {
        return None;
    }
    Some(ResourceName {
        catalog,
        schema,
        local,
    })
}

#[cfg(test)]
mod test_resource_name {
    use crate::payloads::{ResourceName, decode_resource_name, encode_resource_name};

    #[test]
    fn qualification_separators_are_distinct_from_embedded_dots() {
        let encoded = encode_resource_name(Some("db"), Some("a.b"), "order.items");
        assert_eq!(encoded, "db.a%2Eb.order%2Eitems");
        assert_eq!(
            decode_resource_name(&encoded),
            Some(ResourceName {
                catalog: Some("db".to_owned()),
                schema: Some("a.b".to_owned()),
                local: "order.items".to_owned(),
            })
        );
        assert!(decode_resource_name("a.b.c.d").is_none());
    }
}

/// Encode one literal field or qualified-name component of a resource ID.
#[must_use]
pub fn encode_resource_component(component: &str) -> String {
    use std::fmt::Write;

    let mut encoded = String::with_capacity(component.len());
    for byte in component.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'~') {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to String cannot fail");
        }
    }
    encoded
}

/// Decode a canonical resource ID component after splitting its structural delimiters.
///
/// Returns `None` for malformed UTF-8, invalid escapes, or noncanonical spellings.
#[must_use]
pub fn decode_resource_component(component: &str) -> Option<String> {
    let mut remaining = component.as_bytes();
    let mut decoded = Vec::with_capacity(remaining.len());
    while let Some((first, tail)) = remaining.split_first() {
        if *first == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            remaining = &tail[2..];
        } else {
            decoded.push(*first);
            remaining = tail;
        }
    }
    let decoded = String::from_utf8(decoded).ok()?;
    if encode_resource_component(&decoded) == component {
        Some(decoded)
    } else {
        None
    }
}

#[cfg(test)]
mod test_resource_component {
    use crate::payloads::{decode_resource_component, encode_resource_component};

    #[test]
    fn preserves_delimiters_and_utf8() {
        let literal = "order.items:東京%!";
        let encoded = "order%2Eitems%3A%E6%9D%B1%E4%BA%AC%25%21";
        assert_eq!(encode_resource_component(literal), encoded);
        assert_eq!(decode_resource_component(encoded).as_deref(), Some(literal));
    }

    #[test]
    fn rejects_invalid_and_noncanonical_encoding() {
        for invalid in ["%", "%2e", "%FF", "%41", "a.b", "a!b"] {
            assert_eq!(decode_resource_component(invalid), None);
        }
    }
}
