mod event;
mod tags;

pub use event::EventTriggerEvent;

use crate::ast::event_trigger::Change;
use crate::sem::{EventTriggerAction, EventTriggerMode, OwnerSpecification};
use sql_fun_core::analysis_problem::{AnalysisProblem, TriggerProblem};

use crate::{
    AstAndContextPair,
    ast::{ObjectKind, event_trigger::EventTrigger},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, OwnershipIdentity, SemAst, TypeReference, search_path::postgres_local_name,
    },
};

/// Validated event trigger declaration stored in the catalog.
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
        let name = syntax.name();
        let target = context.event_trigger(name).cloned();
        let problem = syntax.action().validate(name, target.is_some(), context);
        if let Some(problem) = &problem {
            context.report_analysis_problem(AnalysisProblem::trigger(problem))?;
        }
        Ok(Self {
            name: name.to_owned(),
            action: syntax.action().clone(),
            target,
            problem,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Change,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let (Some(target), None) = (&statement.target, &statement.problem) {
            statement.action.apply(target, &mut context);
        }
        Ok(AstAndContextPair::new(
            SemAst::event_trigger_change(statement),
            context,
        ))
    }
}

impl EventTriggerAction {
    fn validate(
        &self,
        name: &str,
        found: bool,
        context: &impl ParseContext,
    ) -> Option<TriggerProblem> {
        let object = FullName::from_local_name(name);
        match (found, self) {
            (false, Self::Drop(options)) if options.if_exists() => None,
            (false, _) => Some(TriggerProblem::options(
                &object,
                "event trigger does not exist",
            )),
            (_, Self::Rename(new)) if context.event_trigger(new).is_some() => {
                Some(TriggerProblem::options(
                    &FullName::from_local_name(new),
                    "event trigger already exists",
                ))
            }
            (_, Self::Drop(_)) => {
                let member = OwnershipIdentity::named(ObjectKind::EVENT_TRIGGER, &object);
                context
                    .extension_membership(&member)
                    .filter(|ext| context.active_extension() != Some(*ext))
                    .map(|_| {
                        TriggerProblem::options(
                            &object,
                            "cannot drop an event trigger required by an extension",
                        )
                    })
            }
            _ => None,
        }
    }
    fn apply(&self, target: &EventTriggerDefinition, context: &mut impl ParseContext) {
        let mut updated = target.clone();
        match self {
            Self::Mode(mode) => updated.mode = *mode,
            Self::Rename(name) => updated.name.clone_from(name),
            Self::Drop(_) => return context.remove_event_trigger(target.name()),
        }
        context.replace_event_trigger(target.name(), &updated);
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
