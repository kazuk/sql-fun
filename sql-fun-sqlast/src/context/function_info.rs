#[cfg(test)]
use crate::context::RoutineCatalog;
use crate::{
    ast::ObjectKind,
    catalog_objects::Function,
    context::{
        FrozenCatalogAccess, OwnershipInfoRead, ParseContext, RoutineCandidates, RoutineDeletion,
        RoutineEntry, RoutineKey, SearchPathRead, TypeInfoRead,
    },
    sem::{ExactFunction, SamplingMethodLookup, TypeReference, expand_search_path_inst},
};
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
pub trait FunctionInfoRead: SearchPathRead + OwnershipInfoRead + TypeInfoRead {
    /// get `CREATE FUNCTION` statement by function name
    fn get_function_by_name(&self, name: &FullName) -> Option<FunctionOverloadCollection> {
        expand_search_path_inst(self, name, |key| self.get_function_impl(key))
    }

    /// Find the first visible overload with the exact input types.
    fn find_exact_function(
        &self,
        name: &FullName,
        arguments: &[Option<TypeReference>],
    ) -> Option<ExactFunction> {
        expand_search_path_inst(self, name, |key| {
            // Lookup must stop at an exact procedure even when expression
            // function lookup omits procedures from its overload collection.
            if self
                .ownership_definitions(ObjectKind::PROCEDURE, key)
                .iter()
                .any(|definition| {
                    definition
                        .identity()
                        .arguments()
                        .is_some_and(|declared| self.same_catalog_signature(declared, arguments))
                })
            {
                return Some(None);
            }
            self.get_function_impl(key)?
                .exact_function(key, |declared| {
                    self.same_catalog_signature(declared, arguments)
                })
                .map(Some)
        })
        .flatten()
    }

    /// get resolved function name
    fn resolve_function_name_with_search_path(&self, fun_name: &FullName) -> FullName {
        if fun_name.schema().is_some() {
            return fun_name.clone();
        }

        expand_search_path_inst(self, fun_name, |key| {
            self.get_function_impl(key).map(|_| key.clone())
        })
        .unwrap_or_else(|| fun_name.clone())
    }

    /// Resolve a TABLESAMPLE handler using the active qualification/search path rules.
    /// Providers must distinguish conclusive absence from unavailable metadata and
    /// return verified `(internal) RETURNS tsm_handler` facts on success. No source
    /// discovery is authorized here. Production acquisition is tracked by #895.
    fn lookup_sampling_method(&self, name: &FullName) -> SamplingMethodLookup;

    #[cfg(test)]
    #[doc(hidden)]
    fn test_routines(&self, access: FrozenCatalogAccess) -> Option<&RoutineCatalog>;

    #[doc(hidden)]
    fn frozen_routine_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &RoutineKey,
    ) -> Option<&RoutineEntry>;

    #[doc(hidden)]
    fn frozen_deleted_routine_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &RoutineKey,
    ) -> Option<(&RoutineEntry, &RoutineDeletion)>;

    #[doc(hidden)]
    fn frozen_routine_key(&self, access: FrozenCatalogAccess, id: RoutineId)
    -> Option<&RoutineKey>;

    #[doc(hidden)]
    fn has_frozen_routine_binding(&self, access: FrozenCatalogAccess, key: &RoutineKey) -> bool;

    #[doc(hidden)]
    fn frozen_routine_candidates(
        &self,
        access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<RoutineCandidates<'_>>;

    /// Enumerate retained routine definitions supplied by this layer.
    fn local_routines(&self, _visit: &mut dyn FnMut(&FullName, &Function));

    /// Whether an exactly qualified routine is an aggregate. Ordinary routines
    /// are the default; catalogs retaining aggregates must override this method.
    /// Callers must first resolve the routine through the selected catalog.
    fn is_aggregate_impl(&self, _name: &FullName) -> bool;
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
    /// apply `create function` statement to current schema
    fn apply_create_function(
        self,
        create_function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        if !create_function.is_applicable() {
            return Ok(self);
        }
        let name = self.apply_default_schema(create_function.name())?;
        self.apply_create_function_impl(&name, create_function, preserves_rows)
    }

    /// Apply a validated procedure change to the selected overload.
    fn apply_alter_procedure(self, statement: &AlterProcedure) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_alter_procedure(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_alter_procedure(
        self,
        statement: &AlterProcedure,
    ) -> Result<Self, AnalysisError>;

    /// Apply an analyzed ALTER FUNCTION attribute change to this catalog.
    fn apply_alter_function(self, statement: &AlterFunction) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_alter_function(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_alter_function(
        self,
        statement: &AlterFunction,
    ) -> Result<Self, AnalysisError>;

    /// Apply a validated procedure removal plan.
    fn apply_drop_procedure(self, statement: &DropProcedure) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_drop_procedure(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_drop_procedure(
        self,
        statement: &DropProcedure,
    ) -> Result<Self, AnalysisError>;

    /// Apply an analyzed DROP FUNCTION to this catalog.
    fn apply_drop_function(self, statement: &DropFunction) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            self.apply_validated_drop_function(statement)
        } else {
            Ok(self)
        }
    }

    #[doc(hidden)]
    fn apply_validated_drop_function(self, statement: &DropFunction)
    -> Result<Self, AnalysisError>;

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
