//! Installed PostgreSQL tablespace definitions.

use crate::sem::{OwnerSpecification, SourcePathWithSpan};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

/// The identity of a tablespace across catalog layers and renames.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TablespaceId(u64);

/// A PostgreSQL tablespace visible in the analysis catalog.
#[derive(Clone, Debug)]
pub struct Tablespace {
    id: TablespaceId,
    name: String,
    builtin: bool,
    owner: Option<OwnerSpecification>,
    location: Option<String>,
    options: BTreeMap<String, String>,
    creation: Option<SourcePathWithSpan>,
    alterations: Vec<SourcePathWithSpan>,
}

impl Tablespace {
    pub(crate) fn builtin(id: u64, name: &str) -> Self {
        Self {
            id: TablespaceId(id),
            name: name.to_owned(),
            builtin: true,
            owner: None,
            location: None,
            options: BTreeMap::new(),
            creation: None,
            alterations: Vec::new(),
        }
    }

    pub(crate) fn new(name: &str, owner: OwnerSpecification, location: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(16_384);
        Self {
            id: TablespaceId(NEXT.fetch_add(1, Ordering::Relaxed)),
            name: name.to_owned(),
            builtin: false,
            owner: Some(owner),
            location: Some(location.to_owned()),
            options: BTreeMap::new(),
            creation: None,
            alterations: Vec::new(),
        }
    }

    /// Whether this definition was initialized by the PostgreSQL catalog.
    #[must_use]
    pub const fn is_builtin(&self) -> bool {
        self.builtin
    }

    /// The analyzed owner, when available.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    /// The declared server-side location, when available.
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        self.location.as_deref()
    }

    /// Explicit options retained in the catalog.
    #[must_use]
    pub const fn options(&self) -> &BTreeMap<String, String> {
        &self.options
    }

    /// The CREATE statement's source location, when retained.
    #[must_use]
    pub const fn creation(&self) -> Option<&SourcePathWithSpan> {
        self.creation.as_ref()
    }

    /// Source locations of applied ALTER statements, in catalog order.
    #[must_use]
    pub fn alterations(&self) -> &[SourcePathWithSpan] {
        &self.alterations
    }

    pub(crate) fn record_creation(&mut self, source: Option<SourcePathWithSpan>) {
        self.creation = source;
    }

    pub(crate) fn record_alteration(&mut self, source: Option<SourcePathWithSpan>) {
        if let Some(source) = source {
            self.alterations.push(source);
        }
    }

    pub(crate) fn rename(&mut self, name: &str) {
        self.name = name.to_owned();
    }

    pub(crate) fn set_owner(&mut self, owner: OwnerSpecification) {
        self.owner = Some(owner);
    }

    pub(crate) fn set_option(&mut self, name: &str, value: String) {
        self.options.insert(name.to_owned(), value);
    }

    pub(crate) fn reset_option(&mut self, name: &str) {
        self.options.remove(name);
    }

    /// The identity of this definition.
    #[must_use]
    pub const fn id(&self) -> TablespaceId {
        self.id
    }

    /// The current canonical name, independent of schema search paths.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}
