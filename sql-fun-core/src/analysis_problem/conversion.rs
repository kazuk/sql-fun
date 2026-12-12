use crate::analysis_problem::FullName;

/// Catalog validation failure for a PostgreSQL conversion declaration.
#[derive(Clone, Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum ConversionProblem {
    /// The written conversion name cannot identify a local object.
    #[error("invalid conversion name {0}")]
    InvalidName(String),
    /// The target namespace is unavailable.
    #[error("no creation schema for conversion {0}")]
    MissingSchema(FullName),
    /// PostgreSQL does not recognize the source encoding.
    #[error("source encoding {0:?} does not exist")]
    UnknownSourceEncoding(String),
    /// PostgreSQL does not recognize the destination encoding.
    #[error("destination encoding {0:?} does not exist")]
    UnknownDestinationEncoding(String),
    /// `SQL_ASCII` cannot be either endpoint of a conversion.
    #[error("encoding conversion to or from SQL_ASCII is not supported")]
    SqlAscii,
    /// The written routine name cannot identify a local object.
    #[error("invalid conversion function name {0}")]
    InvalidRoutineName(String),
    /// No routine matches the fixed conversion function signature.
    #[error(
        "conversion function {0}(integer, integer, cstring, internal, integer, boolean) does not exist"
    )]
    MissingRoutine(FullName),
    /// The routine exists but does not return integer.
    #[error("encoding conversion function {0} must return integer")]
    InvalidReturnType(FullName),
    /// The conversion name is occupied.
    #[error("conversion {0} already exists")]
    DuplicateName(FullName),
    /// A default already exists for the ordered encoding pair in this schema.
    #[error("default conversion for {source_encoding} to {destination_encoding} already exists")]
    DuplicateDefault {
        /// Schema containing the existing default.
        schema_name: String,
        /// Canonical source encoding.
        source_encoding: String,
        /// Canonical destination encoding.
        destination_encoding: String,
    },
}

#[cfg(test)]
mod tests {
    use crate::analysis_problem::{AnalysisProblem, ConversionProblem};

    #[test]
    fn default_conflict_retains_both_endpoints_after_transport() {
        let problem = AnalysisProblem::InvalidConversionDeclaration(
            ConversionProblem::DuplicateDefault {
                schema_name: "public".into(),
                source_encoding: "KOI8R".into(),
                destination_encoding: "WIN1251".into(),
            },
            None,
        );
        let encoded = ::serde_json::to_string(&problem).unwrap();
        let decoded = ::serde_json::from_str::<AnalysisProblem>(&encoded).unwrap();
        let AnalysisProblem::InvalidConversionDeclaration(
            ConversionProblem::DuplicateDefault {
                schema_name,
                source_encoding,
                destination_encoding,
            },
            _,
        ) = decoded
        else {
            panic!("expected a structured default conversion conflict");
        };
        assert_eq!(schema_name, "public");
        assert_eq!(source_encoding, "KOI8R");
        assert_eq!(destination_encoding, "WIN1251");
    }
}
