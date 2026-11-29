//! Unresolved CREATE FOREIGN DATA WRAPPER syntax.

use crate::{
    ast::{
        FdwOption, Name,
        deparse::{DeparseError, SqlEmit, SqlWriter},
        postgres::required,
    },
    error::AnalysisError,
    syn::{self, ListOpt, Opt},
};

/// A handler or validator clause. A missing routine name represents explicit `NO`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FdwRoutineClause {
    /// `HANDLER name` or `NO HANDLER`.
    Handler(Option<Vec<String>>),
    /// `VALIDATOR name` or `NO VALIDATOR`.
    Validator(Option<Vec<String>>),
}

impl FdwRoutineClause {
    /// Create a handler clause. Pass no name for `NO HANDLER`.
    pub const fn handler(name: Option<Vec<String>>) -> Self {
        Self::Handler(name)
    }

    /// Create a validator clause. Pass no name for `NO VALIDATOR`.
    pub const fn validator(name: Option<Vec<String>>) -> Self {
        Self::Validator(name)
    }
}

impl SqlEmit for FdwRoutineClause {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let (keyword, name) = match self {
            Self::Handler(name) => ("HANDLER", name),
            Self::Validator(name) => ("VALIDATOR", name),
        };
        if name.is_none() {
            writer.sql("NO ");
        }
        writer.sql(keyword);
        if let Some(parts) = name {
            writer.sql(" ");
            writer.names(parts, ".")?;
        }
        Ok(())
    }
}

/// A PostgreSQL foreign-data wrapper definition before semantic analysis.
#[derive(Clone, Debug)]
pub struct ForeignDataWrapper {
    name: String,
    routines: Vec<FdwRoutineClause>,
    options: Vec<FdwOption>,
}

impl ForeignDataWrapper {
    /// Logical wrapper identifier.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Handler and validator clauses in source order, with qualified routine names
    /// represented as ordered identifier components.
    pub fn routines(&self) -> &[FdwRoutineClause] {
        &self.routines
    }

    /// Generic option name and value pairs in source order.
    pub fn options(&self) -> &[FdwOption] {
        &self.options
    }
}

impl TryFrom<&syn::DefElem> for FdwRoutineClause {
    type Error = AnalysisError;

    fn try_from(value: &syn::DefElem) -> Result<Self, Self::Error> {
        let name = value
            .get_arg()
            .as_inner()
            .map(|arg| {
                let list = required(arg.as_list().as_inner(), "FDW routine name")?;
                Ok::<_, AnalysisError>(Name::try_from(list.get_items())?.0)
            })
            .transpose()?;
        match value.get_defname().as_str() {
            "handler" => Ok(Self::handler(name)),
            "validator" => Ok(Self::validator(name)),
            _ => AnalysisError::raise_unexpected_input("FDW routine clause"),
        }
    }
}

impl TryFrom<&syn::CreateFdwStmt> for ForeignDataWrapper {
    type Error = AnalysisError;

    fn try_from(value: &syn::CreateFdwStmt) -> Result<Self, Self::Error> {
        let routines = value
            .get_func_options()
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|node| {
                FdwRoutineClause::try_from(&required(
                    node.as_def_elem().as_inner(),
                    "FDW routine clause",
                )?)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            name: value.get_fdwname(),
            routines,
            options: FdwOption::collect(value.get_options())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, FdwRoutineClause, StatementKind},
        parse_statements::parse_statements,
    };

    #[rstest::rstest]
    #[case::dblink(
        "dblink_fdw VALIDATOR dblink_fdw_validator",
        "dblink_fdw",
        &[FdwRoutineClause::validator(Some(vec!["dblink_fdw_validator".to_owned()]))],
        &[],
    )]
    #[case::omitted("bare", "bare", &[], &[])]
    #[case::no_validator("bare NO VALIDATOR", "bare", &[FdwRoutineClause::validator(None)], &[])]
    #[case::no_handler("bare NO HANDLER", "bare", &[FdwRoutineClause::handler(None)], &[])]
    #[case::handler_only(
        "bare HANDLER handler_fn",
        "bare",
        &[FdwRoutineClause::handler(Some(vec!["handler_fn".to_owned()]))],
        &[],
    )]
    #[case::named_and_explicit(
        r#""My Wrapper" VALIDATOR "My Schema"."My Validator" NO HANDLER OPTIONS ("select" 'a''b', empty '')"#,
        "My Wrapper",
        &[FdwRoutineClause::validator(Some(vec!["My Schema".to_owned(), "My Validator".to_owned()])), FdwRoutineClause::handler(None)],
        &[("select", "a'b"), ("empty", "")],
    )]
    #[case::handler_and_no_validator(
        "bare HANDLER public.handler_fn NO VALIDATOR",
        "bare",
        &[FdwRoutineClause::handler(Some(vec!["public".to_owned(), "handler_fn".to_owned()])), FdwRoutineClause::validator(None)],
        &[],
    )]
    fn retains_wrapper_definition(
        #[case] definition: &str,
        #[case] name: &str,
        #[case] routines: &[FdwRoutineClause],
        #[case] options: &[(&str, &str)],
    ) {
        let sql = format!("CREATE FOREIGN DATA WRAPPER {definition};");
        let statement = parse_statements(&sql, Dialect::postgres())
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(statement.kind(), StatementKind::foreign_data_wrapper());
        let wrapper = statement.foreign_data_wrapper().unwrap();
        assert_eq!(wrapper.name(), name);
        assert_eq!(wrapper.routines(), routines);
        let actual_options: Vec<_> = wrapper
            .options()
            .iter()
            .map(|option| (option.name(), option.value()))
            .collect();
        assert_eq!(actual_options, options);
    }
}

impl SqlEmit for ForeignDataWrapper {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE FOREIGN DATA WRAPPER")?;
        writer.sql("CREATE FOREIGN DATA WRAPPER ");
        writer.ident(self.name())?;
        if !self.routines().is_empty() {
            writer.sql(" ");
            writer.list(self.routines(), " ")?;
        }
        FdwOption::emit_options(self.options(), writer)
    }
}

#[cfg(test)]
mod emit_tests {
    use crate::{
        ast::{
            Dialect,
            deparse::{SqlEmit, SqlWriter},
        },
        parse_statements::parse_statements,
    };

    #[rstest::rstest]
    #[case::omitted("plain")]
    #[case::explicit(r#""My ""Wrapper" NO VALIDATOR NO HANDLER"#)]
    #[case::named(
        r#"wrapper VALIDATOR "My.Schema"."My Validator" HANDLER callbacks.handler OPTIONS ("select" E'a\\b''c', empty '')"#
    )]
    fn round_trips_wrapper_definition(#[case] definition: &str) {
        let dialect = Dialect::postgres();
        let sql = format!("CREATE FOREIGN DATA WRAPPER {definition}");
        let original = parse_statements(&sql, dialect).next().unwrap().unwrap();
        let rendered = original.deparse_sql(dialect).unwrap();
        let reparsed = parse_statements(&rendered, dialect)
            .next()
            .unwrap()
            .unwrap();
        let original = original.foreign_data_wrapper().unwrap();
        let reparsed = reparsed.foreign_data_wrapper().unwrap();

        assert_eq!(reparsed.name(), original.name());
        assert_eq!(reparsed.routines(), original.routines());
        assert_eq!(reparsed.options().len(), original.options().len());
        for (actual, expected) in reparsed.options().iter().zip(original.options()) {
            assert_eq!(actual.name(), expected.name());
            assert_eq!(actual.value(), expected.value());
        }
    }

    #[test]
    fn rejects_sqlite_output() {
        let statement =
            parse_statements("CREATE FOREIGN DATA WRAPPER wrapper", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap();
        let wrapper = statement.foreign_data_wrapper().unwrap();
        let mut writer = SqlWriter::new(Dialect::sqlite());
        assert!(wrapper.emit(&mut writer).unwrap_err().is_invalid_syntax());
    }
}
