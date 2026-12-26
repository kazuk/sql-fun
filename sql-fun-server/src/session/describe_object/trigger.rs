//! Project retained trigger metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, qualified_name, reference, related_references, retained_location,
    },
};

use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTriggerActivation,
    DescribeTriggerAttributes, DescribeTriggerChildren, DescribeTriggerColumn,
    DescribeTriggerCommand, DescribeTriggerConstraint, DescribeTriggerEvent,
    DescribeTriggerEventKind, DescribeTriggerFlags, DescribeTriggerFunction,
    DescribeTriggerGranularity, DescribeTriggerTiming, DescribeTriggerTransition,
};
use ::sql_fun_sqlast::{
    catalog_objects::Trigger,
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    sem::{
        ActivationMode, SemAst, TriggerBody, TriggerEvent, TriggerFunction, TriggerGranularity,
        TriggerTiming,
    },
};

pub(super) struct TriggerTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    definition: &'a Trigger,
}

impl<'a> TriggerTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, definition: &'a Trigger) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::Trigger(definition.identity().clone().into()),
            definition,
        }
    }

    fn postgres_attributes(
        &self,
        attrs: DescribeTriggerAttributes,
        function: &TriggerFunction,
    ) -> DescribeTriggerAttributes {
        let constraint = self.definition.constraint().map(|options| {
            DescribeTriggerConstraint::new(options.relation(self.catalog).map(qualified_name))
                .with_deferrable(options.deferrable())
                .with_initially_deferred(options.initially_deferred())
        });
        let call = DescribeTriggerFunction::new(
            qualified_name(function.name()),
            function.arguments().to_vec(),
        );
        attrs.with_function(call, constraint)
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
        let attrs = DescribeTriggerAttributes::new(
            qualified_name(trigger.identity().name()),
            target,
            timing,
            granularity,
            activation,
            flags,
            trigger.predicate().is_some(),
        )
        .with_partition_parent(match trigger.partition_parent() {
            Some(id) => reference(
                self.catalog,
                &DependencyIdentity::Trigger(id.clone().into()),
            ),
            None => None,
        });
        let attrs = match function {
            Some(function) => self.postgres_attributes(attrs, function),
            None => attrs,
        };
        let missing_from = trigger
            .constraint()
            .zip(attrs.constraint().as_ref())
            .is_some_and(|(binding, projected)| {
                binding.has_relation() && projected.relation().is_none()
            });
        Ok(if attrs.target().is_none() || missing_from {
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
        Ok(child_metadata(events, transitions, self.definition.body()))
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

#[cfg(test)]
mod test_trigger_attributes {
    use crate::{
        session::describe_object::{DescribeTarget, trigger::TriggerTarget},
        test_helpers::trigger_project,
    };
    use ::sql_fun_server_api::payloads::DescribeMetadata;
    use ::sql_fun_sqlast::{
        PostgresDialect,
        context::{BaseContext, TriggerInfoRead},
        names::FullName,
        sem::TriggerIdentity,
    };

    #[test]
    fn constraint_from_distinguishes_omission_from_an_unavailable_binding() {
        let project = trigger_project();
        let (args, metadata) = project.schema_environment();
        let base = BaseContext::new(&args, &metadata).unwrap().into();
        let owner = project.schema(
            "owner.sql",
            "
            CREATE TABLE public.items (id int4);
            CREATE FUNCTION public.audit() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';",
        );
        let owner =
            PostgresDialect::parse_schema_file(&owner, &base, &mut None, &args, &metadata).unwrap();
        let dump = project.schema(
            "triggers.sql",
            "
            CREATE TABLE public.source_items (id int4);
            CREATE CONSTRAINT TRIGGER linked AFTER UPDATE ON public.items FROM public.source_items
                DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.audit();
            CREATE CONSTRAINT TRIGGER standalone AFTER UPDATE ON public.items
                FOR EACH ROW EXECUTE FUNCTION public.audit();",
        );
        let parsed = PostgresDialect::parse_schema_file(
            &dump,
            owner.base_context(),
            &mut None,
            &args,
            &metadata,
        )
        .unwrap();
        let catalog = parsed.base_context();
        let definition = |name: &str| {
            catalog
                .trigger(&TriggerIdentity::postgres(
                    &FullName::with_schema("public", "items"),
                    &FullName::with_schema("public", name),
                ))
                .unwrap()
        };
        let linked = definition("linked");
        let Ok(DescribeMetadata::Present(attrs)) = TriggerTarget::new(catalog, linked).attributes()
        else {
            panic!("expected resolved FROM")
        };
        let constraint = attrs.constraint().as_ref().unwrap();
        assert_eq!(
            constraint.relation().as_ref().unwrap(),
            &["public", "source_items"]
        );
        assert!(*constraint.deferrable());
        assert!(*constraint.initially_deferred());

        // Only the owner is visible in the earlier layer.
        let earlier = owner.base_context();
        let Ok(DescribeMetadata::Partial(attrs)) = TriggerTarget::new(earlier, linked).attributes()
        else {
            panic!("missing FROM binding must be partial")
        };
        assert!(attrs.target().is_some());
        let constraint = attrs.constraint().as_ref().unwrap();
        assert!(constraint.relation().is_none());
        assert!(*constraint.initially_deferred());
        let Ok(DescribeMetadata::Present(attrs)) =
            TriggerTarget::new(earlier, definition("standalone")).attributes()
        else {
            panic!("omitting FROM is complete")
        };
        assert!(attrs.constraint().as_ref().unwrap().relation().is_none());
    }
}

fn child_metadata(
    events: Vec<DescribeTriggerEvent>,
    transitions: Vec<DescribeTriggerTransition>,
    body: &TriggerBody,
) -> DescribeMetadata<DescribeTriggerChildren> {
    let commands = match body {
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
    if partial {
        DescribeMetadata::Partial(children)
    } else {
        DescribeMetadata::Present(children)
    }
}

#[cfg(test)]
mod test_child_metadata {
    use crate::session::describe_object::trigger::child_metadata;
    use ::sql_fun_server_api::payloads::{DescribeMetadata, DescribeTriggerCommand};
    use ::sql_fun_sqlast::sem::{SemAst, TriggerBody};

    #[test]
    fn unresolved_command_preserves_its_position_and_marks_children_partial() {
        let body = TriggerBody::commands(&[SemAst::UnresolvedStatement]);
        let DescribeMetadata::Partial(children) = child_metadata(vec![], vec![], &body) else {
            panic!("an unresolved command leaves children incomplete");
        };
        assert!(matches!(
            children.commands().as_deref(),
            Some([DescribeTriggerCommand::Unknown])
        ));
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
