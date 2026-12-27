use crate::{
    ast::{Expr, Literal, VariableSet as AstVariableSet, VariableSetKind},
    context::ParseContext,
    sem::{
        AnalysisError, AstAndContextPair, ScalarAnalysisContext, ScalarConstExpr, SemAst,
        SemScalarExpr,
    },
};

/// PostgreSQL search path setting in schema SQL.
#[derive(Debug, Clone, derive_getters::Getters)]
pub struct SearchPathAssignment {
    #[getter(copy)]
    is_local: bool,
    value: SearchPathValue,
}

/// Source of a PostgreSQL search path setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchPathValue {
    /// Ordered arguments, including quoted names and empty strings.
    Names(Vec<String>),
    /// Use the session default.
    Default,
    /// Capture the current session value.
    Current,
    /// Explicit RESET search_path statement.
    Reset,
}

impl SearchPathValue {
    fn from_ast(ast: &AstVariableSet) -> Result<Option<Self>, AnalysisError> {
        if !ast.name().eq_ignore_ascii_case("search_path") {
            return Ok(None);
        }
        match ast.kind() {
            VariableSetKind::Value => {
                let mut names = Vec::new();
                for argument in ast.arguments() {
                    let name = match argument {
                        Expr::Literal(Literal::String(value) | Literal::Numeric(value)) => {
                            value.clone()
                        }
                        Expr::Literal(Literal::Integer(value)) => value.to_string(),
                        _ => {
                            return AnalysisError::raise_unexpected_input("search_path argument");
                        }
                    };
                    names.push(name);
                }
                Ok(Some(Self::Names(names)))
            }
            VariableSetKind::Default => Ok(Some(Self::Default)),
            VariableSetKind::Current => Ok(Some(Self::Current)),
            VariableSetKind::Reset if ast.arguments().is_empty() => Ok(Some(Self::Reset)),
            VariableSetKind::Multi | VariableSetKind::Reset | VariableSetKind::ResetAll => Ok(None),
        }
    }
}

impl SemAst {
    const fn set_search_path(is_local: bool, value: SearchPathValue) -> Self {
        Self::SetSearchPath(SearchPathAssignment { is_local, value })
    }
}

/// set a variable
#[derive(Debug, Clone)]
pub struct VariableSet {
    name: String,
    value: SemScalarExpr,
}

impl VariableSet {
    pub(crate) fn new(name: &str, value: &SemScalarExpr) -> Self {
        Self {
            name: name.to_owned(),
            value: value.clone(),
        }
    }

    /// name of variable
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// value of variable
    #[must_use]
    pub const fn value(&self) -> &SemScalarExpr {
        &self.value
    }
}

// Analysis owned by the semantic definitions in this module.

impl VariableSet {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstVariableSet,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        if let Some(value) = SearchPathValue::from_ast(ast)? {
            // The schema loader's session settings do not describe the application session.
            let statement = SemAst::set_search_path(ast.is_local(), value);
            return Ok(AstAndContextPair::new(statement, context));
        }
        let resets_tablespace = matches!(
            ast.name().as_str(),
            "default_tablespace" | "temp_tablespaces"
        ) && matches!(
            ast.kind(),
            VariableSetKind::Default | VariableSetKind::Reset
        );
        let multiple_temporary_tablespaces = ast.name() == "temp_tablespaces"
            && matches!(ast.kind(), VariableSetKind::Value)
            && ast.arguments().len() > 1;
        if resets_tablespace || multiple_temporary_tablespaces {
            let value = SemScalarExpr::Const(ScalarConstExpr::string(""));
            let variable_set = Self::new(ast.name(), &value);
            let context = context.apply_variable_set(&variable_set)?;
            return Ok(AstAndContextPair::new(
                SemAst::from_variable_set(&variable_set),
                context,
            ));
        }
        let [argument] = ast.arguments().as_slice() else {
            return AnalysisError::raise_unexpected_input("VariableSetStmt.args len!=1");
        };
        let outcome =
            SemScalarExpr::from_ast(argument, &mut context, &ScalarAnalysisContext::default());
        let value = outcome?;
        let variable_set = Self::new(ast.name(), &value);
        let context = context.apply_variable_set(&variable_set)?;
        Ok(AstAndContextPair::new(
            SemAst::from_variable_set(&variable_set),
            context,
        ))
    }
}
