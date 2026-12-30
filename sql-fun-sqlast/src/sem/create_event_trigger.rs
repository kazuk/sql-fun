mod event;
mod tags;

pub use self::event::EventTriggerEvent;

use crate::{ast::Change, sem::EventTriggerAction};
use ::sql_fun_core::analysis_problem::{AnalysisProblem, TriggerProblem};

use crate::{
    AstAndContextPair,
    ast::{EventTrigger, ObjectKind},
    context::{
        ParseContext, RoutineId,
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

/// Validated event trigger declaration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EventTriggerDefinition {
    name: String,
    event: EventTriggerEvent,
    tags: Option<Vec<String>>,
    function: RoutineId,
}

impl EventTriggerDefinition {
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
    pub const fn function(&self) -> RoutineId {
        self.function
    }
}

/// Resolved event trigger modification, including rejected requests and IF EXISTS misses.
#[derive(Clone, Debug)]
pub struct EventTriggerChange {
    name: String,
    action: EventTriggerAction,
    target_resolved: bool,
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
    /// Whether the target was found during analysis.
    #[must_use]
    pub const fn target_resolved(&self) -> bool {
        self.target_resolved
    }
    /// Reason for rejection, absent on an IF EXISTS miss.
    #[must_use]
    pub const fn problem(&self) -> Option<&TriggerProblem> {
        self.problem.as_ref()
    }
    /// Whether this request changes a resolved object.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.target_resolved && self.problem.is_none()
    }

    pub(crate) fn analyze(
        syntax: &Change,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            name: syntax.name().to_owned(),
            action: syntax.action().clone(),
            target_resolved: context.event_trigger(syntax.name()).is_some(),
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
        if !self.target_resolved {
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
        let id = context
            .event_trigger_id(self.name())
            .expect("resolved event trigger");
        let root = event_trigger_removal(id);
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
        if !self.is_applicable() {
            return Ok(());
        }
        match &self.action {
            EventTriggerAction::Drop(_) => context.remove_event_trigger(self),
            _ => context.apply_event_trigger_change(self),
        }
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
        let (resolved, routine_problem) =
            resolve_routine(syntax.function().parts(), &target, context);
        problems.extend(routine_problem);
        for problem in &problems {
            context.report_analysis_problem(AnalysisProblem::trigger(problem))?;
        }
        let applicability = match (event_definition, &resolved) {
            (Ok((event, tags)), Some((_, function))) if problems.is_empty() => {
                Ok(EventTriggerDefinition {
                    name: syntax.name().to_owned(),
                    event,
                    tags: tags.map(<[String]>::to_vec),
                    function: *function,
                })
            }
            _ => Err(problems),
        };
        Ok(Self {
            name: syntax.name().to_owned(),
            function: resolved.map(|(identity, _)| identity),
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
) -> (
    Option<(OwnershipIdentity, RoutineId)>,
    Option<TriggerProblem>,
) {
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
    (Some((identity, routine.routine_id())), problem)
}
