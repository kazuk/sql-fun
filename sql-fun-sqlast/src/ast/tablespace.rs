//! Common syntax for PostgreSQL tablespace declarations and alterations.

use super::{Role, SyntaxOption};

#[derive(Clone, Debug)]
pub(crate) struct TablespaceStatement {
    pub(crate) name: String,
    pub(crate) action: TablespaceAction,
}

#[derive(Clone, Debug)]
pub(crate) enum TablespaceAction {
    Create {
        owner: Option<Role>,
        location: String,
        options: Vec<SyntaxOption>,
    },
    Rename(String),
    Owner(Role),
    SetOptions(Vec<SyntaxOption>),
    ResetOptions(Vec<SyntaxOption>),
    Drop {
        if_exists: bool,
    },
}
