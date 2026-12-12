use crate::analysis_problem::FullName;

/// Catalog validation failure for a PostgreSQL conversion declaration.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum ConversionProblem {
    /// The written conversion name cannot identify a local object.
    InvalidName(String),
    /// The target namespace is unavailable.
    MissingSchema(FullName),
    /// PostgreSQL does not recognize the source encoding.
    UnknownSourceEncoding(String),
    /// PostgreSQL does not recognize the destination encoding.
    UnknownDestinationEncoding(String),
    /// `SQL_ASCII` cannot be either endpoint of a conversion.
    SqlAscii,
    /// The written routine name cannot identify a local object.
    InvalidRoutineName(String),
    /// No routine matches the fixed conversion function signature.
    MissingRoutine(FullName),
    /// The routine exists but does not return integer.
    InvalidReturnType(FullName),
    /// The conversion name is occupied.
    DuplicateName(FullName),
    /// A default already exists for the ordered encoding pair in this schema.
    DuplicateDefault(DuplicateDefaultConversion),
}

impl std::fmt::Display for ConversionProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName(name) => write!(formatter, "invalid conversion name {name}"),
            Self::MissingSchema(name) => {
                write!(formatter, "no creation schema for conversion {name}")
            }
            Self::UnknownSourceEncoding(name) => {
                write!(formatter, "source encoding {name:?} does not exist")
            }
            Self::UnknownDestinationEncoding(name) => {
                write!(formatter, "destination encoding {name:?} does not exist")
            }
            Self::SqlAscii => {
                formatter.write_str("encoding conversion to or from SQL_ASCII is not supported")
            }
            Self::InvalidRoutineName(name) => {
                write!(formatter, "invalid conversion function name {name}")
            }
            Self::MissingRoutine(name) => write!(
                formatter,
                "conversion function {name}(integer, integer, cstring, internal, integer, boolean) does not exist"
            ),
            Self::InvalidReturnType(name) => write!(
                formatter,
                "encoding conversion function {name} must return integer"
            ),
            Self::DuplicateName(name) => write!(formatter, "conversion {name} already exists"),
            Self::DuplicateDefault(conflict) => std::fmt::Display::fmt(conflict, formatter),
        }
    }
}

/// Schema and ordered encoding pair of an occupied default conversion slot.
#[derive(Clone, Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[error("default conversion for {source_encoding} to {destination_encoding} already exists")]
pub struct DuplicateDefaultConversion {
    schema_name: String,
    source_encoding: String,
    destination_encoding: String,
}

impl DuplicateDefaultConversion {
    /// Describe a conflict using the schema and canonical encoding names.
    #[must_use]
    pub fn new(schema_name: &str, source_encoding: &str, destination_encoding: &str) -> Self {
        Self {
            schema_name: schema_name.to_owned(),
            source_encoding: source_encoding.to_owned(),
            destination_encoding: destination_encoding.to_owned(),
        }
    }

    /// Schema containing the existing default.
    #[must_use]
    pub fn schema_name(&self) -> &str {
        &self.schema_name
    }

    /// Canonical source encoding.
    #[must_use]
    pub fn source_encoding(&self) -> &str {
        &self.source_encoding
    }

    /// Canonical destination encoding.
    #[must_use]
    pub fn destination_encoding(&self) -> &str {
        &self.destination_encoding
    }
}

#[cfg(test)]
mod tests {
    use crate::analysis_problem::{AnalysisProblem, ConversionProblem, DuplicateDefaultConversion};

    #[test]
    fn default_conflict_retains_both_endpoints_after_transport() {
        let problem = AnalysisProblem::InvalidConversionDeclaration(
            ConversionProblem::DuplicateDefault(DuplicateDefaultConversion::new(
                "public", "KOI8R", "WIN1251",
            )),
            None,
        );
        let encoded = ::serde_json::to_string(&problem).unwrap();
        let decoded = ::serde_json::from_str::<AnalysisProblem>(&encoded).unwrap();
        let AnalysisProblem::InvalidConversionDeclaration(
            ConversionProblem::DuplicateDefault(conflict),
            _,
        ) = decoded
        else {
            panic!("expected a structured default conversion conflict");
        };
        assert_eq!(conflict.schema_name(), "public");
        assert_eq!(conflict.source_encoding(), "KOI8R");
        assert_eq!(conflict.destination_encoding(), "WIN1251");
    }
}
