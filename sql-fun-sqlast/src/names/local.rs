use crate::{
    ast::Dialect,
    context::ParseContext,
    identifier::CanonicalIdentifier,
    sem::{AnalysisError, AnalysisProblem},
};
use ::sql_fun_core::analysis_problem::LintProblem;
use std::{fmt::Display, ops::Deref};

/// part of name for schema specific local name
#[derive(Debug, Clone, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct LocalName(CanonicalIdentifier);

#[cfg(test)]
mod identity_tests {
    use crate::names::LocalName;
    use std::{
        collections::{HashSet, hash_map::RandomState},
        hash::BuildHasher,
    };

    #[rstest::rstest]
    #[case::short("int4".to_owned())]
    #[case::empty(String::new())]
    #[case::quoted(r#"Mixed.name "界""#.to_owned())]
    #[case::postgres_ascii_boundary("x".repeat(63))]
    #[case::postgres_unicode_boundary("界".repeat(21))]
    #[case::long_logical_name("long_identifier".repeat(32))]
    fn clone_preserves_text_and_serialized_identity(
        #[case] text: String,
    ) -> testresult::TestResult {
        let original = LocalName::from(&text);
        let cloned = original.clone();
        drop(original);
        assert_eq!(cloned.as_str(), text);
        let hasher = RandomState::new();
        assert_eq!(hasher.hash_one(&cloned), hasher.hash_one(&text));
        let encoded = serde_json::to_value(&cloned)?;
        assert_eq!(encoded, serde_json::Value::String(text));
        let restored = serde_json::from_value::<LocalName>(encoded)?;
        assert!(HashSet::from([cloned]).contains(&restored));
        Ok(())
    }
}

impl LocalName {
    #[cfg(test)]
    pub(crate) fn quoted_for_test(text: &str) -> Self {
        Self(CanonicalIdentifier::quoted_for_test(text))
    }

    pub(crate) const fn canonical(&self) -> &CanonicalIdentifier {
        &self.0
    }

    /// create from string
    #[must_use]
    pub fn from(value: &str) -> Self {
        Self(CanonicalIdentifier::from(value))
    }
    /// convert to string
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(crate) fn lint_identifier_length(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if context.dialect() == Dialect::postgres()
            && let Some(limit) = context.long_identifier_limit()
            && self.as_str().len() as u64 > limit
        {
            context.report_problem(AnalysisProblem::lint(&LintProblem::long_identifier(
                self.as_str(),
                limit,
            )))?;
        }
        Ok(())
    }

    /// local name is record
    #[must_use]
    pub fn is_record(&self) -> bool {
        self.as_str() == "record"
    }
}

impl Display for LocalName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Deref for LocalName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}
