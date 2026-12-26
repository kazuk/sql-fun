#[cfg(test)]
use crate::sem::OwnershipIdentity;
use crate::{
    ast::FdwOption,
    context::ParseContext,
    names::FullName,
    sem::{CreateForeignDataWrapper, FdwRoutineBinding},
};

/// An installed foreign data wrapper.
#[derive(Debug, Clone)]
pub struct ForeignDataWrapper(CreateForeignDataWrapper);

impl ForeignDataWrapper {
    pub(crate) fn from_create_foreign_data_wrapper(
        dto: &CreateForeignDataWrapper,
        _context: &impl ParseContext,
    ) -> Self {
        Self(dto.clone())
    }

    /// Returns the catalog name.
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Returns the handler name components.
    pub fn handler(&self) -> Option<&[String]> {
        self.0.handler()
    }

    /// Returns the resolved validator name.
    pub fn validator(&self) -> Option<&FullName> {
        self.0.validator()
    }

    #[cfg(test)]
    pub(crate) fn validator_identity(&self) -> Option<&OwnershipIdentity> {
        self.0.validator_identity()
    }

    /// Returns the routine bindings in declaration order.
    pub fn routines(&self) -> &[FdwRoutineBinding] {
        self.0.routines()
    }

    /// Returns the wrapper options.
    pub fn options(&self) -> &[FdwOption] {
        self.0.options()
    }
}
