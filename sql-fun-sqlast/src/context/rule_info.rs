use std::sync::Arc;

use crate::{
    catalog_objects::View,
    context::{
        BaseParseContext, ParseContext, SchemaFileContext, TableInfoWrite,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    names::{FullName, TableName, ViewName},
    sem::{
        AnalysisError, AnalysisProblem, CreateRule, RuleIdentity, RuleReferences,
        problem::RuleProblem,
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
        _source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        self.0.remove_rule(context)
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
    /// Read the current layer: missing entry, cancellation, or analyzed definition.
    fn local_rule(&self, _identity: &RuleIdentity) -> Option<Option<&CreateRule>> {
        None
    }
    /// Backing parent layer, if one exists.
    fn rule_parent(&self) -> Option<&dyn RuleInfoRead> {
        None
    }
    /// Look up an exact identity, stopping at a cancellation in any layer.
    fn rule(&self, identity: &RuleIdentity) -> Option<&CreateRule> {
        rule_entry(self, identity)?
    }
}

pub(crate) fn rule_entry<'a, C: RuleInfoRead + ?Sized>(
    catalog: &'a C,
    identity: &RuleIdentity,
) -> Option<Option<&'a CreateRule>> {
    if let Some(entry) = catalog.local_rule(identity) {
        Some(entry)
    } else {
        rule_entry(catalog.rule_parent()?, identity)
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
    /// Store an analyzed definition or cancellation in this layer.
    fn store_rule(&mut self, identity: &RuleIdentity, definition: Option<&CreateRule>);
    /// Store a cloned view whose rule links were explicitly updated.
    fn store_rule_view(&mut self, target: &FullName, view: &View);

    /// Register the supplied analyzed rule, replacing a cancellation.
    fn register_rule(mut self, rule: &CreateRule) -> Result<Self, AnalysisError> {
        self.store_rule(rule.identity(), Some(rule));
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
    pub(crate) fn remove_rule(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        if let Some(target) = self.current_target(context).cloned() {
            self.update_rule_link(context, &target, false)?;
        }
        context.store_rule(self, None);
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
    /// Currently effective analyzed definitions, in attachment order.
    /// Tombstones are excluded, and replacement uses the current definition.
    pub fn resolve<'a>(
        &self,
        context: &'a (impl BaseParseContext + ?Sized),
    ) -> Vec<&'a CreateRule> {
        self.identities()
            .iter()
            .filter_map(|identity| context.rule(identity))
            .collect()
    }
}
