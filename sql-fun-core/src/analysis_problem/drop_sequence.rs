use crate::analysis_problem::{DiagnosticMessage, FullName};

/// A PostgreSQL DROP SEQUENCE validation failure.
#[derive(Debug, Clone, Eq, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum DropSequenceProblem {
    /// The target resolves to another relation kind.
    WrongKind(FullName),
    /// A dependent relation prevents restrictive removal.
    Dependency(FullName),
    /// An identity column requires the target sequence.
    IdentityDependency(FullName, FullName, Box<str>),
    /// The target belongs to an extension.
    ExtensionMember(FullName),
    /// The target specifies a different database.
    CrossDatabase(FullName),
}

impl DropSequenceProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::WrongKind(_) => "drop_sequence_wrong_kind",
            Self::Dependency(_) => "drop_sequence_dependency",
            Self::IdentityDependency(..) => "drop_identity_sequence",
            Self::ExtensionMember(_) => "drop_sequence_extension_member",
            Self::CrossDatabase(_) => "cross_database_drop_sequence",
        }
    }
}

impl DiagnosticMessage for DropSequenceProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::WrongKind(name) => format!("DROP SEQUENCE target {name} is not a sequence."),
            Self::Dependency(name) => {
                format!("Cannot drop the sequence because an object in {name} depends on it.")
            }
            Self::IdentityDependency(sequence, table, column) => {
                format!(
                    "cannot drop identity sequence {sequence} because column {column:?} of relation {table} requires it."
                )
            }
            Self::ExtensionMember(name) => {
                format!("Sequence {name} belongs to an extension and cannot be dropped directly.")
            }
            Self::CrossDatabase(name) => {
                format!("DROP SEQUENCE cannot reference sequence {name} in another database.")
            }
        }
    }
}
