use crate::{
    catalog_objects::Index,
    context::{BaseParseContext, ParseContext},
    names::{FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, InsertArbiter, InsertConflict, ResolutionFailure,
        problem::InsertProblemKind,
    },
};

/// A completed catalog name lookup, retaining the requested spelling separately
/// from catalog identities (schema-qualified in PostgreSQL). Missing and
/// ambiguous are distinct results.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CatalogNameLookup {
    requested: FullName,
    outcome: LookupOutcome,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
enum LookupOutcome {
    Found(FullName),
    Missing,
    Ambiguous(Vec<FullName>),
}
impl CatalogNameLookup {
    /// Record a unique catalog binding.
    pub fn found(requested: &FullName, resolved: &FullName) -> Self {
        Self {
            requested: requested.clone(),
            outcome: LookupOutcome::found(resolved),
        }
    }
    /// Record a completed lookup with no matching definition.
    pub fn missing(requested: &FullName) -> Self {
        Self {
            requested: requested.clone(),
            outcome: LookupOutcome::missing(),
        }
    }
    /// Record competing definitions after dialect visibility rules are applied.
    pub fn ambiguous(requested: &FullName, candidates: &[FullName]) -> Self {
        Self {
            requested: requested.clone(),
            outcome: LookupOutcome::ambiguous(candidates),
        }
    }
    /// Name supplied by the SQL statement.
    pub const fn requested(&self) -> &FullName {
        &self.requested
    }
    /// Catalog identity, present only for a unique binding.
    pub const fn resolved_name(&self) -> Option<&FullName> {
        self.outcome.resolved_name()
    }
    /// Whether the catalog found no visible definition.
    pub const fn is_missing(&self) -> bool {
        self.outcome.is_missing()
    }
    /// Competing catalog identities, present only for an ambiguous lookup.
    pub fn ambiguous_candidates(&self) -> Option<&[FullName]> {
        self.outcome.ambiguous_candidates()
    }
}
impl LookupOutcome {
    fn found(name: &FullName) -> Self {
        Self::Found(name.clone())
    }
    const fn missing() -> Self {
        Self::Missing
    }
    fn ambiguous(names: &[FullName]) -> Self {
        Self::Ambiguous(names.to_vec())
    }
    const fn resolved_name(&self) -> Option<&FullName> {
        if let Self::Found(name) = self {
            Some(name)
        } else {
            None
        }
    }
    const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }
    fn ambiguous_candidates(&self) -> Option<&[FullName]> {
        if let Self::Ambiguous(names) = self {
            Some(names)
        } else {
            None
        }
    }
}

/// A completed arbiter lookup or an explicit catalog diagnostic.
/// Missing view metadata must not masquerade as a completed empty inference.
#[derive(Debug, Clone)]
pub struct ConflictArbiterInference(Result<Vec<InsertArbiter>, Box<AnalysisProblem>>);
impl ConflictArbiterInference {
    /// Record completed inference, including a genuine no-match result.
    pub fn complete(arbiters: &[InsertArbiter]) -> Self {
        Self(Ok(arbiters.to_vec()))
    }
    pub(crate) fn problem(problem: &AnalysisProblem) -> Self {
        Self(Err(Box::new(problem.clone())))
    }
    /// Consume the lookup while preserving an incomplete catalog diagnostic.
    pub fn into_result(self) -> Result<Vec<InsertArbiter>, Box<AnalysisProblem>> {
        self.0
    }
}

/// Existing catalog support, shared by production contexts until extractor
/// metadata can provide index modifiers and predicate implication services.
pub(crate) fn infer_from_catalog(
    context: &impl BaseParseContext,
    table: &TableName,
    conflict: &InsertConflict,
) -> Result<ConflictArbiterInference, AnalysisError> {
    if conflict.has_modifiers() {
        todo!("catalog index modifier eligibility metadata");
    }
    let arbiters = if let Some(columns) = conflict.inference_columns() {
        context
            .get_table(table)
            .expect("bound INSERT destination")
            .infer_insert_arbiters(table, &columns)
    } else {
        Vec::new()
    };
    let mut inferred = CatalogArbiters {
        arbiters,
        needs_implication: false,
    };
    inferred.add_indexes(&context.indexes_for_table(table), conflict)?;
    Ok(inferred.finish())
}

struct CatalogArbiters {
    arbiters: Vec<InsertArbiter>,
    needs_implication: bool,
}

impl CatalogArbiters {
    fn add_indexes(
        &mut self,
        indexes: &[&Index],
        conflict: &InsertConflict,
    ) -> Result<(), AnalysisError> {
        for index in indexes {
            // Unnamed keys are already represented by their column or table constraint.
            if index.is_unnamed_key() {
                continue;
            }
            if let Some(eligible) = index.matches_inference(conflict)? {
                if eligible && !InsertArbiter::contains_backing_index(&self.arbiters, index.name())
                {
                    self.arbiters.push(InsertArbiter::index(index.name()));
                }
            } else {
                self.needs_implication = true;
            }
        }
        Ok(())
    }

    fn finish(self) -> ConflictArbiterInference {
        if self.arbiters.is_empty() && self.needs_implication {
            todo!("catalog partial-index predicate implication service");
        }
        ConflictArbiterInference::complete(&self.arbiters)
    }
}

impl CatalogNameLookup {
    pub(crate) fn report_insert_problem(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<(), ResolutionFailure> {
        let kind = if self.is_missing() {
            Some(InsertProblemKind::conflict_name_missing())
        } else if self.ambiguous_candidates().is_some() {
            Some(InsertProblemKind::conflict_name_ambiguous())
        } else {
            None
        };
        if let Some(kind) = kind {
            context.report_analysis_problem(AnalysisProblem::insert(
                kind,
                &format!(
                    "conflict target catalog name {} has no unique binding",
                    self.requested()
                ),
            ))?;
        }
        Ok(())
    }
}

crate::sem::definition::definition_struct!(CatalogNameLookup {
    plain: [requested],
    nested: [],
    analysis: [outcome],
});
