//! Apply the project byte limit to syntax-layer identifier facts.

use ::sql_fun_core::analysis_problem::{AnalysisProblem, LintProblem};
use ::sql_fun_sqlast::AssignedName;

pub(crate) fn problems(
    names: &[AssignedName],
    limit: u64,
) -> impl Iterator<Item = AnalysisProblem> {
    names
        .iter()
        .filter(move |name| name.name().len() as u64 > limit)
        .map(move |name| {
            AnalysisProblem::lint(
                &LintProblem::long_identifier(name.name(), limit).with_span(Some(name.span())),
            )
        })
}
