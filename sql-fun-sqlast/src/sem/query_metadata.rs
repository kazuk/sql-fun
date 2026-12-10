//! Read-only facts derived from the existing completed semantic traversal.

use crate::sem::TableId;
use crate::{
    names::FullName,
    sem::{AnalysisError, ParseContext as SemParseContext, SemAst, ViewId},
};

/// Relation identities already established by semantic analysis.
/// This does not add CRUD attribution or repeat name lookup.
#[derive(Default)]
pub struct QueryMetadata {
    relations: Vec<FullName>,
}

impl QueryMetadata {
    /// Inspect an analyzed SELECT or DML statement without changing its model.
    pub fn from_statement(
        context: &impl SemParseContext,
        statement: &SemAst,
    ) -> Result<Self, AnalysisError> {
        let mut collector = RelationMetadata {
            context,
            metadata: Self::default(),
        };
        if let Some(merge) = statement.as_merge() {
            merge.clone().walk(&mut collector)?;
        } else if statement.result_columns().is_some() {
            statement.clone().walk_nested_command(&mut collector)?;
        }
        Ok(collector.metadata)
    }
    /// Distinct relation identities in semantic traversal order.
    #[must_use]
    pub fn relations(&self) -> &[FullName] {
        &self.relations
    }
}
struct RelationMetadata<'a, C> {
    context: &'a C,
    metadata: QueryMetadata,
}

impl<C: SemParseContext> crate::sem::traversal::SemanticVisitorMut for RelationMetadata<'_, C> {
    fn table_identity(&mut self, id: TableId) {
        if let Some((name, _)) = self.context.get_table_by_id(id) {
            self.relation_identity(name);
        }
    }

    fn view_identity(&mut self, id: ViewId) {
        if let Some((name, _)) = self.context.get_view_by_id(id) {
            self.relation_identity(name);
        }
    }

    fn relation_identity(&mut self, name: &FullName) {
        if !self.metadata.relations.contains(name) {
            self.metadata.relations.push(name.clone());
        }
    }
}

impl QueryMetadata {
    /// Report unresolved application input bindings through the shared diagnostic owner.
    /// This inspects existing inference results and does not solve constraints again.
    /// Contradictory (empty) domains retain their existing conflict diagnostics.
    pub fn report_unresolved_parameters(
        context: &mut impl SemParseContext,
    ) -> Result<(), AnalysisError> {
        let unresolved = context
            .parameter_constraints()
            .unresolved_binding_problems(context);
        for problem in unresolved {
            context.report_problem(problem)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod unresolved_parameter_tests {
    use crate::{
        sem::{
            AnalysisError, InputTypeConstraint, ParameterConstraints, ParseContext, PgBuiltInType,
            TypeReference, parameter_constraints::ConstraintGraph, query_metadata::QueryMetadata,
        },
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::unrestricted(None, true)]
    #[case::non_singleton(Some(2), true)]
    #[case::singleton(Some(1), false)]
    #[case::empty(Some(0), false)]
    fn finalization_preserves_domains_and_reports_only_missing_bindings(
        #[case] candidate_count: Option<usize>,
        #[case] unresolved: bool,
    ) -> Result<(), AnalysisError> {
        let types = [PgBuiltInType::int4(), PgBuiltInType::text()].map(|ty| {
            TypeReference::concrete_type_ref(ty.full_name().expect("nominal type identity"), false)
        });
        let domain = if let Some(count) = candidate_count {
            InputTypeConstraint::types(types[..count].to_vec())
        } else {
            InputTypeConstraint::any()
        };
        let mut graph = ConstraintGraph::default();
        let parameter = graph.parameter(2);
        graph.restrict(parameter, &domain);
        let constraints = ParameterConstraints::from_graph(&graph);
        let mut context = TestParseContext::default();
        context.set_parameter_constraints(&constraints);

        QueryMetadata::report_unresolved_parameters(&mut context)?;

        assert_eq!(
            context
                .parameter_constraints()
                .parameter(2)
                .unwrap()
                .constraint(),
            &domain
        );
        assert_eq!(context.reported_problem_count(), usize::from(unresolved));
        if unresolved {
            assert!(context.has_reported_problem("parameter_type_unresolved"));
        }
        Ok(())
    }
}
