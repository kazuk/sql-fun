//! Common syntax for PostgreSQL tablespace declarations and alterations.

use crate::ast::{Role, SyntaxOption};

#[derive(Clone, Debug)]
pub(crate) struct TablespaceStatement {
    name: String,
    action: TablespaceAction,
}

impl TablespaceStatement {
    pub(crate) const fn new(name: String, action: TablespaceAction) -> Self {
        Self { name, action }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) const fn action(&self) -> &TablespaceAction {
        &self.action
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TablespaceAction {
    Create(CreateTablespace),
    Rename(String),
    Owner(Role),
    SetOptions(Vec<SyntaxOption>),
    ResetOptions(Vec<SyntaxOption>),
    Drop(bool),
}

#[derive(Clone, Debug)]
pub(crate) struct CreateTablespace {
    owner: Option<Role>,
    location: String,
    options: Vec<SyntaxOption>,
}

impl CreateTablespace {
    pub(crate) const fn new(
        owner: Option<Role>,
        location: String,
        options: Vec<SyntaxOption>,
    ) -> Self {
        Self {
            owner,
            location,
            options,
        }
    }

    pub(crate) const fn owner(&self) -> Option<&Role> {
        self.owner.as_ref()
    }

    pub(crate) fn location(&self) -> &str {
        &self.location
    }

    pub(crate) fn options(&self) -> &[SyntaxOption] {
        &self.options
    }
}
