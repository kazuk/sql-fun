use crate::{
    ast::{Dialect, Raise, RaiseAction},
    context::ParseContext,
    sem::{AnalysisError, AnalysisProblem, QueryProblem, ScalarAnalysisContext, SemScalarExpr},
};

/// SQLite trigger control flow. Error actions carry their resolved message expression.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RaiseExpr {
    /// Abandon the trigger and its triggering statement without rolling back.
    Ignore,
    /// Stop the statement and roll back the transaction.
    Rollback(Box<SemScalarExpr>),
    /// Stop the statement and undo its changes.
    Abort(Box<SemScalarExpr>),
    /// Stop the statement and preserve changes already made.
    Fail(Box<SemScalarExpr>),
}

impl RaiseExpr {
    /// Return the expression SQLite evaluates to produce the error message.
    #[must_use]
    pub fn message(&self) -> Option<&SemScalarExpr> {
        match self {
            Self::Ignore => None,
            Self::Rollback(message) | Self::Abort(message) | Self::Fail(message) => Some(message),
        }
    }

    pub(super) fn message_mut(&mut self) -> Option<&mut SemScalarExpr> {
        match self {
            Self::Ignore => None,
            Self::Rollback(message) | Self::Abort(message) | Self::Fail(message) => Some(message),
        }
    }
}

impl SemScalarExpr {
    pub(super) fn from_ast_raise(
        ast: &Raise,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Self, AnalysisError> {
        if context.dialect() != Dialect::sqlite() || scope.trigger_scope().is_none() {
            context.report_analysis_problem(AnalysisProblem::query(
                QueryProblem::invalid_raise_placement(),
            ))?;
            return Ok(Self::Unexpected("invalid RAISE placement".to_owned()));
        }

        let (raise, message): (fn(Box<Self>) -> RaiseExpr, _) = match (ast.action(), ast.message())
        {
            (RaiseAction::Ignore, None) => return Ok(Self::Raise(RaiseExpr::Ignore)),
            (RaiseAction::Rollback, Some(message)) => (RaiseExpr::Rollback, message),
            (RaiseAction::Abort, Some(message)) => (RaiseExpr::Abort, message),
            (RaiseAction::Fail, Some(message)) => (RaiseExpr::Fail, message),
            _ => {
                return Err(AnalysisError::unexpected_input_error(
                    "invalid SQLite RAISE action or message",
                ));
            }
        };
        let message = Self::from_ast_scalar_in(message, context, scope)?;
        Ok(Self::Raise(raise(Box::new(message))))
    }
}

#[cfg(feature = "sqlite")]
#[cfg(test)]
mod test_from_ast_raise {
    use crate::{
        ast::Dialect,
        sem::{RaiseExpr, SemScalarExpr},
        test_helpers,
    };

    #[rstest::rstest]
    #[case("IGNORE", "ignore")]
    #[case("ROLLBACK, NEW.id", "rollback")]
    #[case("ABORT, NEW.id", "abort")]
    #[case("FAIL, NEW.id", "fail")]
    fn retains_action_and_resolves_message(
        #[case] sql: &str,
        #[case] expected: &str,
    ) -> testresult::TestResult {
        let sql = format!(
            "CREATE TEMP TRIGGER audit BEFORE INSERT ON items WHEN RAISE({sql}) BEGIN SELECT 1; END"
        );
        let oracle = test_helpers::sqlite_oracle()?;
        oracle.execute_batch(&sql)?;
        let insert = oracle.execute("INSERT INTO items VALUES (42)", []);
        if expected == "ignore" {
            assert_eq!(insert?, 0);
        } else {
            let error = insert.unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ConstraintViolation)
            );
            assert_eq!(error.to_string(), "42");
        }

        let mut context = test_helpers::trigger_catalog(Dialect::sqlite());
        let statement = test_helpers::trigger_resolve(&sql, &mut context)?;
        assert_eq!(context.reported_problem_count(), 0);
        let Some(SemScalarExpr::Raise(raise)) = statement.trigger().unwrap().predicate() else {
            panic!("expected analyzed RAISE predicate");
        };
        let action = match raise {
            RaiseExpr::Ignore => "ignore",
            RaiseExpr::Rollback(_) => "rollback",
            RaiseExpr::Abort(_) => "abort",
            RaiseExpr::Fail(_) => "fail",
        };
        assert_eq!(action, expected);
        if expected == "ignore" {
            let serialized = serde_json::to_string(raise)?;
            let restored = serde_json::from_str::<RaiseExpr>(&serialized)?;
            assert_eq!(restored, RaiseExpr::Ignore);
        } else {
            let binding = raise.message().unwrap().table_column_reference().unwrap();
            assert_eq!(binding.alias().as_str(), "new");
            assert_eq!(binding.relation(&context).unwrap().local_name(), "items");
            assert!(serde_json::to_string(raise).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_standalone_raise_and_recovers() -> testresult::TestResult {
        let sql = "SELECT RAISE(IGNORE)";
        let oracle = test_helpers::sqlite_oracle()?;
        assert!(
            oracle
                .prepare(sql)
                .unwrap_err()
                .to_string()
                .contains("trigger-program")
        );

        let mut context = test_helpers::trigger_catalog(Dialect::sqlite());
        let statement = test_helpers::trigger_resolve(sql, &mut context)?;
        assert_eq!(context.reported_problem_count(), 1);
        assert_eq!(
            context.reported_problems()[0].code(),
            "query_invalid_raise_placement"
        );
        let expression = statement
            .result_columns()
            .unwrap()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        assert!(matches!(expression, SemScalarExpr::Unexpected(_)));
        let next = test_helpers::trigger_resolve("SELECT 1", &mut context)?;
        assert!(next.result_columns().is_some());
        Ok(())
    }
}

crate::sem::definition::definition_enum!(RaiseExpr {
    plain: [],
    nested: [Rollback, Abort, Fail],
    transparent: [],
    unit: [Ignore],
});
