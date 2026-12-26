mod event;
mod tags;

pub use self::event::EventTriggerEvent;

use crate::{
    ast::Change,
    sem::{EventTriggerAction, EventTriggerMode, OwnerSpecification},
};
use ::sql_fun_core::analysis_problem::{AnalysisProblem, TriggerProblem};

use crate::{
    AstAndContextPair,
    ast::{EventTrigger, ObjectKind},
    catalog_objects::EventTrigger as InstalledEventTrigger,
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyRemovalPlan,
            DependencyRemovalSource,
        },
        event_trigger_removal,
    },
    names::FullName,
    sem::{
        AnalysisError, DropDependencyBehavior, OwnershipIdentity, SemAst, SemanticVisitor,
        SourcePathWithSpan, TypeReference, search_path::postgres_local_name,
    },
};

/// Validated event trigger declaration or pre-change snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventTriggerDefinition {
    name: String,
    event: EventTriggerEvent,
    tags: Option<Vec<String>>,
    mode: EventTriggerMode,
    owner: Option<OwnerSpecification>,
    function: OwnershipIdentity,
}

impl EventTriggerDefinition {
    fn snapshot(trigger: &InstalledEventTrigger) -> Self {
        Self {
            name: trigger.name().to_owned(),
            event: trigger.event(),
            tags: trigger.tags().map(<[String]>::to_vec),
            mode: trigger.mode(),
            owner: trigger.owner().cloned(),
            function: trigger.function().clone(),
        }
    }

    /// Current enablement, including any inherited ALTER.
    #[must_use]
    pub const fn mode(&self) -> EventTriggerMode {
        self.mode
    }
    /// Explicit owner, if specified.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    fn rename(&mut self, name: &str) {
        name.clone_into(&mut self.name);
    }

    const fn change_mode(&mut self, mode: EventTriggerMode) {
        self.mode = mode;
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    /// Database-wide identifier.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Event selected by the declaration.
    #[must_use]
    pub const fn event(&self) -> EventTriggerEvent {
        self.event
    }

    /// Written TAG values in declaration order, when a filter is present.
    #[must_use]
    pub fn tags(&self) -> Option<&[String]> {
        self.tags.as_deref()
    }

    /// The exact zero-input routine bound during analysis.
    #[must_use]
    pub const fn function(&self) -> &OwnershipIdentity {
        &self.function
    }
}

/// Resolved event trigger modification, including rejected requests and IF EXISTS misses.
#[derive(Clone, Debug)]
pub struct EventTriggerChange {
    name: String,
    action: EventTriggerAction,
    target: Option<EventTriggerDefinition>,
    problem: Option<TriggerProblem>,
    removals: Option<DependencyRemovalPlan>,
    source: Option<SourcePathWithSpan>,
}

impl EventTriggerChange {
    /// Requested database-wide name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Original action and options.
    #[must_use]
    pub const fn action(&self) -> &EventTriggerAction {
        &self.action
    }
    /// Binding before application.
    #[must_use]
    pub const fn target(&self) -> Option<&EventTriggerDefinition> {
        self.target.as_ref()
    }
    /// Reason for rejection, absent on an IF EXISTS miss.
    #[must_use]
    pub const fn problem(&self) -> Option<&TriggerProblem> {
        self.problem.as_ref()
    }
    /// Whether this request changes a resolved object.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.target.is_some() && self.problem.is_none()
    }

    pub(crate) fn analyze(
        syntax: &Change,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            name: syntax.name().to_owned(),
            action: syntax.action().clone(),
            target: context
                .event_trigger(syntax.name())
                .map(EventTriggerDefinition::snapshot),
            problem: None,
            source: context.get_source_path_with_span().cloned(),
            removals: None,
        };
        statement.problem = statement.validate(context)?;
        if let Some(problem) = statement.problem() {
            context.report_analysis_problem(AnalysisProblem::trigger(problem))?;
        }
        Ok(statement)
    }

    /// Dependency behavior of a DROP request, including the default RESTRICT.
    #[must_use]
    pub const fn behavior(&self) -> Option<DropDependencyBehavior> {
        match &self.action {
            EventTriggerAction::Drop(options) => {
                Some(DropDependencyBehavior::from_ast(options.behavior()))
            }
            _ => None,
        }
    }

    pub(crate) const fn removals(&self) -> Option<&DependencyRemovalPlan> {
        self.removals.as_ref()
    }

    pub(crate) const fn removal_source(&self) -> DependencyRemovalSource<'_> {
        DependencyRemovalSource::from_event_trigger_drop(self.source.as_ref())
    }

    fn validate(
        &mut self,
        context: &impl ParseContext,
    ) -> Result<Option<TriggerProblem>, AnalysisError> {
        let object = FullName::from_local_name(self.name());
        if self.target.is_none() {
            if matches!(&self.action, EventTriggerAction::Drop(options) if options.if_exists()) {
                return Ok(None);
            }
            return Ok(Some(TriggerProblem::options(
                &object,
                "event trigger does not exist",
            )));
        }
        if let EventTriggerAction::Rename(new) = &self.action
            && context.event_trigger(new).is_some()
        {
            return Ok(Some(TriggerProblem::options(
                &FullName::from_local_name(new),
                "event trigger already exists",
            )));
        }
        if let Some(behavior) = self.behavior() {
            return self.plan_drop(&object, behavior, context);
        }
        Ok(None)
    }

    fn plan_drop(
        &mut self,
        object: &FullName,
        behavior: DropDependencyBehavior,
        context: &impl ParseContext,
    ) -> Result<Option<TriggerProblem>, AnalysisError> {
        let root = event_trigger_removal(self.name());
        let plan = DependencyDropAnalysis::default().resolve_registered_roots(
            context,
            vec![root],
            behavior.is_cascade(),
        )?;
        let plan = match plan {
            Ok(plan) => plan,
            Err(blocker) => {
                let reason = match blocker {
                    DependencyIdentity::Extension(_) => {
                        "cannot drop an event trigger required by an extension"
                    }
                    _ => "cannot drop an event trigger required by another object",
                };
                return Ok(Some(TriggerProblem::options(object, reason)));
            }
        };
        if plan
            .blocking_removal(context, self.removal_source())?
            .is_some()
        {
            return Ok(Some(TriggerProblem::options(
                object,
                "unsupported event trigger dependency removal",
            )));
        }
        self.removals = Some(plan);
        Ok(None)
    }

    fn apply(&self, context: &mut impl ParseContext) -> Result<(), AnalysisError> {
        let (Some(target), None) = (self.target(), self.problem()) else {
            return Ok(());
        };
        let mut updated = target.clone();
        match &self.action {
            EventTriggerAction::Mode(mode) => updated.change_mode(*mode),
            EventTriggerAction::Rename(name) => updated.rename(name),
            EventTriggerAction::Drop(_) => return context.remove_event_trigger(self),
        }
        context.replace_event_trigger(target.name(), &updated)
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Change,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        statement.apply(&mut context)?;
        Ok(AstAndContextPair::new(
            SemAst::event_trigger_change(statement),
            context,
        ))
    }
}

/// PostgreSQL event trigger declaration and its catalog applicability.
#[derive(Clone, Debug)]
pub struct CreateEventTrigger {
    name: String,
    function: Option<OwnershipIdentity>,
    applicability: Result<EventTriggerDefinition, Vec<TriggerProblem>>,
}

impl CreateEventTrigger {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(function) = self.function() {
            visitor.schema_function(function.routine_name())?;
        }
        Ok(())
    }

    /// Database-wide identifier.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Exact routine identity selected during analysis, when resolution succeeded.
    #[must_use]
    pub const fn function(&self) -> Option<&OwnershipIdentity> {
        self.function.as_ref()
    }

    /// Definition to publish or the failures that prevent application.
    #[must_use]
    pub const fn applicability(&self) -> &Result<EventTriggerDefinition, Vec<TriggerProblem>> {
        &self.applicability
    }

    /// Static validation failures that prevent application.
    #[must_use]
    pub fn problems(&self) -> &[TriggerProblem] {
        match &self.applicability {
            Ok(_) => &[],
            Err(problems) => problems,
        }
    }

    /// Whether the declaration can be published to the catalog.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.applicability.is_ok()
    }

    pub(crate) fn analyze(
        syntax: &EventTrigger,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let major = context.postgres_version().map(|version| version.major());
        let mut problems = Vec::new();
        let target = FullName::from_local_name(syntax.name());
        let event_definition = match EventTriggerEvent::resolve(syntax.event(), major) {
            Ok(event) => event
                .validate_tag_filter(syntax.filters(), major)
                .map(|tags| (event, tags)),
            Err(problem) => Err(problem),
        };
        if let Err(problem) = &event_definition {
            problems.push(TriggerProblem::options(&target, problem));
        }
        if context.event_trigger(syntax.name()).is_some() {
            problems.push(TriggerProblem::options(
                &target,
                "event trigger already exists",
            ));
        }
        let (function, routine_problem) =
            resolve_routine(syntax.function().parts(), &target, context);
        problems.extend(routine_problem);
        for problem in &problems {
            context.report_analysis_problem(AnalysisProblem::trigger(problem))?;
        }
        let applicability = match (event_definition, &function) {
            (Ok((event, tags)), Some(function)) if problems.is_empty() => {
                Ok(EventTriggerDefinition {
                    name: syntax.name().to_owned(),
                    event,
                    tags: tags.map(<[String]>::to_vec),
                    mode: EventTriggerMode::Origin,
                    owner: None,
                    function: function.clone(),
                })
            }
            _ => Err(problems),
        };
        Ok(Self {
            name: syntax.name().to_owned(),
            function,
            applicability,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &EventTrigger,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Ok(definition) = statement.applicability() {
            context.register_event_trigger(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateEventTrigger(Box::new(statement)),
            context,
        ))
    }
}

fn resolve_routine(
    parts: &[String],
    target: &FullName,
    context: &impl ParseContext,
) -> (Option<OwnershipIdentity>, Option<TriggerProblem>) {
    let resolved = match postgres_local_name(parts, context) {
        Ok(name) => context.find_exact_function(&name, &[]),
        Err(_) => None,
    };
    let Some(routine) = resolved else {
        return (
            None,
            Some(TriggerProblem::function(parts.join(".").as_str())),
        );
    };
    let identity = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, routine.name(), &[]);
    let expected = TypeReference::concrete_type_ref(
        &FullName::with_schema("pg_catalog", "event_trigger"),
        false,
    );
    let correct_return_type = routine
        .overload()
        .ret_type()
        .as_ref()
        .is_some_and(|ty| ty.same_catalog_type(&expected, context));
    let problem = if correct_return_type {
        None
    } else {
        Some(TriggerProblem::options(
            target,
            &format!(
                "function {} must return pg_catalog.event_trigger",
                routine.name()
            ),
        ))
    };
    (Some(identity), problem)
}
