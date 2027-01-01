#[cfg(test)]
use crate::context::RuleCatalog;
use crate::context::{DeletedCatalogBinding, FrozenCatalogAccess, RuleBinding, RuleId};
use std::sync::Arc;

use crate::{
    catalog_objects::Rule,
    context::{
        BaseParseContext, ParseContext, SchemaFileContext, TableInfoWrite,
        dependency::{CatalogDependent, DependencyRemovalSource},
    },
    names::FullName,
    sem::{AnalysisError, CreateRule, RuleIdentity, SourcePathWithSpan},
};

#[derive(Debug)]
pub(crate) struct DependentRule(Arc<RuleIdentity>);

impl DependentRule {
    pub(crate) const fn new(identity: Arc<RuleIdentity>) -> Self {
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
        self.0.remove_rule(context, source.source_span());
        Ok(())
    }
}

/// Read named rules through context layers without falling through tombstones.
/// Rules belonging to a relation can be retrieved through the dependency graph.
pub trait RuleInfoRead {
    #[cfg(test)]
    #[doc(hidden)]
    fn test_rules(&self, access: FrozenCatalogAccess) -> Option<&RuleCatalog>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_rule_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<Option<&RuleBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_deleted_rule_binding(
        &self,
        access: FrozenCatalogAccess,
        key: &String,
    ) -> Option<DeletedCatalogBinding<'_, RuleBinding>>;

    #[doc(hidden)]
    #[allow(
        clippy::ptr_arg,
        reason = "Use the existing layered map key without allocating a new String"
    )]
    fn frozen_rule_key(&self, access: FrozenCatalogAccess, id: RuleId) -> Option<&String>;

    /// Look up an exact identity, stopping at a cancellation in any layer.
    fn rule(&self, _identity: &RuleIdentity) -> Option<&Rule>;
}

/// Registration and removal operations selected by rule DDL.
pub trait RuleInfoWrite: BaseParseContext + TableInfoWrite + Sized {
    /// Store an installed rule or cancellation in this layer.
    fn store_rule(&mut self, identity: &RuleIdentity, definition: Option<&Rule>);
    /// Remove a rule with the initiating DDL location when available.
    fn remove_rule_definition(
        &mut self,
        identity: &RuleIdentity,
        source: Option<&SourcePathWithSpan>,
    );
    /// Register the supplied analyzed rule, replacing a cancellation.
    fn register_rule(self, rule: &CreateRule) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let installed = Rule::from_definition(rule, &self);
        Ok(store_registered_rule(self, &installed))
    }

    /// Register a CREATE RULE while retaining an existing rule's activation.
    fn register_rule_replacement(self, rule: &CreateRule) -> Result<Self, AnalysisError>
    where
        Self: ParseContext,
    {
        let installed = Rule::from_replacement(rule, &self);
        Ok(store_registered_rule(self, &installed))
    }
    /// Mask an identity and remove its dependency registrations.
    fn cancel_rule(mut self, identity: &RuleIdentity) -> Result<Self, AnalysisError> {
        self.store_rule(identity, None);
        Ok(self)
    }
}

fn store_registered_rule<C: RuleInfoWrite>(mut context: C, installed: &Rule) -> C {
    context.store_rule(installed.identity(), Some(installed));
    context
}

impl RuleIdentity {
    pub(crate) fn remove_rule(
        &self,
        context: &mut impl ParseContext,
        source: Option<&SourcePathWithSpan>,
    ) {
        context.remove_rule_definition(self, source);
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
