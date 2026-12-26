//! Keep the installed server's resolved wrapper binding independent of later lookups.

use crate::{
    context::{ForeignDataWrapperId, ParseContext},
    sem::ForeignServerDefinition,
};

/// An installed foreign server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignServer(ForeignServerDefinition);

impl ForeignServer {
    pub(crate) fn from_foreign_server_definition(
        dto: &ForeignServerDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(dto.clone())
    }

    /// Database-wide server name.
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Resolved foreign data wrapper name.
    pub fn wrapper(&self) -> &str {
        self.0.wrapper()
    }

    pub(crate) const fn wrapper_id(&self) -> ForeignDataWrapperId {
        self.0.wrapper_id()
    }
}
