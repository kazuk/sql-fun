use std::sync::Arc;

use crate::{
    catalog_objects::{Rule, View},
    context::{
        BaseParseContext, ParseContext, SchemaFileContext, TableInfoWrite,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    names::{FullName, TableName, ViewName},
    sem::{
        AnalysisError, AnalysisProblem, CreateRule, RuleIdentity, RuleReferences,
        SourcePathWithSpan, problem::RuleProblem,
    },
};

#[derive(Debug)]
pub(super) struct DependentRule(Arc<RuleIdentity>);

impl DependentRule {
    pub(super) const fn new(identity: Arc<RuleIdentity>) -> Self {
        Self(identity)
    }
}

impl CatalogDependent for DependentRule {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        self.0.remove_rule(context, source.source_span())
    }
}

/// Read named rules through context layers without falling through tombstones.
///
/// Rule names belong to their target relation. `RuleInfoRead::rule` retrieves an
/// exact `RuleIdentity`; `Table::rules`, `CreateView::rules` and
/// `View::rules` expose target links whose `resolve` method yields the
/// effective analyzed definitions.
///
pub trait RuleInfoRead {
    /// Effective entry, distinguishing cancellation from absence.
    fn rule_entry(&self, _identity: &RuleIdentity) -> Option<Option<&Rule>> {
        None
    }
    /// Look up an exact identity, stopping at a cancellation in any layer.
    fn rule(&self, identity: &RuleIdentity) -> Option<&Rule> {
        self.rule_entry(identity).flatten()
    }
}

/// Explicit definition and target-link operations selected by rule DDL.
///
/// `RuleInfoWrite` provides explicit registration, cancellation and target-link
/// updates, with shared defaults for layered lookup and association. Resolving
/// alone has no catalog effects. Applying a valid statement registers its
/// definition and target link in the current layer; replacement leaves frozen
/// parents and siblings intact.
///
pub trait RuleInfoWrite: BaseParseContext + TableInfoWrite + Sized {
    /// Store an installed rule or cancellation in this layer.
    fn store_rule(&mut self, identity: &RuleIdentity, definition: Option<&Rule>);
    /// Remove a rule with the initiating DDL location when available.
    fn remove_rule_definition(
        &mut self,
        identity: &RuleIdentity,
        source: Option<&SourcePathWithSpan>,
    );
    /// Store a cloned view whose rule links were explicitly updated.
    fn store_rule_view(&mut self, target: &FullName, view: &View);

    /// Register the supplied analyzed rule, replacing a cancellation.
    fn register_rule(self, rule: &CreateRule) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        self.register_rule_with_activation(rule, false)
    }

    /// Register a CREATE RULE while retaining an existing rule's activation.
    fn register_rule_replacement(self, rule: &CreateRule) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        self.register_rule_with_activation(rule, true)
    }

    /// Register a rule, optionally preserving the previous activation mode.
    fn register_rule_with_activation(
        mut self,
        rule: &CreateRule,
        preserve: bool,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let installed = Rule::from_registration(rule, &self, preserve);
        self.store_rule(rule.identity(), Some(&installed));
        Ok(self)
    }
    /// Mask an identity. DDL must separately request target-link removal.
    fn cancel_rule(mut self, identity: &RuleIdentity) -> Result<Self, AnalysisError> {
        self.store_rule(identity, None);
        Ok(self)
    }
    /// Attach an explicitly supplied identity to a cloned target in this layer.
    fn associate_rule(
        self,
        target: &FullName,
        identity: &RuleIdentity,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        self.update_rule_link(target, identity, true)
    }
    /// Remove an explicitly supplied target link, without inferring a DROP.
    fn dissociate_rule(
        self,
        target: &FullName,
        identity: &RuleIdentity,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        self.update_rule_link(target, identity, false)
    }
    /// Update a target link using the caller's explicit association decision.
    fn update_rule_link(
        mut self,
        target: &FullName,
        identity: &RuleIdentity,
        associate: bool,
    ) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        identity.update_rule_link(&mut self, target, associate)?;
        Ok(self)
    }
}

impl RuleIdentity {
    pub(crate) fn remove_rule(
        &self,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        if let Some(target) = self.current_target(context).cloned() {
            self.update_rule_link(context, &target, false)?;
        }
        context.remove_rule_definition(self, source);
        Ok(())
    }

    fn update_rule_link(
        &self,
        context: &mut impl ParseContext,
        target: &FullName,
        associate: bool,
    ) -> Result<(), AnalysisError> {
        let binding = self.clone().bind_in_catalog(context);
        let identity = &binding;
        if let Some(mut table) = context.get_table(&TableName::from(target.clone())).cloned() {
            if associate {
                table.associate_rule(identity);
            } else {
                table.dissociate_rule(identity);
            }
            context.insert_create_table(target, &table);
        } else if let Some(mut view) = context.get_view(&ViewName::from_full_name(target)).cloned()
        {
            if associate {
                view.associate_rule(identity);
            } else {
                view.dissociate_rule(identity);
            }
            context.store_rule_view(target, &view);
        } else {
            context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::target(target)))?;
        }
        Ok(())
    }

    pub(crate) fn bind_in_catalog(self, catalog: &impl BaseParseContext) -> Self {
        let Some(name) = self.target() else {
            return self;
        };
        if let Some(table) = catalog.get_table_impl(name) {
            self.with_bound_table(table.id())
        } else if let Some(view) = catalog.get_view_impl(name) {
            self.with_bound_view(view.id())
        } else {
            self
        }
    }

    /// Resolve the current parent name, including table and view renames.
    pub fn current_target<'a>(
        &'a self,
        catalog: &'a (impl BaseParseContext + ?Sized),
    ) -> Option<&'a FullName> {
        if let Some(id) = self.table_id() {
            Some(catalog.get_table_by_id(id)?.0)
        } else if let Some(id) = self.view_id() {
            Some(catalog.get_view_by_id(id)?.0)
        } else {
            self.target()
        }
    }
}

impl RuleReferences {
    /// Currently effective installed rules, in attachment order.
    /// Tombstones are excluded, and replacement uses the current definition.
    pub fn resolve<'a>(&self, context: &'a (impl BaseParseContext + ?Sized)) -> Vec<&'a Rule> {
        self.identities()
            .iter()
            .filter_map(|identity| context.rule(identity))
            .collect()
    }
}
