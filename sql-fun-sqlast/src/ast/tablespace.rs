//! Common syntax for PostgreSQL tablespace declarations and alterations.

use crate::{
    IVec,
    ast::{Literal, Role, SyntaxOption, TryCollectFromWithTokens},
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
    Rename(RenameTablespace),
    Options(TablespaceOptions),
    Drop(DropTablespace),
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct RenameTablespace {
    destination: String,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct TablespaceOptions {
    options: Vec<SyntaxOption>,
    #[getter(copy)]
    reset: bool,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct DropTablespace {
    #[getter(copy)]
    if_exists: bool,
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
        Ok(Self::new(
            value.get_tablespacename(),
            TablespaceAction::Options(TablespaceOptions {
                options,
                reset: value.get_is_reset(),
            }),
        ))
    }

    pub(crate) fn from_drop(value: &syn::DropTableSpaceStmt) -> Self {
        Self::new(
            value.get_tablespacename(),
            TablespaceAction::Drop(DropTablespace {
                if_exists: value.get_missing_ok(),
            }),
        )
    }

    pub(crate) fn from_rename(value: &syn::RenameStmt) -> Self {
        Self::new(
            value.get_subname(),
            TablespaceAction::Rename(RenameTablespace {
                destination: value.get_newname(),
            }),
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
