//! Installed PostgreSQL rewrite rules.
use crate::{
    context::ParseContext,
    names::{FullName, TableName},
    sem::{
        ActivationMode, AnalysisError, ColumnRename, ColumnRenamer, CreateRule, RelationRenamer,
        RuleDependencies, RuleEvent, RuleIdentity, SemAst, SemScalarExpr, SemanticVisitor,
        SemanticVisitorMut, SourcePathWithSpan, ViewColumnLineage, ViewId, visit_rule_body,
        walk_rule,
    },
};

/// A rewrite rule installed on a table or view.
#[derive(Clone, Debug)]
pub struct Rule {
    activation: ActivationMode,
    identity: RuleIdentity,
    event: RuleEvent,
    instead: bool,
    predicate: Option<SemScalarExpr>,
    actions: Vec<SemAst>,
    dependencies: RuleDependencies,
    source: Option<SourcePathWithSpan>,
    select_lineage: Option<ViewColumnLineage>,
}

impl Rule {
    pub(crate) fn from_definition(definition: &CreateRule, _context: &impl ParseContext) -> Self {
        Self {
            activation: ActivationMode::default(),
            identity: definition.identity().clone(),
            event: definition.event(),
            instead: definition.instead(),
            predicate: definition.predicate().cloned(),
            actions: definition.actions().to_vec(),
            dependencies: definition.dependencies().clone(),
            source: definition.source().cloned(),
            select_lineage: definition.select_lineage().cloned(),
        }
    }

    pub(crate) fn from_registration(
        definition: &CreateRule,
        context: &impl ParseContext,
        preserve: bool,
    ) -> Self {
        let mut rule = Self::from_definition(definition, context);
        if preserve && let Some(existing) = context.rule(definition.identity()) {
            rule.set_activation(existing.activation());
        }
        rule
    }

    /// Effective PostgreSQL activation state.
    #[must_use]
    pub const fn activation(&self) -> ActivationMode {
        self.activation
    }

    pub(crate) const fn set_activation(&mut self, mode: ActivationMode) {
        self.activation = mode;
    }

    pub(crate) fn visit_body_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visit_rule_body(&self.predicate, &self.actions, visitor)
    }

    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        walk_rule(
            &self.identity,
            &mut self.predicate,
            &mut self.actions,
            visitor,
        )
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        if let Some(lineage) = &mut self.select_lineage
            && let Some(action) = self.actions.first()
            && let Some(query) = action.select_statement()
        {
            lineage.rename_column(rename, query)?;
        }
        self.walk(&mut ColumnRenamer::new(rename))?;
        self.retain_dependencies()
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.walk(&mut RelationRenamer::new(old, new))?;
        self.retain_dependencies()
    }

    pub(crate) fn for_registration(&self, identity: RuleIdentity) -> Self {
        Self {
            identity,
            ..self.clone()
        }
    }

    /// Registered object identity.
    #[must_use]
    pub const fn identity(&self) -> &RuleIdentity {
        &self.identity
    }

    /// Owning view binding, when the rule is declared on a view.
    #[must_use]
    pub const fn view_target(&self) -> Option<ViewId> {
        self.identity.view_id()
    }

    /// Name in the rule's registration namespace.
    #[must_use]
    pub fn target<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        self.identity.current_target(context)
    }

    /// Rule event.
    #[must_use]
    pub const fn event(&self) -> RuleEvent {
        self.event
    }

    /// Whether actions replace the triggering operation (otherwise ALSO).
    #[must_use]
    pub const fn instead(&self) -> bool {
        self.instead
    }

    /// Analyzed condition, absent for an unconditional rule.
    #[must_use]
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.predicate.as_ref()
    }

    /// Analyzed actions in source order. An empty slice means DO NOTHING.
    #[must_use]
    pub fn actions(&self) -> &[SemAst] {
        &self.actions
    }

    /// Bound dependencies without repeating name lookup.
    #[must_use]
    pub const fn dependencies(&self) -> &RuleDependencies {
        &self.dependencies
    }

    /// Source location, when provided by the caller.
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn replaces_unconditionally(&self) -> bool {
        self.instead && self.predicate.is_none()
    }

    // PostgreSQL checks INSERT rule product queries and the presence of UPDATE
    // rules on explicit rule/trigger paths. DO NOTHING produces no action query.
    pub(crate) fn blocks_insert_on_conflict(&self) -> bool {
        self.event == RuleEvent::update()
            || (self.event == RuleEvent::insert() && !self.actions.is_empty())
    }

    pub(crate) fn has_returning(&self) -> bool {
        self.actions
            .iter()
            .filter_map(SemAst::rule_returning)
            .any(|columns| !columns.is_empty())
    }
    fn retain_dependencies(&mut self) -> Result<(), AnalysisError> {
        let mut dependencies = RuleDependencies::default();
        self.walk(&mut dependencies)?;
        self.dependencies = dependencies;
        Ok(())
    }
}
