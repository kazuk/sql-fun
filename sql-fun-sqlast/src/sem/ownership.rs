//! Semantic identities and ownership of PostgreSQL catalog objects.

mod ddl;

pub(crate) use self::ddl::RequestedIdentity;
use crate::{
    ast::ObjectKind,
    context::{BaseParseContext, ForeignDataWrapperId, ForeignServerId, ParseContext},
    identifier::CanonicalIdentifier,
    names::FullName,
    sem::{
        ConversionId, ObjectPrivilegeDeclaration, OperatorClassId, TextSearchConfigurationId,
        TextSearchDictionaryId, TextSearchParserId, TextSearchTemplateId, TypeReference,
    },
};

/// A role supplied by the analysis environment, independent of SQL spelling.
#[derive(Clone, Debug)]
pub struct Role(String);
impl PartialEq for Role {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for Role {}
impl std::hash::Hash for Role {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
impl From<&str> for Role {
    fn from(name: &str) -> Self {
        Self(name.to_owned())
    }
}
impl Role {
    /// Exact role name (SQL quoting has already been decoded).
    pub fn name(&self) -> &str {
        &self.0
    }
}

/// Explicit owner syntax and, for named roles, its completed lookup result.
/// Session keywords remain symbolic; no connection or ambient identity is inferred.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct OwnerSpecification {
    kind: OwnerKind,
    role: Option<Role>,
}
pub(crate) enum OwnerMatch {
    Matches,
    DoesNotMatch,
    Indeterminate,
}
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum OwnerKind {
    Named(String),
    CurrentRole,
    CurrentUser,
    SessionUser,
}
impl OwnerKind {
    fn named(name: &str) -> Self {
        Self::Named(name.to_owned())
    }
    const fn current_role() -> Self {
        Self::CurrentRole
    }
    const fn current_user() -> Self {
        Self::CurrentUser
    }
    const fn session_user() -> Self {
        Self::SessionUser
    }
    const fn name(&self) -> Option<&str> {
        if let Self::Named(name) = self {
            Some(name.as_str())
        } else {
            None
        }
    }
    const fn session_keyword(&self) -> Option<&'static str> {
        match self {
            Self::CurrentRole => Some("CURRENT_ROLE"),
            Self::CurrentUser => Some("CURRENT_USER"),
            Self::SessionUser => Some("SESSION_USER"),
            Self::Named(_) => None,
        }
    }
}

impl OwnerSpecification {
    pub(crate) fn matches_filter(owner: Option<&Self>, owners: &[Self]) -> OwnerMatch {
        if owners.is_empty() {
            return OwnerMatch::Matches;
        }
        let Some(owner) = owner else {
            return OwnerMatch::Indeterminate;
        };
        let Some(name) = owner.name() else {
            return OwnerMatch::Indeterminate;
        };
        if owners
            .iter()
            .any(|candidate| candidate.name() == Some(name))
        {
            OwnerMatch::Matches
        } else if owners.iter().any(|candidate| candidate.name().is_none()) {
            OwnerMatch::Indeterminate
        } else {
            OwnerMatch::DoesNotMatch
        }
    }
    /// An explicit named owner before lookup (or a missing named role afterwards).
    pub fn named(name: &str) -> Self {
        Self {
            kind: OwnerKind::named(name),
            role: None,
        }
    }
    /// A successfully bound named owner.
    pub fn role(role: &Role) -> Self {
        Self::resolved_named(role.name())
    }

    pub(crate) fn resolved_named(name: &str) -> Self {
        Self {
            kind: OwnerKind::named(name),
            role: Some(Role::from(name)),
        }
    }
    /// CURRENT_ROLE, without assuming a concrete session identity.
    pub const fn current_role() -> Self {
        Self {
            kind: OwnerKind::current_role(),
            role: None,
        }
    }
    /// CURRENT_USER, without assuming a concrete session identity.
    pub const fn current_user() -> Self {
        Self {
            kind: OwnerKind::current_user(),
            role: None,
        }
    }
    /// SESSION_USER, without assuming a concrete session identity.
    pub const fn session_user() -> Self {
        Self {
            kind: OwnerKind::session_user(),
            role: None,
        }
    }
    pub(crate) fn conflicts_with(&self, other: Option<&Self>) -> bool {
        matches!((self.name(), other), (Some(role), Some(other))
            if other.name().is_some_and(|other_role| role != other_role))
    }

    /// Exact explicit role name; absent for session-dependent specifications.
    pub const fn name(&self) -> Option<&str> {
        self.kind.name()
    }
    /// Bound role; absent for missing named roles and symbolic session owners.
    pub const fn resolved_role(&self) -> Option<&Role> {
        self.role.as_ref()
    }
    /// PostgreSQL session keyword, absent for named roles.
    pub const fn session_keyword(&self) -> Option<&'static str> {
        self.kind.session_keyword()
    }
    /// Whether this is a symbolic session specification.
    pub const fn is_session_dependent(&self) -> bool {
        self.kind.session_keyword().is_some()
    }
    pub(crate) const fn can_apply(&self) -> bool {
        self.is_session_dependent() || self.role.is_some()
    }
}

impl ForeignServerId {
    fn catalog_name(self, catalog: &dyn BaseParseContext) -> Option<FullName> {
        Some(FullName::from_local_name(
            catalog.foreign_server_by_id(self)?.name(),
        ))
    }
    fn display_ownership(self, context: &impl ParseContext) -> Option<String> {
        Some(format!("foreign server {}", self.catalog_name(context)?))
    }
}

impl ForeignDataWrapperId {
    fn catalog_name(self, catalog: &dyn BaseParseContext) -> Option<FullName> {
        Some(FullName::from_local_name(
            catalog.foreign_data_wrapper_by_id(self)?.name(),
        ))
    }
    fn display_ownership(self, context: &impl ParseContext) -> Option<String> {
        Some(format!(
            "foreign data wrapper {}",
            self.catalog_name(context)?
        ))
    }
}

/// Ownership and extension membership key for a resolved catalog object.
#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub enum OwnershipIdentity {
    /// One foreign server creation.
    ForeignServer(ForeignServerId),
    /// One foreign-data wrapper creation.
    ForeignDataWrapper(ForeignDataWrapperId),
    /// One text search configuration creation.
    TextSearchConfiguration(TextSearchConfigurationId),
    /// One text search dictionary creation.
    TextSearchDictionary(TextSearchDictionaryId),
    /// One text search parser creation.
    TextSearchParser(TextSearchParserId),
    /// A text search template bound to a single catalog creation.
    TextSearchTemplate(TextSearchTemplateId),
    /// One encoding conversion creation.
    Conversion(ConversionId),
    /// One SQL-defined operator class creation.
    OperatorClass(OperatorClassId),
    /// Existing name and signature based representation.
    #[serde(untagged)]
    Legacy(OwnershipIdentityLegacy),
}

#[cfg(test)]
mod test_ownership_identity_serialization {
    use crate::{ast::ObjectKind, names::FullName, sem::OwnershipIdentity};

    #[test]
    fn legacy_identity_preserves_serialized_shape() {
        let identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &FullName::with_schema("public", "f"),
            &[],
        );
        let OwnershipIdentity::Legacy(legacy) = &identity else {
            panic!("expected a routine identity")
        };
        let encoded = ::serde_json::to_value(legacy).unwrap();
        assert_eq!(::serde_json::to_value(&identity).unwrap(), encoded);
        assert_eq!(
            ::serde_json::from_value::<OwnershipIdentity>(encoded).unwrap(),
            identity
        );
    }
}

impl OwnershipIdentity {
    pub(crate) const fn text_search_parser(id: TextSearchParserId) -> Self {
        Self::TextSearchParser(id)
    }
    pub(crate) const fn text_search_template(id: TextSearchTemplateId) -> Self {
        Self::TextSearchTemplate(id)
    }

    /// Ownership key for one registered foreign server.
    pub const fn foreign_server(id: ForeignServerId) -> Self {
        Self::ForeignServer(id)
    }
    /// Construct a name-based lookup key.
    pub fn named(kind: ObjectKind, name: &FullName) -> Self {
        Self::Legacy(OwnershipIdentityLegacy::named(kind, name))
    }
    /// Bind a resolved foreign-data wrapper.
    pub const fn foreign_data_wrapper(id: ForeignDataWrapperId) -> Self {
        Self::ForeignDataWrapper(id)
    }
    /// Routine, aggregate or operator signature.
    pub fn with_arguments(
        kind: ObjectKind,
        name: &FullName,
        arguments: &[Option<TypeReference>],
    ) -> Self {
        Self::Legacy(OwnershipIdentityLegacy::with_arguments(
            kind, name, arguments,
        ))
    }
    /// Operator class or family within an access method.
    pub fn with_access_method(kind: ObjectKind, name: &FullName, method: &str) -> Self {
        Self::Legacy(OwnershipIdentityLegacy::with_access_method(
            kind, name, method,
        ))
    }
    /// Actual object kind.
    pub const fn kind(&self) -> ObjectKind {
        match self {
            Self::Legacy(value) => value.kind(),
            Self::ForeignServer(_) => ObjectKind::FOREIGN_SERVER,
            Self::TextSearchConfiguration(_) => ObjectKind::TEXT_SEARCH_CONFIGURATION,
            Self::Conversion(_) => ObjectKind::CONVERSION,
            Self::TextSearchDictionary(_) => ObjectKind::TEXT_SEARCH_DICTIONARY,
            Self::TextSearchParser(_) => ObjectKind::TEXT_SEARCH_PARSER,
            Self::TextSearchTemplate(_) => ObjectKind::TEXT_SEARCH_TEMPLATE,
            Self::OperatorClass(_) => ObjectKind::OPERATOR_CLASS,
            Self::ForeignDataWrapper(_) => ObjectKind::FOREIGN_DATA_WRAPPER,
        }
    }
    /// Name retained by a legacy lookup key or catalog object.
    pub(crate) const fn legacy_name(&self) -> Option<&FullName> {
        match self {
            Self::Legacy(value) => Some(value.name()),
            Self::ForeignServer(_)
            | Self::ForeignDataWrapper(_)
            | Self::OperatorClass(_)
            | Self::TextSearchConfiguration(_)
            | Self::Conversion(_)
            | Self::TextSearchParser(_)
            | Self::TextSearchTemplate(_)
            | Self::TextSearchDictionary(_) => None,
        }
    }
    pub(crate) const fn routine_name(&self) -> &FullName {
        self.legacy_name().expect("routine identity")
    }
    /// Return the object name for catalog descriptions without running semantic analysis.
    pub fn catalog_name(&self, catalog: &dyn BaseParseContext) -> Option<FullName> {
        match self {
            Self::Legacy(value) => Some(value.name().clone()),
            Self::ForeignServer(id) => id.catalog_name(catalog),
            Self::OperatorClass(id) => Some(catalog.operator_class_by_id(*id)?.qualified_name()),
            Self::TextSearchConfiguration(id) => {
                Some(catalog.text_search_configuration_binding(*id)?.0.clone())
            }
            Self::Conversion(id) => Some(catalog.conversion_by_id(*id)?.name().clone()),
            Self::TextSearchDictionary(id) => {
                Some(catalog.text_search_dictionary_by_id(*id)?.name().clone())
            }
            Self::TextSearchParser(id) => {
                Some(catalog.text_search_parser_by_id(*id)?.name().clone())
            }
            Self::TextSearchTemplate(id) => {
                Some(catalog.text_search_template_by_id(*id)?.name().clone())
            }
            Self::ForeignDataWrapper(id) => id.catalog_name(catalog),
        }
    }
    /// Resolve the name in this catalog, returning None for a dropped wrapper or server.
    pub fn name(&self, context: &impl ParseContext) -> Option<FullName> {
        self.catalog_name(context)
    }
    /// Format a live catalog object including its kind and signature.
    pub fn display(&self, context: &impl ParseContext) -> Option<String> {
        match self {
            Self::Legacy(value) => Some(value.to_string()),
            Self::ForeignServer(id) => id.display_ownership(context),
            Self::OperatorClass(id) => {
                let class = context.operator_class_by_id(*id)?;
                Some(format!(
                    "operator class {} USING {}",
                    class.qualified_name(),
                    class.access_method()
                ))
            }
            Self::TextSearchConfiguration(_) => {
                Some(format!("text search configuration {}", self.name(context)?))
            }
            Self::Conversion(_) => Some(format!("conversion {}", self.name(context)?)),
            Self::TextSearchDictionary(_) => {
                Some(format!("text search dictionary {}", self.name(context)?))
            }
            Self::TextSearchParser(_) => {
                Some(format!("text search parser {}", self.name(context)?))
            }
            Self::TextSearchTemplate(_) => {
                Some(format!("text search template {}", self.name(context)?))
            }
            Self::ForeignDataWrapper(id) => id.display_ownership(context),
        }
    }
    /// Exact input signature when supplied.
    pub fn arguments(&self) -> Option<&[Option<TypeReference>]> {
        match self {
            Self::Legacy(value) => value.arguments(),
            Self::ForeignServer(_)
            | Self::ForeignDataWrapper(_)
            | Self::OperatorClass(_)
            | Self::TextSearchConfiguration(_)
            | Self::Conversion(_)
            | Self::TextSearchParser(_)
            | Self::TextSearchTemplate(_)
            | Self::TextSearchDictionary(_) => None,
        }
    }
    /// Access method for an operator class or family.
    pub fn access_method(&self) -> Option<&str> {
        match self {
            Self::Legacy(value) => value.access_method(),
            Self::ForeignServer(_)
            | Self::ForeignDataWrapper(_)
            | Self::OperatorClass(_)
            | Self::TextSearchConfiguration(_)
            | Self::Conversion(_)
            | Self::TextSearchParser(_)
            | Self::TextSearchTemplate(_)
            | Self::TextSearchDictionary(_) => None,
        }
    }
    pub(crate) fn cast(types: &[Option<TypeReference>; 2]) -> Self {
        Self::with_arguments(ObjectKind::CAST, &FullName::from_local_name("cast"), types)
    }
    pub(crate) fn with_name(&self, name: &FullName) -> Self {
        match self {
            Self::Legacy(value) => Self::Legacy(value.with_name(name)),
            Self::ForeignServer(_)
            | Self::ForeignDataWrapper(_)
            | Self::OperatorClass(_)
            | Self::TextSearchConfiguration(_)
            | Self::Conversion(_)
            | Self::TextSearchParser(_)
            | Self::TextSearchTemplate(_)
            | Self::TextSearchDictionary(_) => self.clone(),
        }
    }
    pub(crate) fn matches(&self, definition: &Self, context: &impl ParseContext) -> bool {
        match (self, definition) {
            (Self::Legacy(request), Self::Legacy(value)) => request.matches(value),
            (Self::Legacy(request), Self::ForeignDataWrapper(id)) => {
                request.matches_wrapper(*id, context)
            }
            (Self::Legacy(request), Self::ForeignServer(id)) => {
                request.matches_server(*id, context)
            }
            _ => self == definition,
        }
    }
}

/// Exact catalog identity, including overload signature and access method.
/// An absent signature differs from an explicitly empty signature.
#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct OwnershipIdentityLegacy {
    kind: ObjectKind,
    name: FullName,
    arguments: Option<Vec<Option<TypeReference>>>,
    access_method: Option<CanonicalIdentifier>,
}
impl OwnershipIdentityLegacy {
    /// Identity of an object which does not have an argument signature.
    pub fn named(kind: ObjectKind, name: &FullName) -> Self {
        Self {
            kind,
            name: name.clone(),
            arguments: None,
            access_method: None,
        }
    }
    /// Routine, aggregate, or operator identity. NONE operator operands are absent types.
    pub fn with_arguments(
        kind: ObjectKind,
        name: &FullName,
        arguments: &[Option<TypeReference>],
    ) -> Self {
        Self {
            kind,
            name: name.clone(),
            arguments: Some(arguments.to_vec()),
            access_method: None,
        }
    }
    /// Operator class or family identity within an access method.
    pub fn with_access_method(kind: ObjectKind, name: &FullName, method: &str) -> Self {
        Self {
            kind,
            name: name.clone(),
            arguments: None,
            access_method: Some(CanonicalIdentifier::from(method)),
        }
    }
    /// Actual PostgreSQL object kind, not the ROUTINE lookup category.
    pub const fn kind(&self) -> ObjectKind {
        self.kind
    }
    /// Qualified catalog key for schema-scoped definitions; exact name for global objects.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    /// Exact input type signature, distinguishing omission and ().
    pub fn arguments(&self) -> Option<&[Option<TypeReference>]> {
        self.arguments.as_deref()
    }
    /// Access method for an operator class or family.
    pub fn access_method(&self) -> Option<&str> {
        self.access_method.as_ref().map(CanonicalIdentifier::as_str)
    }
    pub(crate) fn with_name(&self, name: &FullName) -> Self {
        let mut value = self.clone();
        value.name = name.clone();
        value
    }
    fn matches_server(&self, id: ForeignServerId, context: &impl ParseContext) -> bool {
        self.kind == ObjectKind::FOREIGN_SERVER
            && context
                .foreign_server_by_id(id)
                .is_some_and(|server| server.name() == self.name.name().as_str())
    }
    fn matches_wrapper(&self, id: ForeignDataWrapperId, context: &impl ParseContext) -> bool {
        self.kind == ObjectKind::FOREIGN_DATA_WRAPPER
            && context.foreign_data_wrapper_id(self.name.name().as_str()) == Some(id)
    }
    pub(crate) fn matches(&self, definition: &Self) -> bool {
        OwnershipIdentity::accepts_owner_kind(self.kind, definition.kind)
            && self.name == definition.name
            && self.access_method == definition.access_method
            && (self.arguments.is_none() || self.arguments == definition.arguments)
    }
}

impl OwnershipIdentityLegacy {
    fn fmt_name(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.kind == ObjectKind::OPERATOR {
            if let Some(catalog) = self.name.catalog() {
                write!(f, "{}.", catalog.canonical())?;
            }
            if let Some(schema) = self.name.schema() {
                write!(f, "{}.", schema.canonical())?;
            }
            f.write_str(self.name.name().as_str())?;
        } else {
            write!(f, "{}", self.name)?;
        }
        Ok(())
    }

    fn fmt_arguments(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(arguments) = &self.arguments {
            f.write_str("(")?;
            for (index, argument) in arguments.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                if let Some(ty) = argument {
                    write!(f, "{ty}")?;
                } else if self.kind == ObjectKind::OPERATOR {
                    f.write_str("NONE")?;
                } else {
                    f.write_str("unresolved type")?;
                }
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl std::fmt::Display for OwnershipIdentityLegacy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.kind == ObjectKind::TRANSFORM
            && let Some([ty]) = self.arguments()
        {
            let ty = ty
                .as_ref()
                .map_or_else(|| "unresolved type".to_owned(), ToString::to_string);
            return write!(f, "transform for {ty} language {}", self.name);
        }
        if self.kind == ObjectKind::CAST
            && let Some([source, target]) = self.arguments()
        {
            let source = source
                .as_ref()
                .map_or_else(|| "unresolved type".to_owned(), ToString::to_string);
            let target = target
                .as_ref()
                .map_or_else(|| "unresolved type".to_owned(), ToString::to_string);
            return write!(f, "cast ({source} AS {target})");
        }
        write!(f, "{} ", OwnershipIdentity::owner_kind_label(self.kind))?;
        self.fmt_name(f)?;
        self.fmt_arguments(f)?;
        if let Some(method) = &self.access_method {
            write!(f, " USING {}", method)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod identity_display_tests {
    use crate::{ast::ObjectKind, names::FullName, sem::PgBuiltInType};

    #[test]
    fn preserves_omitted_and_explicit_signatures() {
        use crate::sem::OwnershipIdentityLegacy;
        let name: FullName = "public.compute".parse().unwrap();
        assert_eq!(
            OwnershipIdentityLegacy::named(ObjectKind::FUNCTION, &name).to_string(),
            "function public.compute"
        );
        assert_eq!(
            OwnershipIdentityLegacy::with_arguments(ObjectKind::FUNCTION, &name, &[]).to_string(),
            "function public.compute()"
        );
        assert_eq!(
            OwnershipIdentityLegacy::with_arguments(
                ObjectKind::FUNCTION,
                &name,
                &[Some(PgBuiltInType::int4())]
            )
            .to_string(),
            "function public.compute(pg_catalog.int4)"
        );
    }

    #[test]
    fn presents_operator_operands_and_access_method() {
        use crate::sem::OwnershipIdentityLegacy;
        let name: FullName = r#"public."+""#.parse().unwrap();
        let identity = OwnershipIdentityLegacy::with_arguments(
            ObjectKind::OPERATOR,
            &name,
            &[None, Some(PgBuiltInType::int4())],
        );
        assert_eq!(
            identity.to_string(),
            "operator public.+(NONE, pg_catalog.int4)"
        );
        let name: FullName = r#"public."sort.values""#.parse().unwrap();
        let identity =
            OwnershipIdentityLegacy::with_access_method(ObjectKind::OPERATOR_CLASS, &name, "a\"b");
        assert_eq!(
            identity.to_string(),
            r#"operator class public."sort.values" USING "a""b""#
        );
    }
}

/// A priority-ordered ownership inventory that adds only missing identities.
pub(crate) struct OwnedObjectDefinitions(Vec<OwnedObjectDefinition>);

impl OwnedObjectDefinitions {
    pub(crate) const fn new(definitions: Vec<OwnedObjectDefinition>) -> Self {
        Self(definitions)
    }

    pub(crate) const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn extend_missing(
        &mut self,
        definitions: impl IntoIterator<Item = OwnedObjectDefinition>,
    ) {
        for definition in definitions {
            if !self
                .0
                .iter()
                .any(|existing| existing.identity() == definition.identity())
            {
                self.0.push(definition);
            }
        }
    }

    pub(crate) fn into_vec(self) -> Vec<OwnedObjectDefinition> {
        self.0
    }
}

/// Minimal retained definition for catalog classes without a richer DDL model.
/// Registration establishes existence; ALTER OWNER never registers an absent target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedObjectDefinition {
    identity: OwnershipIdentity,
    owner: Option<OwnerSpecification>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}
impl OwnedObjectDefinition {
    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    /// Retain a known existing definition and its known (or unknown) ownership.
    pub fn new(identity: &OwnershipIdentity, owner: Option<&OwnerSpecification>) -> Self {
        Self {
            identity: identity.clone(),
            owner: owner.cloned(),
            privilege_declarations: Vec::new(),
        }
    }
    /// Exact definition identity.
    pub const fn identity(&self) -> &OwnershipIdentity {
        &self.identity
    }
    /// Retained owner; None means ownership was not supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    /// Replace ownership immediately, preserving the definition identity.
    pub fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }
}

impl OwnershipIdentity {
    const fn owner_kind_label(kind: ObjectKind) -> &'static str {
        match kind {
            ObjectKind::ACCESS_METHOD => "access method",
            ObjectKind::AGGREGATE => "aggregate",
            ObjectKind::COLLATION => "collation",
            ObjectKind::CONVERSION => "conversion",
            ObjectKind::DATABASE => "database",
            ObjectKind::DOMAIN => "domain",
            ObjectKind::EVENT_TRIGGER => "event trigger",
            ObjectKind::FOREIGN_DATA_WRAPPER => "foreign data wrapper",
            ObjectKind::FOREIGN_SERVER => "foreign server",
            ObjectKind::FOREIGN_TABLE => "foreign table",
            ObjectKind::FUNCTION => "function",
            ObjectKind::LANGUAGE => "language",
            ObjectKind::LARGE_OBJECT => "large object",
            ObjectKind::MATERIALIZED_VIEW => "materialized view",
            ObjectKind::OPERATOR_CLASS => "operator class",
            ObjectKind::OPERATOR => "operator",
            ObjectKind::OPERATOR_FAMILY => "operator family",
            ObjectKind::PROCEDURE => "procedure",
            ObjectKind::PUBLICATION => "publication",
            ObjectKind::ROUTINE => "routine",
            ObjectKind::SCHEMA => "schema",
            ObjectKind::SEQUENCE => "sequence",
            ObjectKind::SUBSCRIPTION => "subscription",
            ObjectKind::STATISTICS => "statistics",
            ObjectKind::TABLE => "table",
            ObjectKind::TABLESPACE => "tablespace",
            ObjectKind::TEXT_SEARCH_CONFIGURATION => "text search configuration",
            ObjectKind::TEXT_SEARCH_DICTIONARY => "text search dictionary",
            ObjectKind::TEXT_SEARCH_PARSER => "text search parser",
            ObjectKind::TYPE => "type",
            ObjectKind::VIEW => "view",
            _ => "object",
        }
    }
    pub(crate) fn accepts_owner_kind(kind: ObjectKind, actual: ObjectKind) -> bool {
        kind == actual
            || (kind == ObjectKind::ROUTINE
                && matches!(actual, ObjectKind::FUNCTION | ObjectKind::PROCEDURE))
            || (kind == ObjectKind::TYPE && actual == ObjectKind::DOMAIN)
    }
    pub(crate) const fn owner_schema_scoped(kind: ObjectKind) -> bool {
        matches!(
            kind,
            ObjectKind::AGGREGATE
                | ObjectKind::COLLATION
                | ObjectKind::CONVERSION
                | ObjectKind::DOMAIN
                | ObjectKind::FUNCTION
                | ObjectKind::MATERIALIZED_VIEW
                | ObjectKind::OPERATOR_CLASS
                | ObjectKind::OPERATOR
                | ObjectKind::OPERATOR_FAMILY
                | ObjectKind::PROCEDURE
                | ObjectKind::ROUTINE
                | ObjectKind::SEQUENCE
                | ObjectKind::STATISTICS
                | ObjectKind::TABLE
                | ObjectKind::TEXT_SEARCH_CONFIGURATION
                | ObjectKind::TEXT_SEARCH_DICTIONARY
                | ObjectKind::TYPE
                | ObjectKind::VIEW
        )
    }
    pub(crate) const fn valid_owner_kind(kind: ObjectKind) -> bool {
        matches!(
            kind,
            ObjectKind::AGGREGATE
                | ObjectKind::COLLATION
                | ObjectKind::CONVERSION
                | ObjectKind::DATABASE
                | ObjectKind::DOMAIN
                | ObjectKind::EVENT_TRIGGER
                | ObjectKind::FOREIGN_DATA_WRAPPER
                | ObjectKind::FOREIGN_SERVER
                | ObjectKind::FUNCTION
                | ObjectKind::LANGUAGE
                | ObjectKind::LARGE_OBJECT
                | ObjectKind::MATERIALIZED_VIEW
                | ObjectKind::OPERATOR_CLASS
                | ObjectKind::OPERATOR
                | ObjectKind::OPERATOR_FAMILY
                | ObjectKind::PROCEDURE
                | ObjectKind::PUBLICATION
                | ObjectKind::ROUTINE
                | ObjectKind::SCHEMA
                | ObjectKind::SEQUENCE
                | ObjectKind::SUBSCRIPTION
                | ObjectKind::STATISTICS
                | ObjectKind::TABLE
                | ObjectKind::TABLESPACE
                | ObjectKind::TEXT_SEARCH_CONFIGURATION
                | ObjectKind::TEXT_SEARCH_DICTIONARY
                | ObjectKind::TYPE
                | ObjectKind::VIEW
        )
    }
}

pub(crate) fn model_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    match kind {
        ObjectKind::EVENT_TRIGGER => context
            .event_trigger(name.name().as_str())
            .map(|trigger| {
                OwnedObjectDefinition::new(&OwnershipIdentity::named(kind, name), trigger.owner())
            })
            .into_iter()
            .collect(),
        ObjectKind::TABLE => table_definitions(context, kind, name),
        ObjectKind::SEQUENCE => sequence_definitions(context, kind, name),
        ObjectKind::MATERIALIZED_VIEW | ObjectKind::VIEW => view_definitions(context, kind, name),
        ObjectKind::SCHEMA => schema_definitions(context, kind, name),
        ObjectKind::DOMAIN | ObjectKind::TYPE => type_definitions(context, kind, name),
        ObjectKind::FUNCTION | ObjectKind::PROCEDURE | ObjectKind::ROUTINE => {
            routine_definitions(context, kind, name)
        }
        _ => Vec::new(),
    }
}

fn table_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    let Some(definition) = context.get_table_impl(name) else {
        return Vec::new();
    };
    ownership_snapshot(kind, name, definition.owner())
}

fn sequence_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    let Some(definition) = context.get_sequence_impl(name) else {
        return Vec::new();
    };
    ownership_snapshot(kind, name, definition.owner())
}

fn view_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    let Some(definition) = context
        .get_view_impl(name)
        .filter(|view| view.is_materialized() == (kind == ObjectKind::MATERIALIZED_VIEW))
    else {
        return Vec::new();
    };
    ownership_snapshot(kind, name, definition.owner())
}

fn schema_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    let Some(definition) = context.schema_definition(name.name().as_str()) else {
        return Vec::new();
    };
    ownership_snapshot(kind, name, definition.owner())
}

fn type_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    let Some(definition) = context
        .get_type_impl(name)
        .filter(|definition| kind == ObjectKind::TYPE || definition.is_domain())
    else {
        return Vec::new();
    };
    let actual_kind = if definition.is_domain() {
        ObjectKind::DOMAIN
    } else {
        kind
    };
    let owner = if definition.is_relation_type() {
        if let Some(table) = context.get_table_impl(name) {
            table.owner()
        } else {
            None
        }
    } else {
        definition.owner()
    };
    ownership_snapshot(actual_kind, name, owner)
}

fn routine_definitions<C: BaseParseContext + ?Sized>(
    context: &C,
    kind: ObjectKind,
    name: &FullName,
) -> Vec<OwnedObjectDefinition> {
    context
        .routine_definitions(name)
        .into_iter()
        .filter(|definition| OwnershipIdentity::accepts_owner_kind(kind, definition.object_kind()))
        .map(|definition| {
            OwnedObjectDefinition::new(&definition.ownership_identity(name), definition.owner())
        })
        .collect()
}

fn ownership_snapshot(
    kind: ObjectKind,
    name: &FullName,
    owner: Option<&OwnerSpecification>,
) -> Vec<OwnedObjectDefinition> {
    vec![OwnedObjectDefinition::new(
        &OwnershipIdentity::named(kind, name),
        owner,
    )]
}
