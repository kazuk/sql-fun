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

    pub fn name(&self) -> &str {
        self.0.name()
    }

    pub fn handler(&self) -> Option<&[String]> {
        self.0.handler()
    }

    pub fn validator(&self) -> Option<&FullName> {
        self.0.validator()
    }

    pub fn routines(&self) -> &[FdwRoutineBinding] {
        self.0.routines()
    }

    pub fn options(&self) -> &[FdwOption] {
        self.0.options()
    }
}
