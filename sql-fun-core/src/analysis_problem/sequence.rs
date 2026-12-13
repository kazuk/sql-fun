use crate::analysis_problem::{DiagnosticMessage, DropSequenceProblem, FullName};

/// A PostgreSQL sequence validation failure.
#[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "openrpc-schema", derive(::schemars::JsonSchema))]
pub enum SequenceProblem {
    /// The sequence and its owning relation have incompatible ownership.
    OwnershipMismatch,
    /// OWNED BY cannot change an identity sequence's internal dependency.
    AlterIdentityOwnership(FullName),
    /// The resolved relation cannot own a sequence.
    OwningWrongKind(Box<str>),
    /// A DROP SEQUENCE validation failure.
    Drop(DropSequenceProblem),
    /// ALTER SEQUENCE resolves to a different kind of relation.
    AlterWrongKind(FullName),
    /// ALTER SEQUENCE names a sequence in another database.
    CrossDatabaseAlter(FullName),
    /// An owned sequence cannot be moved independently.
    MoveOwned(FullName),
    /// The destination schema does not exist in the catalog.
    MoveSchemaMissing(Box<str>),
    /// The source or destination uses a restricted namespace.
    MoveRestrictedSchema(FullName, FullName),
}

impl SequenceProblem {
    pub(super) const fn code(&self) -> &'static str {
        match self {
            Self::OwnershipMismatch => "sequence_ownership_mismatch",
            Self::AlterIdentityOwnership(_) => "alter_identity_sequence_ownership",
            Self::OwningWrongKind(_) => "sequence_owning_wrong_kind",
            Self::Drop(problem) => problem.code(),
            Self::AlterWrongKind(_) => "alter_sequence_wrong_kind",
            Self::CrossDatabaseAlter(_) => "cross_database_alter_sequence",
            Self::MoveOwned(_) => "alter_sequence_move_owned",
            Self::MoveSchemaMissing(_) => "alter_sequence_move_schema_missing",
            Self::MoveRestrictedSchema(..) => "alter_sequence_move_restricted_schema",
        }
    }
}

impl DiagnosticMessage for SequenceProblem {
    fn diagnostic_message(&self) -> String {
        match self {
            Self::OwnershipMismatch => {
                "sequence and owning relation must have the same schema and role owner".to_owned()
            }
            Self::AlterIdentityOwnership(name) => {
                format!("cannot change ownership of identity sequence {name}.")
            }
            Self::OwningWrongKind(name) => format!("relation {name} cannot own a sequence"),
            Self::Drop(problem) => problem.diagnostic_message(),
            Self::AlterWrongKind(name) => {
                format!("ALTER SEQUENCE target {name} is not a sequence.")
            }
            Self::MoveOwned(name) => format!("cannot move owned sequence {name} independently."),
            Self::MoveSchemaMissing(schema) => {
                format!("destination schema {schema:?} does not exist.")
            }
            Self::MoveRestrictedSchema(source, destination) => {
                format!(
                    "cannot move sequence {source} to {destination}. Moves into or out of temporary or TOAST schemas are prohibited."
                )
            }
            Self::CrossDatabaseAlter(name) => {
                format!("ALTER SEQUENCE cannot reference sequence {name} in another database.")
            }
        }
    }
}
