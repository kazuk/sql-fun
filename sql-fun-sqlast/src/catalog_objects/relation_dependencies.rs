use crate::{
    catalog_objects::{Rule, Trigger},
    context::{BaseParseContext, dependency::DependencyIdentity},
    sem::AnalysisError,
};

/// Rules and triggers owned by an installed relation.
pub trait RelationDependencies {
    /// Identity used to look up the relation in the dependency graph.
    fn dependency_identity(&self) -> DependencyIdentity;
    /// Installed rules owned by a relation, resolved through the dependency graph.
    fn owned_rules<'a>(
        &self,
        context: &'a dyn BaseParseContext,
    ) -> Result<Vec<&'a Rule>, AnalysisError> {
        let owner = &self.dependency_identity();
        let mut rules = Vec::new();
        for edge in context.registered_dependents(owner) {
            if let DependencyIdentity::Rule(identity) = edge.dependent() {
                let rule = context.rule(identity).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("registered dependent rule is absent")
                })?;
                if rule.identity().dependency_owner().as_ref() == Some(owner) {
                    rules.push(rule);
                }
            }
        }
        Ok(rules)
    }

    /// Installed triggers owned by a relation, resolved through the dependency graph.
    fn owned_triggers<'a>(
        &self,
        context: &'a dyn BaseParseContext,
    ) -> Result<Vec<&'a Trigger>, AnalysisError> {
        let owner = &self.dependency_identity();
        let mut triggers = Vec::new();
        for edge in context.registered_dependents(owner) {
            if let DependencyIdentity::Trigger(identity) = edge.dependent() {
                let trigger = context.trigger(identity).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("registered dependent trigger is absent")
                })?;
                if let Some(target) = trigger.target_binding()
                    && target.dependency_identity().as_ref() == Some(owner)
                {
                    triggers.push(trigger);
                }
            }
        }
        Ok(triggers)
    }
}
