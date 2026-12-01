use crate::{
    ast::Alias as AstAlias,
    names::{AliasName, ColumnName},
};
use crate::{context::ParseContext, names::LocalName, sem::AnalysisError};
use ::itertools::Itertools;

/// alias name in from clause
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AliasSpec {
    alias_name: AliasName,
    derived_column_names: Vec<ColumnName>,
    // Required on deserialization: an old binding cannot reconstruct alias hiding.
    explicit: bool,
}

impl AliasSpec {
    pub(crate) fn visible_column_names(&self, columns: &[ColumnName]) -> Vec<ColumnName> {
        columns
            .iter()
            .enumerate()
            .map(|(index, name)| self.projection_name(index, name))
            .collect()
    }

    pub(super) fn projection_name(&self, index: usize, original: &ColumnName) -> ColumnName {
        self.derived_column_at(index).unwrap_or(original).clone()
    }

    pub(crate) fn from_names(name: &str, columns: &[String]) -> Self {
        let mut derived_column_names = Vec::new();
        for column in columns {
            derived_column_names.push(ColumnName::from(column.as_str()));
        }
        Self {
            alias_name: AliasName::from(name),
            derived_column_names,
            explicit: true,
        }
    }
}

#[cfg(test)]
mod test_alias_provenance {
    use crate::sem::data_source::alias::AliasSpec;

    #[rstest::rstest]
    #[case::implicit(AliasSpec::from_local_name("t"), false)]
    #[case::explicit_same_name(AliasSpec::from_names("t", &[]), true)]
    fn serialization_retains_alias_hiding(#[case] alias: AliasSpec, #[case] explicit: bool) {
        let serialized = ::serde_json::to_string(&alias).unwrap();
        let restored: AliasSpec = ::serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored.is_explicit(), explicit);
        assert_eq!(restored, alias);
    }

    #[test]
    fn missing_provenance_is_not_inferred() {
        assert!(
            ::serde_json::from_str::<AliasSpec>(r#"{"alias_name":"t","derived_column_names":[]}"#)
                .is_err()
        );
    }
}

impl AliasSpec {
    pub(crate) fn derived_column_at(&self, index: usize) -> Option<&ColumnName> {
        self.derived_column_names.get(index)
    }

    pub(crate) const fn is_explicit(&self) -> bool {
        self.explicit
    }

    /// get alias name
    #[must_use]
    pub const fn name(&self) -> &AliasName {
        &self.alias_name
    }

    /// Create the implicit binding name of an unaliased relation.
    #[must_use]
    pub fn from_local_name(local_name: &str) -> Self {
        Self {
            alias_name: AliasName::from(local_name),
            derived_column_names: Vec::new(),
            explicit: false,
        }
    }

    /// find column name from delived column list
    #[must_use]
    pub fn derived_column_index(&self, column: &ColumnName) -> Option<usize> {
        if let Some((position, _)) = self
            .derived_column_names
            .iter()
            .find_position(|n| *n == column)
        {
            Some(position)
        } else {
            None
        }
    }

    /// get length of derived column list
    #[must_use]
    pub const fn len_derived_column(&self) -> usize {
        self.derived_column_names.len()
    }
}

impl AliasSpec {
    pub(crate) fn inference_columns(&self) -> Vec<String> {
        self.derived_column_names
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect()
    }
}

impl AliasSpec {
    pub(crate) fn lint_ast(
        ast: Option<&AstAlias>,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Some(ast) = ast {
            LocalName::from(ast.name()).lint_identifier_length(context)?;
            for name in ast.columns() {
                LocalName::from(name).lint_identifier_length(context)?;
            }
        }
        Ok(())
    }

    pub(crate) fn from_ast(ast: &AstAlias) -> Self {
        Self::from_names(ast.name(), ast.columns())
    }
}
