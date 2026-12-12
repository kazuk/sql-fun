mod tags;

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

/// PostgreSQL event trigger declaration and its catalog applicability.
#[derive(Clone, Debug)]
pub struct CreateEventTrigger {
    name: String,
    function: Option<OwnershipIdentity>,
    problems: Vec<TriggerProblem>,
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

    /// Static validation failures that prevent application.
    #[must_use]
    pub fn problems(&self) -> &[TriggerProblem] {
        &self.problems
    }

    /// Whether the declaration can be published to the catalog.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.function.is_some() && self.problems.is_empty()
    }

    pub(crate) fn analyze(
        syntax: &EventTrigger,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let major = context.postgres_version().map(|version| version.major());
        let mut problems = Vec::new();
        let target = FullName::from_local_name(syntax.name());
        if let Some(problem) = validate_filters(syntax, major) {
            problems.push(TriggerProblem::options(&target, &problem));
        }
        if context.event_trigger(syntax.name()).is_some() {
            problems.push(TriggerProblem::options(
                &target,
                "event trigger already exists",
            ));
        }
        let resolved = match postgres_local_name(syntax.function().parts(), context) {
            Ok(name) => context.find_exact_function(&name, &[]),
            Err(_) => None,
        };
        let function = resolved.as_ref().map(|routine| {
            OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, routine.name(), &[])
        });
        if let Some(routine) = resolved {
            let expected = TypeReference::concrete_type_ref(
                &FullName::with_schema("pg_catalog", "event_trigger"),
                false,
            );
            if !routine
                .overload()
                .ret_type()
                .as_ref()
                .is_some_and(|ty| ty.same_catalog_type(&expected, context))
            {
                problems.push(TriggerProblem::options(
                    &target,
                    &format!(
                        "function {} must return pg_catalog.event_trigger",
                        routine.name()
                    ),
                ));
            }
        } else {
            problems.push(TriggerProblem::function(
                syntax.function().parts().join(".").as_str(),
            ));
        }
        for problem in &problems {
            context.report_analysis_problem(AnalysisProblem::trigger(problem))?;
        }
        Ok(Self {
            name: syntax.name().to_owned(),
            function,
            problems,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &EventTrigger,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let definition = Self::analyze(syntax, &mut context)?;
        if definition.is_applicable() {
            context.register_event_trigger(&definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateEventTrigger(Box::new(definition)),
            context,
        ))
    }
}

fn validate_filters(syntax: &EventTrigger, major: Option<u32>) -> Option<String> {
    match syntax.event() {
        "ddl_command_start" | "ddl_command_end" | "sql_drop" | "table_rewrite" => {}
        "login" if major.is_some_and(|major| major >= 17) => {}
        event => return Some(format!("unrecognized event name {event:?}")),
    }
    let mut seen_tag = false;
    for (variable, tags) in syntax.filters() {
        if variable != "tag" {
            return Some(format!("unrecognized filter variable {variable:?}"));
        }
        if seen_tag {
            return Some("filter variable TAG specified more than once".to_owned());
        }
        seen_tag = true;
        if syntax.event() == "login" {
            return Some("TAG filtering is unavailable for login".to_owned());
        }
        if let Some(tag) = tags
            .iter()
            .find(|tag| !tags::allowed(syntax.event(), tag, major))
        {
            return Some(format!(
                "command tag {tag:?} is unavailable for {}",
                syntax.event()
            ));
        }
    }
    None
}
