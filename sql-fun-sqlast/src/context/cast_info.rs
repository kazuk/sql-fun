use std::collections::HashSet;

use crate::sem::{ResolvedCast, TypeReference};

/// Catalog lookup for declared casts and resolved conversion operations.
pub trait CastInfoRead {
    /// Whether a declared cast object exists for this exact type pair.
    /// Implicit conversions, identity conversions and synthetic coercions do not qualify.
    fn has_declared_cast(&self, _source: &TypeReference, _target: &TypeReference) -> bool {
        false
    }

    /// Enumerate source types accepted by a cast to `target`, including identity.
    ///
    /// `explicit` selects explicit-cast eligibility; otherwise only implicit
    /// casts are included. This does not compose transitive cast paths.
    fn cast_sources(&self, target: &TypeReference, explicit: bool) -> HashSet<TypeReference>;

    /// Identity and explicitly declared implicit-cast sources for a known target.
    /// Unlike `cast_sources`, this must not enumerate catalog types to discover
    /// potential nominal/domain sources. Encountered SQL types are checked
    /// separately with `get_implicit_cast`.
    fn declared_implicit_cast_sources(&self, target: &TypeReference) -> HashSet<TypeReference>;

    /// Resolve a direct assignment conversion, distinct from explicit coercion.
    fn get_assignment_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        self.get_explicit_cast(source, target)
            .filter(|cast| cast.context().use_in_assignment())
    }

    /// Source types eligible for assignment to `target`, including identity.
    fn assignment_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        let mut sources: HashSet<_> = self
            .cast_sources(target, true)
            .into_iter()
            .filter(|source| self.get_assignment_cast(source, target).is_some())
            .collect();
        sources.insert(target.clone());
        sources
    }

    /// Resolve an operation eligible for explicit coercion.
    fn get_explicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast>;

    /// Resolve an operation eligible for implicit coercion.
    fn get_implicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast>;

    /// List finite implicit targets derived from `source_type`.
    /// Domain sources include their base-derived targets. Domain declarations
    /// are not discovered as speculative targets; callers check SQL-established
    /// target domains with `get_implicit_cast` instead.
    fn get_implicit_castable(&self, source_type: &TypeReference) -> HashSet<TypeReference>;
}
