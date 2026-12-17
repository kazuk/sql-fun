//! Project retained trigger metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, qualified_name, related_references, retained_location,
    },
};

use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTriggerActivation,
    DescribeTriggerAttributes, DescribeTriggerChildren, DescribeTriggerColumn,
    DescribeTriggerCommand, DescribeTriggerConstraint, DescribeTriggerEvent,
    DescribeTriggerEventKind, DescribeTriggerFlags, DescribeTriggerFunction,
    DescribeTriggerGranularity, DescribeTriggerTiming, DescribeTriggerTransition,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext,
    dependency::{DependencyEdge, DependencyIdentity},
};
use ::sql_fun_sqlast::sem::{
    ActivationMode, CreateTrigger, SemAst, TriggerBody, TriggerEvent, TriggerGranularity,
    TriggerTiming,
};

pub(super) struct TriggerTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    definition: &'a CreateTrigger,
}

impl<'a> TriggerTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, definition: &'a CreateTrigger) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::Trigger(definition.identity().clone().into()),
            definition,
        }
    }
}

impl DescribeTarget for TriggerTarget<'_> {
    type Attributes = DescribeTriggerAttributes;
    type Children = DescribeTriggerChildren;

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
        let trigger = self.definition;
        let target = trigger.target(self.catalog).map(qualified_name);
        let missing_target = target.is_none();
        let timing = match trigger.timing() {
            TriggerTiming::Before => DescribeTriggerTiming::before(),
            TriggerTiming::After => DescribeTriggerTiming::after(),
            TriggerTiming::InsteadOf => DescribeTriggerTiming::instead_of(),
        };
        let granularity = match trigger.granularity() {
            TriggerGranularity::Row => DescribeTriggerGranularity::row(),
            TriggerGranularity::Statement => DescribeTriggerGranularity::statement(),
        };
        let function = trigger.body().function_reference();
        let activation = function.map(|_| match trigger.activation() {
            ActivationMode::Ordinary => DescribeTriggerActivation::ordinary(),
            ActivationMode::Disabled => DescribeTriggerActivation::disabled(),
            ActivationMode::Replica => DescribeTriggerActivation::replica(),
            ActivationMode::Always => DescribeTriggerActivation::always(),
        });
        let flags = DescribeTriggerFlags::default()
            .with_replaces(trigger.replaces())
            .with_if_not_exists(trigger.if_not_exists())
            .with_temporary(trigger.temporary());
        let mut attrs = DescribeTriggerAttributes::new(
            qualified_name(trigger.identity().name()),
            target,
            timing,
            granularity,
            activation,
            flags,
            trigger.predicate().is_some(),
        );
        if let Some(function) = function {
            let constraint = trigger.constraint().map(|c| {
                DescribeTriggerConstraint::new(
                    c.relation(self.catalog).map(qualified_name),
                    c.deferrable(),
                    c.initially_deferred(),
                )
            });
            attrs = attrs.with_function(
                DescribeTriggerFunction::new(
                    qualified_name(function.name()),
                    function.arguments().to_vec(),
                ),
                constraint,
            );
        }
        Ok(if missing_target {
            DescribeMetadata::Partial(attrs)
        } else {
            DescribeMetadata::Present(attrs)
        })
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let events = self.definition.events().iter().map(event).collect();
        let transitions: Vec<_> = self
            .definition
            .transitions()
            .iter()
            .map(|transition| {
                DescribeTriggerTransition::new(
                    transition.name(),
                    transition.is_new(),
                    transition.relation(self.catalog).map(qualified_name),
                )
            })
            .collect();
        let commands = match self.definition.body() {
            TriggerBody::Function(_) => None,
            TriggerBody::Commands(statements) => {
                Some(statements.iter().map(command).collect::<Vec<_>>())
            }
        };
        let partial = transitions
            .iter()
            .any(|transition| transition.relation().is_none())
            || commands.as_ref().is_some_and(|commands| {
                commands
                    .iter()
                    .any(|c| matches!(c, DescribeTriggerCommand::Unknown))
            });
        let children = DescribeTriggerChildren::new(events, transitions, commands);
        Ok(if partial {
            DescribeMetadata::Partial(children)
        } else {
            DescribeMetadata::Present(children)
        })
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

const fn command(action: &SemAst) -> DescribeTriggerCommand {
    match action {
        SemAst::SelectStatement(_) => DescribeTriggerCommand::select(),
        SemAst::InsertStatement(_) => DescribeTriggerCommand::insert(),
        SemAst::UpdateStatement(_) => DescribeTriggerCommand::update(),
        SemAst::DeleteStatement(_) => DescribeTriggerCommand::delete(),
        _ => DescribeTriggerCommand::unknown(),
    }
}

fn event(event: &TriggerEvent) -> DescribeTriggerEvent {
    let kind = match event {
        TriggerEvent::Insert => DescribeTriggerEventKind::insert(),
        TriggerEvent::Update(_) => DescribeTriggerEventKind::update(),
        TriggerEvent::Delete => DescribeTriggerEventKind::delete(),
        TriggerEvent::Truncate => DescribeTriggerEventKind::truncate(),
    };
    DescribeTriggerEvent::new(
        kind,
        event
            .columns()
            .iter()
            .map(|col| DescribeTriggerColumn::new(col.name().as_str(), col.found()))
            .collect(),
    )
}
