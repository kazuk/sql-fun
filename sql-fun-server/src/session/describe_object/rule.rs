//! Project retained PostgreSQL rewrite rule metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, related_references, relation_token, resource_name, retained_location,
    },
};

use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeObjectReference, DescribeReference,
    DescribeRuleAction, DescribeRuleActivation, DescribeRuleAttributes, DescribeRuleEvent,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext,
    dependency::{DependencyEdge, DependencyIdentity},
};
use ::sql_fun_sqlast::{
    names::FullName,
    sem::{ActivationMode, CreateRule, RuleEvent, SemAst},
};

pub(super) struct RuleTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    parent: &'a FullName,
    definition: &'a CreateRule,
}

impl<'a> RuleTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        parent: &'a FullName,
        definition: &'a CreateRule,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::Rule(definition.identity().clone().into()),
            parent,
            definition,
        }
    }
}

impl DescribeTarget for RuleTarget<'_> {
    type Attributes = DescribeRuleAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        let Some(source) = self.definition.source() else {
            return DescribeMetadata::NotRetained;
        };
        retained_location(source).map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let rule = self.definition;
        let Some(kind) = self.catalog.object_kind(self.parent) else {
            return Ok(DescribeMetadata::NotRetained);
        };
        let parent = format!("{}:{}", relation_token(kind), resource_name(self.parent));
        let event = match rule.event() {
            RuleEvent::Select => DescribeRuleEvent::select(),
            RuleEvent::Insert => DescribeRuleEvent::insert(),
            RuleEvent::Update => DescribeRuleEvent::update(),
            RuleEvent::Delete => DescribeRuleEvent::delete(),
        };
        let activation = match rule.activation() {
            ActivationMode::Ordinary => DescribeRuleActivation::ordinary(),
            ActivationMode::Disabled => DescribeRuleActivation::disabled(),
            ActivationMode::Always => DescribeRuleActivation::always(),
            ActivationMode::Replica => DescribeRuleActivation::replica(),
        };
        let attributes = DescribeRuleAttributes::new(
            DescribeObjectReference::from(parent.as_str()),
            rule.identity().name().name().as_str(),
            event,
            activation,
            rule.actions().iter().map(action_kind).collect(),
        )
        .with_replaces(rule.replaces())
        .with_instead(rule.instead())
        .with_has_predicate(rule.predicate().is_some());
        Ok(rule_attributes(attributes))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependencies(&self.identity)
                .iter()
                .map(DependencyEdge::target),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependents(&self.identity)
                .iter()
                .map(DependencyEdge::dependent),
        )
    }
}

const fn action_kind(action: &SemAst) -> DescribeRuleAction {
    match action {
        SemAst::SelectStatement(_) => DescribeRuleAction::select(),
        SemAst::InsertStatement(_) => DescribeRuleAction::insert(),
        SemAst::UpdateStatement(_) => DescribeRuleAction::update(),
        SemAst::DeleteStatement(_) => DescribeRuleAction::delete(),
        _ => DescribeRuleAction::unknown(),
    }
}

fn rule_attributes(attributes: DescribeRuleAttributes) -> DescribeMetadata<DescribeRuleAttributes> {
    if attributes
        .actions()
        .iter()
        .any(|action| matches!(action, DescribeRuleAction::Unknown))
    {
        DescribeMetadata::Partial(attributes)
    } else {
        DescribeMetadata::Present(attributes)
    }
}

#[cfg(test)]
mod test_rule_attributes {
    use crate::session::describe_object::rule::{action_kind, rule_attributes};
    use ::sql_fun_server_api::payloads::{
        DescribeMetadata, DescribeObjectReference, DescribeRuleAction, DescribeRuleActivation,
        DescribeRuleAttributes, DescribeRuleEvent,
    };
    use ::sql_fun_sqlast::sem::SemAst;

    #[test]
    fn unresolved_action_preserves_position_and_marks_attributes_partial() {
        let attributes = DescribeRuleAttributes::new(
            DescribeObjectReference::from("table:public.items"),
            "audit",
            DescribeRuleEvent::update(),
            DescribeRuleActivation::ordinary(),
            vec![
                DescribeRuleAction::insert(),
                action_kind(&SemAst::UnresolvedStatement),
            ],
        );
        let DescribeMetadata::Partial(summary) = rule_attributes(attributes) else {
            panic!("an unresolved statement leaves the action summary incomplete");
        };
        assert!(matches!(
            summary.actions().as_slice(),
            [DescribeRuleAction::Insert, DescribeRuleAction::Unknown]
        ));
    }
}
