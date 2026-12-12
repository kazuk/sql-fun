//! PostgreSQL encoding conversion declarations.

use crate::{
    ast::{
        Name,
        deparse::{DeparseError, SqlEmit, SqlWriter},
    },
    sem::AnalysisError,
    syn::CreateConversionStmt,
};

#[derive(Clone, Debug)]
pub(crate) struct CreateConversion {
    name: Name,
    source: String,
    destination: String,
    function: Name,
    default: bool,
}

impl CreateConversion {
    pub(crate) const fn name(&self) -> &Name {
        &self.name
    }

    pub(crate) fn encodings(&self) -> (&str, &str) {
        (&self.source, &self.destination)
    }

    pub(crate) const fn function(&self) -> &Name {
        &self.function
    }

    pub(crate) const fn is_default(&self) -> bool {
        self.default
    }
}

impl TryFrom<&CreateConversionStmt> for CreateConversion {
    type Error = AnalysisError;

    fn try_from(value: &CreateConversionStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            name: value.get_conversion_name().try_into()?,
            source: value.get_for_encoding_name(),
            destination: value.get_to_encoding_name(),
            function: value.get_func_name().try_into()?,
            default: value.get_def(),
        })
    }
}

impl SqlEmit for CreateConversion {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE CONVERSION")?;
        writer.sql("CREATE ");
        if self.default {
            writer.sql("DEFAULT ");
        }
        writer.sql("CONVERSION ");
        self.name.emit(writer)?;
        writer.sql(" FOR ");
        writer.string(&self.source)?;
        writer.sql(" TO ");
        writer.string(&self.destination)?;
        writer.sql(" FROM ");
        self.function.emit(writer)
    }
}
