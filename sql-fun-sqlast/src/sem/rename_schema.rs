use crate::sem::problem::CreationProblem;
use crate::{
    StringSpan,
    ast::{self, ObjectKind},
    context::{ParseContext, SchemaId},
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, OwnershipIdentity, SemAst,
        SourcePathWithSpan, ownership::RequestedIdentity, traversal::SemanticVisitor,
    },
};

/// A PostgreSQL schema rename and its original binding.
#[derive(Clone, Debug)]
pub struct RenameSchema {
    original: FullName,
    destination: String,
    resolved: Option<SchemaId>,
    applicable: bool,
    source: Option<SourcePathWithSpan>,
}

impl RenameSchema {
    pub(crate) const fn schema_id(&self) -> Option<SchemaId> {
        self.resolved
    }

    /// Requested source schema.
    pub fn original(&self) -> &str {
        self.original.name().as_str()
    }

    /// Requested new schema name.
    pub fn destination(&self) -> &str {
        &self.destination
    }

    /// Location of the rename.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    /// Whether the rename passed catalog checks.
    pub const fn is_applicable(&self) -> bool {
        self.applicable
    }

    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if self.resolved.is_some() {
            visitor.schema_namespace(&self.original)?;
        }
        Ok(())
    }

    pub(super) fn analyze(
        ast: &ast::RenameSchema,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let original = FullName::from_local_name(ast.original());
        let resolved = context.schema_id(ast.original());
        let source = context.get_source_path_with_span().cloned();
        let applicable = if resolved.is_none() {
            let request = RequestedIdentity::new(
                &OwnershipIdentity::named(ObjectKind::SCHEMA, &original),
                &[],
            );

            let target = request.resolve(context);
            context.report_analysis_problem(AnalysisProblem::ownership_target(&target))?;
            false
        } else if context.schema_definition(ast.destination()).is_some() {
            let span = source
                .as_ref()
                .map_or_else(|| StringSpan::new(0, 0), |source| *source.span());
            context.report_analysis_problem(AnalysisProblem::creation(CreationProblem::named(
                &FullName::from_local_name(ast.destination()),
                "schema",
                &span,
            )))?;
            false
        } else {
            true
        };
        Ok(Self {
            original,
            destination: ast.destination().clone(),
            resolved,
            applicable,
            source,
        })
    }

    pub(super) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::RenameSchema,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_rename_schema(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::RenameSchema(statement),
            context,
        ))
    }
}
