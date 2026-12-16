use crate::{
    names::FullName,
    sem::{
        AlterFunction, AlterProcedure, AnalysisError, CreateFunction, DropFunction, DropProcedure,
        FunctionOverloadCollection, FunctionTombstone, OverloadVariant, OwnershipIdentity,
    },
};

/// get function definition
pub trait FunctionInfoRead {
    /// Inspect the active tombstone for an exact qualified function identity.
    fn function_tombstone(&self, _identity: &OwnershipIdentity) -> Option<&FunctionTombstone> {
        None
    }

    /// Declared routine identities that can depend on schema-defined row types.
    /// Immutable builtin-only catalogs have no such declarations.
    fn declared_routine_names(&self) -> Vec<FullName> {
        Vec::new()
    }

    /// Whether an exactly qualified routine is an aggregate. Ordinary routines
    /// are the default; catalogs retaining aggregates must override this method.
    /// Callers must first resolve the routine through the selected catalog.
    fn is_aggregate_impl(&self, _name: &FullName) -> bool {
        false
    }
    /// Whether this exact function overload is scalar and preserves source rows
    /// in a view target list. Aggregate/window/set-returning calls return false.
    /// A provider lacking function-kind metadata must remain explicitly unimplemented.
    fn function_preserves_view_rows(&self, name: &FullName, overload: &OverloadVariant) -> bool;

    /// Whether this exactly qualified overload returns a set. This is independent
    /// of aggregate/window classification and view row preservation.
    fn function_returns_set(&self, name: &FullName, overload: &OverloadVariant) -> bool;

    /// get `CREATE FUNCTION` statement by function name
    fn get_function_impl(&self, name: &FullName) -> Option<FunctionOverloadCollection>;
}

/// store and update function info
pub trait FunctionInfoWrite
where
    Self: Sized,
{
    /// Apply a validated procedure change to the selected overload.
    fn apply_alter_procedure(self, statement: &AlterProcedure) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input(
                "catalog does not support ALTER PROCEDURE",
            );
        }
        Ok(self)
    }

    /// Apply an analyzed ALTER FUNCTION attribute change to this catalog.
    fn apply_alter_function(self, statement: &AlterFunction) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input(
                "catalog does not support ALTER FUNCTION attribute change",
            );
        }
        Ok(self)
    }

    /// Apply a validated procedure removal plan.
    fn apply_drop_procedure(self, statement: &DropProcedure) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input(
                "catalog does not support DROP PROCEDURE",
            );
        }
        Ok(self)
    }

    /// Apply an analyzed DROP FUNCTION to this catalog.
    fn apply_drop_function(self, statement: &DropFunction) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input("catalog does not support DROP FUNCTION");
        }
        Ok(self)
    }

    /// Record source function properties separately from its readable signature.
    fn apply_function_view_rows(
        self,
        function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError>;

    /// apply `create function` statement (implementation)
    fn apply_create_function_impl(
        self,
        name: &FullName,
        create_function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError>;
}
