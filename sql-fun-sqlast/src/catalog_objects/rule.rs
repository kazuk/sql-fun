//! Installed PostgreSQL rewrite rules.
use crate::{
    context::ParseContext,
    names::{FullName, TableName},
    sem::{
        ActivationMode, AnalysisError, ColumnRename, CreateRule, RuleDependencies, RuleEvent,
        RuleIdentity, SemAst, SemScalarExpr, SemanticVisitor, SemanticVisitorMut,
        SourcePathWithSpan, ViewId,
    },
};

/// A rewrite rule installed on a table or view.
#[derive(Clone, Debug)]
pub struct Rule {
    definition: CreateRule,
}

impl Rule {
    pub(crate) fn from_definition(definition: &CreateRule, _context: &impl ParseContext) -> Self {
        Self {
            definition: definition.clone(),
        }
    }

    /// Effective PostgreSQL activation state.
    #[must_use]
    pub const fn activation(&self) -> ActivationMode {
        self.definition.activation()
    }

    pub(crate) const fn set_activation(&mut self, mode: ActivationMode) {
        self.definition.set_activation(mode);
    }

    pub(crate) fn visit_body_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.definition.visit_body_references(visitor)
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.definition.walk(visitor)
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.definition.rename_column(rename)
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.definition.rename_relation(old, new)
    }

    pub(crate) fn for_registration(&self, identity: RuleIdentity) -> Self {
        Self {
            definition: self.definition.for_registration(identity),
        }
    }

    /// Registered object identity.
    #[must_use]
    pub const fn identity(&self) -> &RuleIdentity {
        self.definition.identity()
    }

    /// Owning view binding, when the rule is declared on a view.
    #[must_use]
    pub const fn view_target(&self) -> Option<ViewId> {
        self.definition.view_target()
    }

    /// Name in the rule's registration namespace.
    #[must_use]
    pub fn target<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        self.definition.target(context)
    }

    /// Rule event.
    #[must_use]
    pub const fn event(&self) -> RuleEvent {
        self.definition.event()
    }

    /// Whether OR REPLACE was requested.
    #[must_use]
    pub const fn replaces(&self) -> bool {
        self.definition.replaces()
    }

    /// Whether actions replace the triggering operation (otherwise ALSO).
    #[must_use]
    pub const fn instead(&self) -> bool {
        self.definition.instead()
    }

    /// Analyzed condition, absent for an unconditional rule.
    #[must_use]
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.definition.predicate()
    }

    /// Analyzed actions in source order. An empty slice means DO NOTHING.
    #[must_use]
    pub fn actions(&self) -> &[SemAst] {
        self.definition.actions()
    }

    /// Bound dependencies without repeating name lookup.
    #[must_use]
    pub const fn dependencies(&self) -> &RuleDependencies {
        self.definition.dependencies()
    }

    /// Source location, when provided by the caller.
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.definition.source()
    }

    pub(crate) const fn replaces_unconditionally(&self) -> bool {
        self.definition.replaces_unconditionally()
    }

    pub(crate) fn blocks_insert_on_conflict(&self) -> bool {
        self.definition.blocks_insert_on_conflict()
    }

    pub(crate) fn has_returning(&self) -> bool {
        self.definition.has_returning()
    }
}
