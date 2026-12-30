use crate::{
    context::{BaseParseContext, ParseContext},
    names::FullName,
    sem::CollationDefinition,
};

/// Identity of one collation declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CollationId(u64);

impl CollationId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("collation identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(id) => return Self(id),
                Err(observed) => current = observed,
            }
        }
    }
}

/// An installed collation and its provider and locale properties.
#[derive(Debug, Clone, Eq, PartialEq, serde::Deserialize)]
pub struct Collation {
    #[serde(skip)]
    id: Option<CollationId>,
    schema: String,
    name: String,
    encoding: i32,
    provider: String,
    deterministic: bool,
    collate: Option<String>,
    ctype: Option<String>,
    locale: Option<String>,
    icu_rules: Option<String>,
    version: Option<String>,
}

impl Collation {
    pub(crate) fn from_definition(
        definition: &CollationDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: None,
            schema: definition.schema().to_owned(),
            name: definition.name().to_owned(),
            encoding: definition.encoding(),
            provider: definition.provider().to_owned(),
            deterministic: definition.deterministic(),
            collate: definition.collate().clone(),
            ctype: definition.ctype().clone(),
            locale: definition.locale().clone(),
            icu_rules: definition.icu_rules().clone(),
            version: definition.version().clone(),
        }
    }

    pub(crate) const fn id(&self) -> Option<CollationId> {
        self.id
    }

    pub(crate) const fn bind(&mut self, id: CollationId) {
        self.id = Some(id);
    }

    pub(crate) fn copy_as(&self, name: &FullName) -> Self {
        Self {
            schema: name
                .schema()
                .expect("qualified creation target")
                .as_str()
                .into(),
            name: name.name().as_str().into(),
            ..self.clone()
        }
    }

    pub(crate) fn definition_for_copy(&self, name: &FullName) -> CollationDefinition {
        CollationDefinition::from_collation(name, self)
    }

    pub(crate) fn is_system_required(&self, context: &impl BaseParseContext) -> bool {
        if self.schema != "pg_catalog" {
            return false;
        }
        // Verified against the pg_collation.dat bootstrap rows and transactional
        // DROP COLLATION probes on PostgreSQL 15–19. Locale imports such as
        // C.utf8 are created separately by initdb and can be dropped.
        let introduced = match self.name.as_str() {
            "default" | "C" | "POSIX" => return true,
            "ucs_basic" | "unicode" => 16,
            "pg_c_utf8" => 17,
            "pg_unicode_fast" => 18,
            _ => return false,
        };
        context
            .postgres_version()
            .is_some_and(|version| version.major() >= introduced)
    }

    pub(crate) fn matches_name(&self, name: &FullName) -> bool {
        name.catalog().is_none()
            && name
                .schema()
                .is_some_and(|schema| schema.as_str() == self.schema)
            && name.name().as_str() == self.name
    }

    /// Retained `schema` catalog property.
    pub fn schema(&self) -> &str {
        &self.schema
    }
    /// Retained `name` catalog property.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Retained `encoding` catalog property.
    pub const fn encoding(&self) -> i32 {
        self.encoding
    }
    /// Retained `provider` catalog property.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Retained `deterministic` catalog property.
    pub const fn deterministic(&self) -> bool {
        self.deterministic
    }
    /// Retained `collate` catalog property.
    pub const fn collate(&self) -> &Option<String> {
        &self.collate
    }
    /// Retained `ctype` catalog property.
    pub const fn ctype(&self) -> &Option<String> {
        &self.ctype
    }
    /// Retained `locale` catalog property.
    pub const fn locale(&self) -> &Option<String> {
        &self.locale
    }
    /// Retained `icu_rules` catalog property.
    pub const fn icu_rules(&self) -> &Option<String> {
        &self.icu_rules
    }
    /// Retained `version` catalog property.
    pub const fn version(&self) -> &Option<String> {
        &self.version
    }
    /// Exact schema-qualified catalog name, without display-string parsing.
    pub fn qualified_name(&self) -> FullName {
        FullName::with_schema(&self.schema, &self.name)
    }
}
