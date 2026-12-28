//! Bound table expressions own their catalog-derived references.

use crate::{
    context::dependency::{DependencyIdentity, DependencyTargets},
    sem::{AnalysisError, SemScalarExpr},
};
use std::hash::{Hash, Hasher};

pub(crate) struct DependencyExpression<'a> {
    identity: DependencyIdentity,
    expression: &'a TableExpression,
}

impl<'a> DependencyExpression<'a> {
    pub(crate) const fn new(identity: DependencyIdentity, expression: &'a TableExpression) -> Self {
        Self {
            identity,
            expression,
        }
    }

    pub(crate) const fn identity(&self) -> &DependencyIdentity {
        &self.identity
    }
    pub(crate) const fn expression(&self) -> &'a TableExpression {
        self.expression
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(crate) struct TableExpression {
    expression: SemScalarExpr,
    #[serde(skip)]
    targets: Option<DependencyTargets>,
}

impl From<SemScalarExpr> for TableExpression {
    fn from(expression: SemScalarExpr) -> Self {
        Self {
            expression,
            targets: None,
        }
    }
}

// Catalog publication must not change semantic equality or hashing.
impl PartialEq for TableExpression {
    fn eq(&self, other: &Self) -> bool {
        self.expression == other.expression
    }
}
impl Eq for TableExpression {}
impl Hash for TableExpression {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.expression.hash(state);
    }
}

impl TableExpression {
    pub(crate) const fn expression(&self) -> &SemScalarExpr {
        &self.expression
    }

    pub(crate) fn edit(&mut self) -> &mut SemScalarExpr {
        self.targets = None;
        &mut self.expression
    }

    pub(crate) fn prepare(
        &mut self,
        collect: impl FnOnce(&SemScalarExpr) -> Result<DependencyTargets, AnalysisError>,
    ) -> Result<(), AnalysisError> {
        if self.targets.is_none() {
            self.targets = Some(collect(&self.expression)?);
        }
        Ok(())
    }

    pub(crate) fn targets(&self) -> &[DependencyIdentity] {
        self.targets
            .as_ref()
            .expect("table expressions are prepared before publication")
            .as_slice()
    }
}

#[cfg(test)]
mod tests {
    use crate::sem::{ScalarConstExpr, SemScalarExpr, TableExpression};

    #[test]
    fn serialized_expression_recollects_after_loading_and_editing() -> testresult::TestResult {
        let scalar = SemScalarExpr::Const(ScalarConstExpr::new_integer(1));
        let mut retained = TableExpression::from(scalar.clone());
        retained.prepare(|_| Ok(Default::default()))?;
        let json = serde_json::to_value(&retained)?;
        assert_eq!(json, serde_json::to_value(scalar)?);
        let mut loaded: TableExpression = serde_json::from_value(json)?;
        assert_eq!(loaded, retained);
        assert!(loaded.targets.is_none());
        loaded.prepare(|_| Ok(Default::default()))?;
        assert!(loaded.targets().is_empty());
        *loaded.edit() = SemScalarExpr::Const(ScalarConstExpr::new_integer(2));
        assert!(loaded.targets.is_none());
        assert!(retained.targets().is_empty());
        Ok(())
    }
}
