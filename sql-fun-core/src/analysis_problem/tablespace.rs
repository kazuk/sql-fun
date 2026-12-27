use std::fmt::{Display, Formatter, Result};

/// A rejected tablespace declaration, reference, or alteration.
#[derive(Clone, Debug, PartialEq, Eq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum TablespaceProblem {
    /// The referenced tablespace does not exist.
    Missing(String),
    /// The destination name already exists.
    Duplicate(String),
    /// The name uses the reserved PostgreSQL prefix.
    ReservedName(String),
    /// A builtin tablespace cannot be dropped.
    BuiltinDrop(String),
    /// The tablespace still contains catalog objects.
    NotEmpty(String),
    /// The setting name is not recognized.
    UnknownOption(String),
    /// The same option was specified more than once.
    DuplicateOption(String),
    /// RESET must specify a name without a value.
    ResetWithValue(String),
    /// The option did not have a supported scalar value.
    InvalidOption(String),
    /// The option value is outside its supported domain.
    InvalidValue(InvalidTablespaceOptionValue),
    /// A nonshared relation requested the global tablespace.
    SharedOnly,
    /// A new partitioned relation requested the database default explicitly.
    PartitionedDefault,
}

impl Display for TablespaceProblem {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> Result {
        match self {
            Self::Missing(name) => write!(formatter, "tablespace {name:?} does not exist"),
            Self::Duplicate(name) => write!(formatter, "tablespace {name:?} already exists"),
            Self::ReservedName(name) => {
                write!(
                    formatter,
                    "tablespace name {name:?} uses the reserved pg_ prefix"
                )
            }
            Self::BuiltinDrop(name) => write!(formatter, "cannot drop builtin tablespace {name:?}"),
            Self::NotEmpty(name) => write!(formatter, "tablespace {name:?} is not empty"),
            Self::UnknownOption(name) => {
                write!(formatter, "unrecognized tablespace option {name:?}")
            }
            Self::DuplicateOption(name) => {
                write!(formatter, "duplicate tablespace option {name:?}")
            }
            Self::ResetWithValue(name) => write!(
                formatter,
                "RESET requires a tablespace option name without a value: {name:?}"
            ),
            Self::InvalidOption(name) => {
                write!(formatter, "invalid value for tablespace option {name:?}")
            }
            Self::InvalidValue(problem) => problem.fmt(formatter),
            Self::SharedOnly => {
                formatter.write_str("only shared relations can be placed in pg_global")
            }
            Self::PartitionedDefault => {
                formatter.write_str("cannot specify default tablespace for partitioned relations")
            }
        }
    }
}

/// A scalar value outside a tablespace option's domain.
#[derive(
    Clone, Debug, PartialEq, Eq, ::thiserror::Error, ::serde::Serialize, ::serde::Deserialize,
)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
#[error("invalid value {value:?} for tablespace option {option:?}")]
pub struct InvalidTablespaceOptionValue {
    option: String,
    value: String,
}

impl InvalidTablespaceOptionValue {
    /// Record the option and supplied scalar text.
    #[must_use]
    pub const fn new(option: String, value: String) -> Self {
        Self { option, value }
    }
}
