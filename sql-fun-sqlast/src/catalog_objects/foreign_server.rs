//! Keep the installed server's resolved wrapper binding independent of later lookups.

use crate::{
    context::{ForeignDataWrapperId, ParseContext},
    sem::ForeignServerDefinition,
};

/// An installed foreign server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignServer {
    name: String,
    wrapper_id: ForeignDataWrapperId,
}

impl ForeignServer {
    pub(crate) fn from_foreign_server_definition(
        dto: &ForeignServerDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            name: dto.name().to_owned(),
            wrapper_id: dto.wrapper_id(),
        }
    }

    /// Database-wide server name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Identity of the foreign data wrapper resolved during analysis.
    pub const fn wrapper_id(&self) -> ForeignDataWrapperId {
        self.wrapper_id
    }
}
