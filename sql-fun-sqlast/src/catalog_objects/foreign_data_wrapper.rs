use crate::{
    ast::FdwOption,
    context::{BaseParseContext, ParseContext, RoutineId},
    names::FullName,
    sem::CreateForeignDataWrapper,
};

/// An installed foreign data wrapper.
#[derive(Debug, Clone)]
pub struct ForeignDataWrapper {
    name: String,
    handler: Option<Vec<String>>,
    validator: Option<RoutineId>,
    options: Vec<FdwOption>,
}

impl ForeignDataWrapper {
    pub(crate) fn from_create_foreign_data_wrapper(
        dto: &CreateForeignDataWrapper,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            name: dto.name().to_owned(),
            handler: dto.handler().map(<[String]>::to_vec),
            validator: dto.validator_id(),
            options: dto.options().to_vec(),
        }
    }

    /// Returns the catalog name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the opaque handler identifier.
    pub fn handler(&self) -> Option<&[String]> {
        self.handler.as_deref()
    }

    /// Returns the validator's current name in the selected catalog.
    ///
    /// Panics if a resolved validator is missing from that catalog.
    pub fn validator(&self, context: &dyn BaseParseContext) -> Option<FullName> {
        self.validator.map(|id| {
            context
                .routine_identity_by_id(id)
                .expect("resolved validator missing from catalog")
                .routine_name()
                .clone()
        })
    }

    #[cfg(test)]
    pub(crate) const fn validator_id(&self) -> Option<RoutineId> {
        self.validator
    }

    /// Returns the wrapper options.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
}
