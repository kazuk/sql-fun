//! Installed PostgreSQL tablespace definitions.

use crate::{
    catalog_objects::{Index, Table, View},
    context::{BaseParseContext, ParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{
        AnalysisError, OwnerSpecification, SourcePathWithSpan, TablespaceChange,
        TablespaceOptionsChange, TablespaceUpdate,
    },
};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

/// The identity of a tablespace across catalog layers and renames.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TablespaceId(u64);

impl TablespaceId {
    pub(crate) const PG_DEFAULT: Self = Self(0);
    pub(crate) const GLOBAL: Self = Self(1);
}

/// An effective catalog object using a tablespace.
pub enum TablespaceMember<'a> {
    /// A table, including a partitioned table with a TABLESPACE clause.
    Table(&'a Table),
    /// A materialized view.
    MaterializedView(&'a FullName, &'a View),
    /// A standalone or constraint-backed index.
    Index(&'a Index),
}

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
    pub(crate) fn from_change(
        change: &TablespaceChange,
        context: &impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let source = context.get_source_path_with_span().cloned();
        let space = match change.update() {
            Some(TablespaceUpdate::Create(create)) => {
                let mut space = Self::new(change.name(), create.owner().clone(), create.location());
                space.options.clone_from(create.options());
                space.record_creation(source);
                space
            }
            Some(TablespaceUpdate::Options(target, options)) => {
                let mut space = Self::resolved_change_target(*target, context)?;
                match options {
                    TablespaceOptionsChange::Set(options) => {
                        for (name, value) in options {
                            space.set_option(name, value.clone());
                        }
                    }
                    TablespaceOptionsChange::Reset(options) => {
                        for name in options {
                            space.reset_option(name);
                        }
                    }
                }
                space.record_alteration(source);
                space
            }
            Some(TablespaceUpdate::Rename(target, name)) => {
                let mut space = Self::resolved_change_target(*target, context)?;
                space.rename(name);
                space.record_alteration(source);
                space
            }
            Some(TablespaceUpdate::Drop(_)) | None => return Ok(None),
        };
        Ok(Some(space))
    }

    fn resolved_change_target(
        id: TablespaceId,
        context: &impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        if let Some(space) = context.tablespace_by_id(id) {
            return Ok(space.clone());
        }
        AnalysisError::raise_unexpected_none("resolved tablespace")
    }

    pub(crate) fn builtin(id: TablespaceId, name: &str) -> Self {
        Self {
            id,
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
        // Reserve 0 and 1 for builtin identities. Refuse to wrap into them.
        static NEXT: AtomicU64 = AtomicU64::new(2);
        let mut id = NEXT.load(Ordering::Relaxed);
        loop {
            let next = id
                .checked_add(1)
                .expect("tablespace identity space exhausted");
            match NEXT.compare_exchange_weak(id, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(current) => id = current,
            }
        }
        Self {
            id: TablespaceId(id),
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

    pub(crate) const fn name_key(&self) -> &String {
        &self.name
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

    /// Visit resolved members of this tablespace in the effective catalog.
    pub fn visit_members(
        &self,
        catalog: &dyn BaseParseContext,
        visit: &mut dyn FnMut(TablespaceMember<'_>),
    ) {
        for edge in catalog.registered_dependents(&DependencyIdentity::Tablespace(self.id())) {
            let member = match edge.dependent() {
                DependencyIdentity::Table(id) => catalog
                    .get_table_by_id(*id)
                    .map(|(_, table)| TablespaceMember::Table(table)),
                DependencyIdentity::View(id) => catalog
                    .get_view_by_id(*id)
                    .map(|(name, view)| TablespaceMember::MaterializedView(name, view)),
                DependencyIdentity::Index(id) => {
                    catalog.get_index_by_id(*id).map(TablespaceMember::Index)
                }
                _ => None,
            };
            if let Some(member) = member {
                visit(member);
            }
        }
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
