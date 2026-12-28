use crate::{ast::FdwOption, context::ParseContext, sem::CreateForeignDataWrapper};

/// An installed foreign data wrapper.
#[derive(Debug, Clone)]
pub struct ForeignDataWrapper {
    name: String,
    handler: Option<Vec<String>>,
    validator: Option<Vec<String>>,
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
            validator: dto.validator().map(<[String]>::to_vec),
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

    /// Returns the opaque validator identifier.
    pub fn validator(&self) -> Option<&[String]> {
        self.validator.as_deref()
    }

    /// Returns the wrapper options.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
}
