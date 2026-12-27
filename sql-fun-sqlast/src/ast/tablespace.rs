//! Common syntax for PostgreSQL tablespace declarations and alterations.

use crate::{
    IVec,
    ast::{Literal, Role, SyntaxOption, TryCollectFromWithTokens, postgres::required},
    sem::AnalysisError,
    syn::{self, Opt, ScanToken},
};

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

impl TablespaceStatement {
    pub(crate) fn from_create(
        value: &syn::CreateTableSpaceStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let owner = value
            .get_owner()
            .as_inner()
            .as_ref()
            .map(Role::try_from)
            .transpose()?;
        let options = SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?;
        Ok(Self::new(
            value.get_tablespacename(),
            TablespaceAction::Create(CreateTablespace::new(owner, value.get_location(), options)),
        ))
    }

    pub(crate) fn from_options(
        value: &syn::AlterTableSpaceOptionsStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let options = SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?;
        let action = if value.get_is_reset() {
            TablespaceAction::ResetOptions(options)
        } else {
            TablespaceAction::SetOptions(options)
        };
        Ok(Self::new(value.get_tablespacename(), action))
    }

    pub(crate) fn from_drop(value: &syn::DropTableSpaceStmt) -> Self {
        Self::new(
            value.get_tablespacename(),
            TablespaceAction::Drop(value.get_missing_ok()),
        )
    }

    pub(crate) fn from_owner(value: &syn::AlterOwnerStmt) -> Result<Self, AnalysisError> {
        let name = required(value.get_object().as_inner(), "tablespace name")?;
        let name = required(name.as_string().as_inner(), "tablespace identifier")?;
        let owner = required(value.get_newowner().as_inner(), "tablespace owner")?;
        Ok(Self::new(
            name.get_sval(),
            TablespaceAction::Owner(Role::try_from(&owner)?),
        ))
    }

    pub(crate) fn from_rename(value: &syn::RenameStmt) -> Self {
        Self::new(
            value.get_subname(),
            TablespaceAction::Rename(value.get_newname()),
        )
    }
}

impl Literal {
    pub(crate) fn tablespace_option_text(&self) -> Option<String> {
        match self {
            Self::Integer(value) => Some(value.to_string()),
            Self::Numeric(value) | Self::String(value) => Some(value.clone()),
            _ => None,
        }
    }
}
