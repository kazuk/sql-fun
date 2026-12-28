use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    names::FullName,
    sem::{
        AlterFunction, AlterProcedure, AnalysisError, CreateFunction, DropFunction, DropProcedure,
        FunctionOverloadCollection, OverloadVariant,
    },
};

/// Identity of a routine overload in the selected catalog.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RoutineId(u64);
impl RoutineId {
    /// Allocate an identity for one routine declaration in a catalog.
    ///
    /// IDs are process-local and should be retained for the lifetime of the declaration.
    #[must_use]
    pub fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("routine identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// get function definition
pub trait FunctionInfoRead {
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

    /// Get function overloads by name.
    ///
    /// Catalog providers must attach a stable routine ID to each overload.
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
