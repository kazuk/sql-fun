mod event;
mod tags;

pub use event::EventTriggerEvent;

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
    function: OwnershipIdentity,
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
    pub const fn function(&self) -> &OwnershipIdentity {
        &self.function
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
