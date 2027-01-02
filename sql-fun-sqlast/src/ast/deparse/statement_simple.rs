use crate::ast::{
    AlterFunction, AlterOwner, AlterProcedure, AlterSequence, CastTarget, Comment, Dialect,
    DropBehavior, DropConversion, DropExtension, DropForeignDataWrapper, DropFunction, DropIndex,
    DropProcedure, DropSchema, DropSequence, DropTable, DropType, EnumType, Expr, Extension,
    Literal, Name, ObjectArgument, ObjectKind, ObjectTarget, ProcedureChange, RenameSchema, Role,
    Sequence, SyntaxOption, SyntaxValue, VariableSet, VariableSetKind, View, ViewCheckOption,
    create_cast::{CastContext, CastMethod, CreateCast},
    create_transform::CreateTransform,
    ddl::FunctionOption,
    deparse::{DeparseError, SqlEmit, SqlWriter},
    drop_cast::DropCast,
};

impl SqlEmit for CreateCast {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE CAST")?;
        writer.sql("CREATE CAST ");
        self.types().emit(writer)?;
        match self.method() {
            CastMethod::Function(function) => {
                writer.sql(" WITH FUNCTION ");
                function.emit_named_target(writer)?;
            }
            CastMethod::Binary => writer.sql(" WITHOUT FUNCTION"),
            CastMethod::InOut => writer.sql(" WITH INOUT"),
        }
        match self.context() {
            CastContext::Explicit => {}
            CastContext::Assignment => writer.sql(" AS ASSIGNMENT"),
            CastContext::Implicit => writer.sql(" AS IMPLICIT"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod create_cast_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[rstest::rstest]
    #[case(
        r#"CREATE CAST ("App"."Source"[] AS "App"."Target")
           WITH FUNCTION "App"."Convert"("App"."Source"[], integer, boolean)"#
    )]
    #[case("CREATE CAST (oid AS integer) WITHOUT FUNCTION AS IMPLICIT")]
    #[case("CREATE CAST (app.source AS text) WITH INOUT AS ASSIGNMENT")]
    fn preserves_cast_declaration(#[case] sql: &str) {
        assert_native_deparse_round_trip(sql);
    }
}

impl SqlEmit for DropCast {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP CAST")?;
        writer.sql("DROP CAST ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        self.types().emit(writer)?;
        writer.sql(match self.behavior() {
            DropBehavior::Restrict => " RESTRICT",
            DropBehavior::Cascade => " CASCADE",
        });
        Ok(())
    }
}

#[cfg(test)]
mod drop_cast_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn preserves_direction_array_and_drop_options() {
        assert_native_deparse_round_trip(
            r#"DROP CAST IF EXISTS ("App".source[] AS public.target) CASCADE"#,
        );
    }
}

impl SqlEmit for CastTarget {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("(");
        self.source.emit(writer)?;
        writer.sql(" AS ");
        self.target.emit(writer)?;
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for Extension {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE EXTENSION")?;
        writer.sql("CREATE EXTENSION");
        if self.if_not_exists {
            writer.sql(" IF NOT EXISTS");
        }
        writer.sql(" ");
        writer.ident(&self.name)?;
        for option in &self.options {
            option.emit_extension_option(writer)?;
        }
        Ok(())
    }
}

impl SyntaxOption {
    fn emit_extension_option(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.namespace.is_some() {
            return writer.unsupported("CREATE EXTENSION option namespace");
        }
        match self.name.as_str() {
            "schema" => self.emit_extension_schema(writer),
            "new_version" => {
                writer.sql(" VERSION ");
                self.emit_extension_string(writer)
            }
            "cascade" => self.emit_extension_cascade(writer),
            _ => writer.unsupported("CREATE EXTENSION option"),
        }
    }

    fn emit_extension_schema(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" SCHEMA ");
        let Some(SyntaxValue::Expression(Expr::Literal(Literal::String(name)))) =
            self.value.as_ref()
        else {
            return writer.invalid("CREATE EXTENSION SCHEMA", "expected a schema name");
        };
        writer.ident(name)
    }

    fn emit_extension_cascade(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self.value.as_ref() {
            None | Some(SyntaxValue::Expression(Expr::Literal(Literal::Boolean(true)))) => {
                writer.sql(" CASCADE");
                Ok(())
            }
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Boolean(false)))) => writer
                .invalid(
                    "CREATE EXTENSION CASCADE",
                    "a present CASCADE option must be true",
                ),
            _ => writer.invalid(
                "CREATE EXTENSION CASCADE",
                "expected a boolean cascade option",
            ),
        }
    }

    fn emit_extension_string(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let Some(SyntaxValue::Expression(Expr::Literal(Literal::String(value)))) =
            self.value.as_ref()
        else {
            return writer.invalid("CREATE EXTENSION option", "expected a string value");
        };
        writer.string(value)
    }
}

impl SqlEmit for VariableSet {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("SET/RESET")?;
        if matches!(self.kind, VariableSetKind::Multi) {
            match self.name.to_ascii_lowercase().as_str() {
                "transaction" => return self.emit_transaction_modes(writer, false),
                "session characteristics" => {
                    return self.emit_transaction_modes(writer, true);
                }
                "transaction snapshot" => return self.emit_transaction_snapshot(writer),
                _ => {}
            }
        }
        self.kind
            .emit(writer, self.is_local, &self.name, &self.arguments)
    }
}

impl VariableSet {
    fn emit_transaction_modes(
        &self,
        writer: &mut SqlWriter,
        session_characteristics: bool,
    ) -> Result<(), DeparseError> {
        if !self.arguments.is_empty() {
            return writer.invalid("SET TRANSACTION", "unexpected positional values");
        }
        let Some(options) = &self.transaction_options else {
            return writer.invalid("SET TRANSACTION", "transaction modes are missing");
        };
        if options.is_empty() {
            return writer.invalid(
                "SET TRANSACTION",
                "at least one transaction mode is required",
            );
        }
        writer.sql("SET");
        if self.is_local {
            writer.sql(" LOCAL");
        }
        if session_characteristics {
            writer.sql(" SESSION CHARACTERISTICS AS TRANSACTION ");
        } else {
            writer.sql(" TRANSACTION ");
        }
        for (index, option) in options.iter().enumerate() {
            if index != 0 {
                writer.sql(", ");
            }
            option.emit_transaction_mode(writer)?;
        }
        Ok(())
    }
}

impl SyntaxOption {
    fn emit_transaction_mode(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.namespace.is_some() {
            return writer.unsupported("transaction mode namespace");
        }
        match self.name.as_str() {
            "transaction_isolation" => self.emit_transaction_isolation(writer),
            "transaction_read_only" => {
                self.emit_transaction_boolean_mode(writer, "READ ONLY", "READ WRITE")
            }
            "transaction_deferrable" => {
                self.emit_transaction_boolean_mode(writer, "DEFERRABLE", "NOT DEFERRABLE")
            }
            _ => writer.unsupported("transaction mode"),
        }
    }

    fn emit_transaction_isolation(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("ISOLATION LEVEL ");
        let Some(SyntaxValue::Expression(Expr::Literal(Literal::String(level)))) =
            self.value.as_ref()
        else {
            return writer.invalid("ISOLATION LEVEL", "expected an isolation level");
        };
        let level = match level.to_ascii_lowercase().as_str() {
            "serializable" => "SERIALIZABLE",
            "repeatable read" => "REPEATABLE READ",
            "read committed" => "READ COMMITTED",
            "read uncommitted" => "READ UNCOMMITTED",
            _ => return writer.invalid("ISOLATION LEVEL", "unknown isolation level"),
        };
        writer.sql(level);
        Ok(())
    }

    fn emit_transaction_boolean_mode(
        &self,
        writer: &mut SqlWriter,
        enabled: &str,
        disabled: &str,
    ) -> Result<(), DeparseError> {
        let Some(value) = self.transaction_mode_boolean() else {
            return writer.invalid("transaction mode", "expected a boolean value");
        };
        writer.sql(if value { enabled } else { disabled });
        Ok(())
    }

    fn transaction_mode_boolean(&self) -> Option<bool> {
        let Some(SyntaxValue::Expression(Expr::Literal(value))) = self.value.as_ref() else {
            return None;
        };
        match value {
            Literal::Boolean(value) => Some(*value),
            Literal::Integer(0) => Some(false),
            Literal::Integer(1) => Some(true),
            Literal::String(value) => match value.to_ascii_lowercase().as_str() {
                "false" | "off" | "no" | "0" => Some(false),
                "true" | "on" | "yes" | "1" => Some(true),
                _ => None,
            },
            _ => None,
        }
    }
}

impl VariableSet {
    fn emit_transaction_snapshot(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let [Expr::Literal(Literal::String(snapshot))] = self.arguments.as_slice() else {
            return writer.invalid(
                "SET TRANSACTION SNAPSHOT",
                "exactly one snapshot identifier is required",
            );
        };
        if self.transaction_options.is_some() {
            return writer.invalid("SET TRANSACTION SNAPSHOT", "unexpected transaction modes");
        }
        writer.sql("SET");
        if self.is_local {
            writer.sql(" LOCAL");
        }
        writer.sql(" TRANSACTION SNAPSHOT ");
        writer.string(snapshot)
    }
}

impl VariableSetKind {
    fn emit(
        &self,
        writer: &mut SqlWriter,
        is_local: bool,
        name: &str,
        arguments: &[Expr],
    ) -> Result<(), DeparseError> {
        match self {
            Self::ResetAll => Self::emit_reset_all(writer, is_local, name, arguments),
            Self::Reset => Self::emit_reset(writer, is_local, name, arguments),
            Self::Value | Self::Default | Self::Current => {
                self.emit_set(writer, is_local, name, arguments)
            }
            Self::Multi => writer.unsupported("SET special mode"),
        }
    }

    fn emit_reset_all(
        writer: &mut SqlWriter,
        is_local: bool,
        name: &str,
        arguments: &[Expr],
    ) -> Result<(), DeparseError> {
        if is_local || !name.is_empty() || !arguments.is_empty() {
            return writer.invalid("RESET ALL", "RESET ALL cannot have a name or value");
        }
        writer.sql("RESET ALL");
        Ok(())
    }

    fn emit_reset(
        writer: &mut SqlWriter,
        is_local: bool,
        name: &str,
        arguments: &[Expr],
    ) -> Result<(), DeparseError> {
        if is_local || !arguments.is_empty() {
            return writer.invalid("RESET", "RESET cannot be local or have a value");
        }
        writer.sql("RESET ");
        Self::emit_setting_name(writer, name)
    }

    fn emit_set(
        &self,
        writer: &mut SqlWriter,
        is_local: bool,
        name: &str,
        arguments: &[Expr],
    ) -> Result<(), DeparseError> {
        writer.sql("SET");
        if is_local {
            writer.sql(" LOCAL");
        }
        writer.sql(" ");
        Self::emit_setting_name(writer, name)?;
        match self {
            Self::Current => Self::emit_set_current(writer, arguments),
            Self::Default => Self::emit_set_default(writer, arguments),
            Self::Value => Self::emit_set_values(writer, arguments),
            Self::Reset | Self::ResetAll => {
                writer.invalid("SET", "RESET modes do not accept setting values")
            }
            Self::Multi => writer.unsupported("SET special mode"),
        }
    }

    fn emit_set_current(writer: &mut SqlWriter, arguments: &[Expr]) -> Result<(), DeparseError> {
        if !arguments.is_empty() {
            return writer.invalid(
                "SET FROM CURRENT",
                "FROM CURRENT cannot have explicit values",
            );
        }
        writer.sql(" FROM CURRENT");
        Ok(())
    }

    fn emit_set_default(writer: &mut SqlWriter, arguments: &[Expr]) -> Result<(), DeparseError> {
        if !arguments.is_empty() {
            return writer.invalid("SET TO DEFAULT", "DEFAULT cannot have explicit values");
        }
        writer.sql(" TO DEFAULT");
        Ok(())
    }

    fn emit_set_values(writer: &mut SqlWriter, arguments: &[Expr]) -> Result<(), DeparseError> {
        if arguments.is_empty() {
            return writer.invalid("SET", "a setting value is required");
        }
        writer.sql(" TO ");
        writer.list(arguments, ", ")
    }

    fn emit_setting_name(writer: &mut SqlWriter, name: &str) -> Result<(), DeparseError> {
        if name.is_empty() {
            return writer.invalid("setting name", "setting name is empty");
        }
        // PostgreSQL's native AST stores the complete GUC name as one string, including
        // dots that may have appeared inside a quoted identifier.
        writer.ident(name)
    }
}

impl SqlEmit for EnumType {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE TYPE AS ENUM")?;
        if self.values.is_empty() {
            return writer.invalid("CREATE TYPE AS ENUM", "at least one enum label is required");
        }
        writer.sql("CREATE TYPE ");
        self.name.emit(writer)?;
        writer.sql(" AS ENUM (");
        for (index, value) in self.values.iter().enumerate() {
            if index != 0 {
                writer.sql(", ");
            }
            writer.string(value)?;
        }
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for Sequence {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE SEQUENCE")?;
        if self.temporary {
            writer.sql("CREATE TEMPORARY SEQUENCE");
        } else {
            writer.sql("CREATE SEQUENCE");
        }
        if self.if_not_exists {
            writer.sql(" IF NOT EXISTS");
        }
        writer.sql(" ");
        self.name.emit(writer)?;
        for option in &self.options {
            option.emit_sequence_option(writer)?;
        }
        Ok(())
    }
}

impl SqlEmit for AlterSequence {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER SEQUENCE")?;
        writer.sql("ALTER SEQUENCE");
        if self.missing_ok {
            writer.sql(" IF EXISTS");
        }
        writer.sql(" ");
        self.name.emit(writer)?;
        if let Some(destination) = &self.destination_schema {
            writer.sql(" SET SCHEMA ");
            return destination.emit(writer);
        }
        for option in &self.options {
            option.emit_sequence_option(writer)?;
        }
        if self.options.is_empty() {
            return writer.invalid("ALTER SEQUENCE", "at least one sequence option is required");
        }
        Ok(())
    }
}

impl SyntaxOption {
    pub(crate) fn emit_sequence_option(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.namespace.is_some() {
            return writer.unsupported("sequence option namespace");
        }
        match self.name.as_str() {
            "as" => self.emit_sequence_type(writer),
            "increment" => self.emit_sequence_increment(writer),
            "minvalue" => self.emit_sequence_bound(writer, "MINVALUE", "NO MINVALUE"),
            "maxvalue" => self.emit_sequence_bound(writer, "MAXVALUE", "NO MAXVALUE"),
            "start" => self.emit_sequence_start(writer),
            "restart" => self.emit_sequence_restart(writer),
            "cache" => self.emit_sequence_cache(writer),
            "cycle" => self.emit_sequence_cycle(writer),
            "owned_by" => self.emit_sequence_owned_by(writer),
            _ => writer.unsupported("sequence option"),
        }
    }

    fn emit_sequence_type(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" AS ");
        self.emit_required_type(writer)
    }

    fn emit_sequence_increment(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" INCREMENT BY ");
        self.emit_required_expression(writer)
    }

    fn emit_sequence_start(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" START WITH ");
        self.emit_required_expression(writer)
    }

    fn emit_sequence_restart(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" RESTART");
        if self.value.is_some() {
            writer.sql(" WITH ");
            self.emit_required_expression(writer)?;
        }
        Ok(())
    }

    fn emit_sequence_cache(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" CACHE ");
        self.emit_required_expression(writer)
    }

    fn emit_sequence_cycle(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self.value.as_ref() {
            None | Some(SyntaxValue::Expression(Expr::Literal(Literal::Boolean(true)))) => {
                writer.sql(" CYCLE");
                Ok(())
            }
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Boolean(false)))) => {
                writer.sql(" NO CYCLE");
                Ok(())
            }
            _ => writer.invalid("CYCLE", "expected a boolean cycle option"),
        }
    }

    fn emit_sequence_owned_by(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" OWNED BY ");
        self.emit_owned_by(writer)
    }

    fn emit_sequence_bound(
        &self,
        writer: &mut SqlWriter,
        bound: &str,
        no_bound: &str,
    ) -> Result<(), DeparseError> {
        match self.value.as_ref() {
            Some(SyntaxValue::Expression(value)) => {
                writer.sql(" ");
                writer.sql(bound);
                writer.sql(" ");
                value.emit(writer)
            }
            None => {
                writer.sql(" ");
                writer.sql(no_bound);
                Ok(())
            }
            Some(SyntaxValue::Type(_)) => {
                writer.invalid("sequence bound", "expected a numeric bound")
            }
        }
    }

    fn emit_required_expression(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self.value.as_ref() {
            Some(SyntaxValue::Expression(value)) => value.emit(writer),
            Some(SyntaxValue::Type(_)) => {
                writer.invalid("sequence option", "an expression value is required")
            }
            None => writer.invalid("sequence option", "a value is required"),
        }
    }

    fn emit_required_type(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self.value.as_ref() {
            Some(SyntaxValue::Type(value)) => value.emit(writer),
            Some(SyntaxValue::Expression(_)) => {
                writer.invalid("AS sequence type", "a type name is required")
            }
            None => writer.invalid("AS sequence type", "a type name is required"),
        }
    }

    fn emit_owned_by(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let Some(SyntaxValue::Expression(value)) = self.value.as_ref() else {
            return writer.invalid("OWNED BY", "an ownership target is required");
        };
        value.emit_owned_by(writer)
    }
}

impl Expr {
    fn emit_owned_by(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self {
            Self::List(parts) => Self::emit_owned_by_parts(parts, writer),
            Self::Column(name) => name.emit(writer),
            Self::Literal(Literal::Keyword(keyword)) if keyword.eq_ignore_ascii_case("none") => {
                Self::emit_owned_by_none(writer)
            }
            _ => writer.invalid("OWNED BY", "expected a qualified identifier or NONE"),
        }
    }

    fn emit_owned_by_parts(parts: &[Self], writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if let [Self::Literal(Literal::String(name))] = parts
            && name.eq_ignore_ascii_case("none")
        {
            return Self::emit_owned_by_none(writer);
        }
        for (index, part) in parts.iter().enumerate() {
            let Self::Literal(Literal::String(name)) = part else {
                return writer.invalid("OWNED BY", "expected identifier components");
            };
            if index != 0 {
                writer.sql(".");
            }
            writer.ident(name)?;
        }
        Ok(())
    }

    fn emit_owned_by_none(writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("NONE");
        Ok(())
    }
}

impl SqlEmit for DropType {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP TYPE or DROP DOMAIN")?;
        writer.sql(if self.domain() {
            "DROP DOMAIN "
        } else {
            "DROP TYPE "
        });
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.list(self.targets(), ", ")?;
        writer.sql(match self.behavior() {
            DropBehavior::Cascade => " CASCADE",
            DropBehavior::Restrict => " RESTRICT",
        });
        Ok(())
    }
}

#[cfg(test)]
mod drop_type_tests {
    use crate::{ast::Dialect, parse_statements, test_helpers::assert_native_deparse_round_trip};

    #[rstest::rstest]
    #[case("DROP TYPE public.t", r#"DROP TYPE "public"."t" RESTRICT"#)]
    #[case("DROP TYPE public.t CASCADE", r#"DROP TYPE "public"."t" CASCADE"#)]
    #[case(
        "DROP DOMAIN IF EXISTS public.d RESTRICT",
        r#"DROP DOMAIN IF EXISTS "public"."d" RESTRICT"#
    )]
    #[case("DROP DOMAIN public.d CASCADE", r#"DROP DOMAIN "public"."d" CASCADE"#)]
    fn emits_canonical_postgres_drop_behavior(#[case] sql: &str, #[case] expected: &str) {
        let dialect = Dialect::postgres();
        let statement = parse_statements(sql, dialect).next().unwrap().unwrap();
        assert_eq!(statement.deparse_sql(dialect).unwrap(), expected);
        assert_native_deparse_round_trip(sql);
    }
}

impl SqlEmit for DropConversion {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP CONVERSION")?;
        writer.sql("DROP CONVERSION ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        self.name().emit(writer)?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

impl SqlEmit for DropForeignDataWrapper {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP FOREIGN DATA WRAPPER")?;
        writer.sql("DROP FOREIGN DATA WRAPPER ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.names(self.names(), ", ")?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod drop_foreign_data_wrapper_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn retains_quoted_targets_and_cascade() {
        assert_native_deparse_round_trip(
            r#"DROP FOREIGN DATA WRAPPER IF EXISTS "Quoted.Wrapper", other CASCADE"#,
        );
    }
}

impl SqlEmit for DropExtension {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP EXTENSION")?;
        writer.sql("DROP EXTENSION ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.names(self.names(), ", ")?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod drop_extension_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[rstest::rstest]
    #[case::default("DROP EXTENSION hstore")]
    #[case::restrict(r#"DROP EXTENSION "Hi.there", hstore RESTRICT"#)]
    #[case::cascade("DROP EXTENSION IF EXISTS hstore, lo, hstore CASCADE")]
    fn preserves_postgres_structure(#[case] sql: &str) {
        assert_native_deparse_round_trip(sql);
    }
}

impl SqlEmit for DropIndex {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP INDEX")?;
        writer.sql("DROP INDEX ");
        if self.concurrent() {
            writer.sql("CONCURRENTLY ");
        }
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.list(self.names(), ", ")?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod drop_index_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[rstest::rstest]
    #[case::concurrent(r#"DROP INDEX CONCURRENTLY IF EXISTS public."I.x" RESTRICT"#)]
    #[case::multiple("DROP INDEX a, s.b CASCADE")]
    fn preserves_postgres_structure(#[case] sql: &str) {
        assert_native_deparse_round_trip(sql);
    }
}

impl SqlEmit for RenameSchema {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER SCHEMA")?;
        writer.sql("ALTER SCHEMA ");
        writer.ident(self.original())?;
        writer.sql(" RENAME TO ");
        writer.ident(self.destination())
    }
}

impl SqlEmit for DropSchema {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP SCHEMA")?;
        writer.sql("DROP SCHEMA ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.names(self.names(), ", ")?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod drop_schema_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn retains_quoted_targets_and_behavior() {
        assert_native_deparse_round_trip(r#"DROP SCHEMA IF EXISTS "a.b", other CASCADE"#);
    }
}

impl SqlEmit for DropSequence {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP SEQUENCE")?;
        writer.sql("DROP SEQUENCE ");
        if self.if_exists() {
            writer.sql("IF EXISTS ");
        }
        writer.list(self.targets(), ", ")?;
        if self.behavior() == DropBehavior::Cascade {
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod drop_sequence_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn preserves_qualified_target_list_and_drop_options() {
        assert_native_deparse_round_trip(
            r#"DROP SEQUENCE IF EXISTS "App"."Item.Id", public.other CASCADE"#,
        );
    }
}

impl SqlEmit for DropTable {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.concurrent {
            return writer.invalid(
                "DROP TABLE CONCURRENTLY",
                "CONCURRENTLY is not legal for DROP TABLE",
            );
        }
        if self.names.is_empty() {
            return writer.invalid("DROP TABLE", "at least one table name is required");
        }
        writer.sql("DROP TABLE");
        if self.if_exists {
            writer.sql(" IF EXISTS");
        }
        writer.sql(" ");
        writer.list(&self.names, ", ")?;
        if self.cascade {
            writer.postgres_only("DROP TABLE CASCADE")?;
            writer.sql(" CASCADE");
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_drop_table_emit {
    use crate::ast::{
        Dialect, DropTable, Name,
        deparse::{SqlEmit, SqlWriter},
    };

    #[test]
    fn rejects_concurrent_drop_table() {
        let statement = DropTable {
            names: vec![Name::local("t")],
            if_exists: true,
            cascade: false,
            concurrent: true,
        };
        let mut writer = SqlWriter::new(Dialect::postgres());
        let error = statement.emit(&mut writer).expect_err("invalid syntax");
        assert!(error.is_invalid_syntax());
    }
}

impl SqlEmit for Comment {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("COMMENT")?;
        let kind = self.object_kind.code();
        writer.sql("COMMENT ON ");
        Self::emit_comment_kind(writer, kind)?;
        writer.sql(" ");
        self.target.emit_object_target(kind, writer)?;
        writer.sql(" IS ");
        if self.text.is_empty() {
            // PostgreSQL treats both NULL and an empty string as removing the comment.
            writer.sql("NULL");
        } else {
            writer.string(&self.text)?;
        }
        Ok(())
    }
}

impl Comment {
    pub(crate) fn canonical_target(&self) -> Result<String, DeparseError> {
        let mut writer = SqlWriter::new(Dialect::postgres());
        self.target
            .emit_object_target(self.object_kind.code(), &mut writer)?;
        Ok(writer.into_sql())
    }

    fn emit_comment_kind(writer: &mut SqlWriter, kind: u32) -> Result<(), DeparseError> {
        let Some(keyword) = ObjectKind::from(kind).sql_keyword() else {
            return writer.unsupported("COMMENT object kind");
        };
        writer.sql(keyword);
        Ok(())
    }
}

impl SqlEmit for AlterOwner {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER OWNER")?;
        let Some(kind) = &self.object_kind else {
            return writer.invalid("ALTER OWNER", "an object kind is required");
        };
        let kind = kind.code();
        writer.sql("ALTER ");
        let keyword = match kind {
            2 => "AGGREGATE",
            8 => "COLLATION",
            9 => "CONVERSION",
            10 => "DATABASE",
            13 => "DOMAIN",
            15 => "EVENT TRIGGER",
            17 => "FOREIGN DATA WRAPPER",
            18 => "SERVER",
            20 => "FUNCTION",
            22 => "LANGUAGE",
            23 => "LARGE OBJECT",
            24 => "MATERIALIZED VIEW",
            25 => "OPERATOR CLASS",
            26 => "OPERATOR",
            27 => "OPERATOR FAMILY",
            30 => "PROCEDURE",
            31 => "PUBLICATION",
            35 => "ROUTINE",
            39 => "SUBSCRIPTION",
            40 => "STATISTICS",
            37 => "SCHEMA",
            38 => "SEQUENCE",
            42 => "TABLE",
            43 => "TABLESPACE",
            46 => "TEXT SEARCH CONFIGURATION",
            47 => "TEXT SEARCH DICTIONARY",
            50 => "TYPE",
            52 => "VIEW",
            _ => return writer.unsupported("ALTER OWNER object kind"),
        };
        writer.sql(keyword);
        writer.sql(" ");
        if let Some(relation) = &self.relation {
            if self.object.is_some() {
                return writer.invalid(
                    "ALTER OWNER target",
                    "a statement cannot provide both a relation and a named object",
                );
            }
            relation.emit(writer)?;
        } else {
            let Some(object) = &self.object else {
                return writer.invalid("ALTER OWNER target", "an object name is required");
            };
            object.emit_alter_owner_target(kind, writer)?;
        }
        writer.sql(" OWNER TO ");
        self.owner.emit(writer)
    }
}

impl SqlEmit for ObjectArgument {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let Some(type_name) = &self.type_name else {
            if self.mode.is_some() || self.name.is_some() {
                return writer.invalid("operator argument", "NONE cannot have a mode or name");
            }
            writer.sql("NONE");
            return Ok(());
        };
        if let Some(mode) = &self.mode {
            match mode.as_str() {
                "IN" | "OUT" | "INOUT" | "VARIADIC" => {
                    writer.sql(mode);
                    writer.sql(" ");
                }
                _ => return writer.invalid("object argument mode", "unsupported signature mode"),
            }
        }
        if let Some(name) = &self.name {
            writer.ident(name)?;
            writer.sql(" ");
        }
        type_name.emit(writer)
    }
}

impl SqlEmit for AlterProcedure {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER PROCEDURE")?;
        writer.sql("ALTER PROCEDURE ");
        self.target().emit_named_target(writer)?;
        self.change().emit(writer)
    }
}

impl SqlEmit for ProcedureChange {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self {
            Self::Attributes(options) => Self::emit_attributes(options, writer),
            Self::Rename(name) => Self::emit_name(writer, " RENAME TO ", name),
            Self::SetSchema(name) => Self::emit_name(writer, " SET SCHEMA ", name),
            Self::AddDependency(name) => Self::emit_name(writer, " DEPENDS ON EXTENSION ", name),
            Self::RemoveDependency(name) => {
                Self::emit_name(writer, " NO DEPENDS ON EXTENSION ", name)
            }
        }
    }
}

impl ProcedureChange {
    fn emit_name(writer: &mut SqlWriter, prefix: &str, name: &str) -> Result<(), DeparseError> {
        writer.sql(prefix);
        writer.ident(name)
    }

    fn emit_attributes(
        options: &[FunctionOption],
        writer: &mut SqlWriter,
    ) -> Result<(), DeparseError> {
        for option in options {
            writer.sql(" ");
            option.emit(writer)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_alter_procedure_emit {
    use crate::{ast::Dialect, parse_statements};

    #[rstest::rstest]
    #[case::attributes(
        "p(IN x integer) EXTERNAL SECURITY DEFINER SET work_mem FROM CURRENT RESET ALL RESTRICT"
    )]
    #[case::rename("p() RENAME TO q")]
    #[case::schema("app.p SET SCHEMA other")]
    #[case::add("p(text) DEPENDS ON EXTENSION hstore")]
    #[case::remove("p NO DEPENDS ON EXTENSION hstore")]
    fn round_trip(#[case] clause: &str) -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = format!("ALTER PROCEDURE {clause}");
        let rendered = parse_statements(&sql, dialect)
            .next()
            .unwrap()?
            .deparse_sql(dialect)?;
        assert!(rendered.starts_with("ALTER PROCEDURE "));
        assert_eq!(
            parse_statements(&rendered, dialect)
                .next()
                .unwrap()?
                .deparse_sql(dialect)?,
            rendered
        );
        Ok(())
    }
}

impl SqlEmit for AlterFunction {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER FUNCTION")?;
        writer.sql("ALTER FUNCTION ");
        self.target.emit_named_target(writer)?;
        if let Some(name) = &self.rename {
            writer.sql(" RENAME TO ");
            return writer.ident(name);
        }
        if let Some(schema) = &self.schema {
            writer.sql(" SET SCHEMA ");
            return writer.ident(schema);
        }
        for option in &self.options {
            writer.sql(" ");
            option.emit(writer)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_alter_function_emit {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements,
    };

    #[rstest::rstest]
    #[case(r#""My.Schema".f"#, r#""My.Schema"."f""#, "PARALLEL UNSAFE")]
    #[case("f()", r#""f"()"#, "PARALLEL SAFE")]
    #[case("f(text, int8)", r#""f"("text", "int8")"#, "PARALLEL RESTRICTED")]
    #[case("f(text, int4)", r#""f"("text", "int4")"#, "PARALLEL SAFE")]
    #[case("f()", r#""f"()"#, "STABLE PARALLEL SAFE")]
    #[case("f(bool)", r#""f"("bool")"#, "PARALLEL UNSAFE VOLATILE")]
    #[case("f()", r#""f"()"#, r#"RENAME TO "New Name""#)]
    #[case(r#""My.Schema".f"#, r#""My.Schema"."f""#, r#"SET SCHEMA "New Schema""#)]
    #[case("f()", r#""f"()"#, r#"SET SCHEMA "public""#)]
    fn preserves_function_identity_and_mode(
        #[case] target: &str,
        #[case] rendered_target: &str,
        #[case] actions: &str,
    ) -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = format!("ALTER FUNCTION {target} {actions}");
        let statement = parse_statements(&sql, dialect)
            .next()
            .expect("one statement")?;
        assert_eq!(statement.kind(), StatementKind::alter_function());
        let rendered = statement.deparse_sql(dialect)?;
        assert_eq!(
            rendered,
            format!("ALTER FUNCTION {rendered_target} {actions}")
        );
        let reparsed = parse_statements(&rendered, dialect)
            .next()
            .expect("one statement")?;
        assert_eq!(reparsed.kind(), StatementKind::alter_function());
        assert_eq!(reparsed.deparse_sql(dialect)?, rendered);
        Ok(())
    }
}

fn emit_routine_drop(
    writer: &mut SqlWriter,
    keyword: &str,
    targets: &[ObjectTarget],
    if_exists: bool,
    behavior: DropBehavior,
) -> Result<(), DeparseError> {
    writer.postgres_only(keyword)?;
    writer.sql(keyword);
    if if_exists {
        writer.sql(" IF EXISTS");
    }
    let mut separator = " ";
    for target in targets {
        writer.sql(separator);
        target.emit_named_target(writer)?;
        separator = ", ";
    }
    if behavior.is_cascade() {
        writer.sql(" CASCADE");
    }
    Ok(())
}

impl SqlEmit for DropProcedure {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        emit_routine_drop(
            writer,
            "DROP PROCEDURE",
            self.targets(),
            self.if_exists(),
            self.behavior(),
        )
    }
}

#[cfg(test)]
mod test_drop_procedure_emit {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements,
    };
    #[test]
    fn drop_procedure_round_trip() -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = r#"DROP PROCEDURE IF EXISTS "p", "q"(), "r"(IN "app"."t", OUT "app"."u"), "s"("app"."t") CASCADE"#;
        let statement = parse_statements(sql, dialect).next().unwrap()?;
        assert_eq!(statement.kind(), StatementKind::drop_procedure());
        assert_eq!(statement.deparse_sql(dialect)?, sql);
        Ok(())
    }
}

impl SqlEmit for DropFunction {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        emit_routine_drop(
            writer,
            "DROP FUNCTION",
            self.targets(),
            self.if_exists(),
            self.behavior(),
        )
    }
}

#[cfg(test)]
mod test_drop_function_emit {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements,
    };

    #[test]
    fn renders_function_signatures() -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let sql = r#"DROP FUNCTION IF EXISTS "My.Schema".f, "My.Schema".f(), "My.Schema".f(IN "Arg" app.amount, OUT flag app.flag, INOUT n app.amount, VARIADIC rest app.amount[]) CASCADE"#;
        let statement = parse_statements(sql, dialect)
            .next()
            .expect("DROP FUNCTION")?;
        let rendered = statement.deparse_sql(dialect)?;
        assert_eq!(
            rendered,
            concat!(
                r#"DROP FUNCTION IF EXISTS "My.Schema"."f", "My.Schema"."f"(), "#,
                r#""My.Schema"."f"(IN "Arg" "app"."amount", OUT "flag" "app"."flag", "#,
                r#"INOUT "n" "app"."amount", VARIADIC "rest" "app"."amount"[]) CASCADE"#
            )
        );
        let reparsed = parse_statements(&rendered, dialect)
            .next()
            .expect("DROP FUNCTION")?;
        assert_eq!(reparsed.kind(), StatementKind::DropFunction);
        assert_eq!(reparsed.deparse_sql(dialect)?, rendered);
        Ok(())
    }
}

impl ObjectTarget {
    fn emit_alter_owner_target(
        &self,
        kind: u32,
        writer: &mut SqlWriter,
    ) -> Result<(), DeparseError> {
        match kind {
            2 => self.emit_aggregate_target(writer),
            20 | 30 | 35 => self.emit_named_target(writer),
            26 => self.emit_operator_target(writer),
            25 | 27 => self.emit_using_target(writer),
            23 => self.emit_large_object_target(writer),
            _ => self.emit_plain_alter_owner_target(writer),
        }
    }

    fn emit_plain_alter_owner_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.argument_types.is_some()
            || self.cast.is_some()
            || self.type_name.is_some()
            || self.domain_constraint.is_some()
            || self.transform.is_some()
        {
            return writer.invalid(
                "ALTER OWNER target",
                "this object kind does not accept an argument signature",
            );
        }
        writer.names(&self.name, ".")
    }

    pub(in crate::ast) fn emit_object_target(
        &self,
        kind: u32,
        writer: &mut SqlWriter,
    ) -> Result<(), DeparseError> {
        if kind == 6 {
            let Some(cast) = &self.cast else {
                return writer.invalid("cast target", "source and target types are required");
            };
            return cast.emit(writer);
        }
        if matches!(kind, 13 | 50) {
            let Some(type_name) = &self.type_name else {
                return writer.invalid("object target", "a type name is required");
            };
            return type_name.emit(writer);
        }
        if kind == 14 {
            let Some(target) = &self.domain_constraint else {
                return writer.invalid(
                    "COMMENT ON DOMAIN CONSTRAINT",
                    "a domain target is required",
                );
            };
            writer.ident(&target.constraint)?;
            writer.sql(" ON DOMAIN ");
            return target.domain.emit(writer);
        }
        if kind == 44 {
            let Some(target) = &self.transform else {
                return writer.invalid("transform target", "a type and language are required");
            };
            writer.sql("FOR ");
            target.type_name.emit(writer)?;
            writer.sql(" LANGUAGE ");
            return writer.ident(&target.language);
        }
        if self.name.is_empty() {
            return writer.invalid("object target", "an object name is required");
        }
        match kind {
            7 => writer.names(&self.name, "."),
            29 | 36 | 41 | 45 => self.emit_contained_comment_target(writer),
            25 | 27 => self.emit_using_target(writer),
            23 => self.emit_numeric_target(writer, "COMMENT ON LARGE OBJECT"),
            2 => self.emit_aggregate_target(writer),
            20 | 30 | 35 => self.emit_named_target(writer),
            26 => self.emit_operator_target(writer),
            _ => self.emit_plain_object_target(writer),
        }
    }

    fn emit_contained_comment_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.len() < 2 {
            return writer.invalid("object target", "the object requires its containing table");
        }
        let last = self.name.len() - 1;
        writer.ident(&self.name[last])?;
        writer.sql(" ON ");
        writer.names(&self.name[..last], ".")
    }

    fn emit_plain_object_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.argument_types.is_some()
            || self.cast.is_some()
            || self.type_name.is_some()
            || self.domain_constraint.is_some()
            || self.transform.is_some()
        {
            return writer.invalid(
                "object target",
                "this object kind does not accept an argument signature",
            );
        }
        writer.names(&self.name, ".")
    }

    fn emit_numeric_target(&self, writer: &mut SqlWriter, node: &str) -> Result<(), DeparseError> {
        if self.name.len() != 1
            || self.name[0].is_empty()
            || !self.name[0].bytes().all(|byte| byte.is_ascii_digit())
        {
            return writer.invalid(node, "expected a numeric large object identifier");
        }
        writer.sql(&self.name[0]);
        Ok(())
    }

    fn emit_aggregate_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.is_empty() {
            return writer.invalid("aggregate target", "an aggregate name is required");
        }
        writer.names(&self.name, ".")?;
        match self.argument_types.as_deref() {
            None | Some([]) => writer.sql("(*)"),
            Some(arguments) => {
                writer.sql("(");
                writer.list(arguments, ", ")?;
                writer.sql(")");
            }
        }
        Ok(())
    }

    pub(crate) fn emit_named_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.is_empty() {
            return writer.invalid("object target", "an object name is required");
        }
        writer.names(&self.name, ".")?;
        if let Some(argument_types) = &self.argument_types {
            writer.sql("(");
            writer.list(argument_types, ", ")?;
            writer.sql(")");
        }
        Ok(())
    }

    fn emit_operator_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.is_empty() {
            return writer.invalid("operator target", "an operator name is required");
        }
        Name::from_parts(&self.name).emit_operator(writer)?;
        self.emit_operator_signature(writer)
    }

    pub(in crate::ast) fn emit_operator_member_target(
        &self,
        writer: &mut SqlWriter,
    ) -> Result<(), DeparseError> {
        Name::from_parts(&self.name).emit_operator_object_name(writer)?;
        self.emit_operator_signature(writer)
    }

    fn emit_operator_signature(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let Some(argument_types) = &self.argument_types else {
            return writer.invalid("object signature", "an argument list is required");
        };
        if argument_types.len() != 2 {
            return writer.invalid(
                "operator signature",
                "exactly two argument types are required",
            );
        }
        writer.sql(" (");
        writer.list(argument_types, ", ")?;
        writer.sql(")");
        Ok(())
    }

    fn emit_large_object_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.len() != 1
            || self.name[0].is_empty()
            || !self.name[0].bytes().all(|byte| byte.is_ascii_digit())
        {
            return writer.invalid("ALTER LARGE OBJECT", "expected a numeric object identifier");
        }
        writer.sql(&self.name[0]);
        Ok(())
    }

    fn emit_using_target(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.name.len() < 2 {
            return writer.invalid(
                "operator class or family target",
                "an access method is required",
            );
        }
        writer.names(&self.name[1..], ".")?;
        writer.sql(" USING ");
        writer.ident(&self.name[0])
    }
}

impl Role {
    pub(crate) fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self.kind {
            1 => writer.ident(&self.name),
            2 => {
                writer.sql("CURRENT_ROLE");
                Ok(())
            }
            3 => {
                writer.sql("CURRENT_USER");
                Ok(())
            }
            4 => {
                writer.sql("SESSION_USER");
                Ok(())
            }
            5 => {
                writer.sql("PUBLIC");
                Ok(())
            }
            _ => writer.invalid("role", "unknown or missing role kind"),
        }
    }
}

#[cfg(test)]
mod object_signature_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn comments_retain_function_and_operator_signatures() {
        assert_native_deparse_round_trip(
            "COMMENT ON FUNCTION app.f(IN x integer, INOUT y text) IS 'function comment'",
        );
        assert_native_deparse_round_trip(
            "COMMENT ON OPERATOR + (NONE, integer) IS 'operator comment'",
        );
    }

    #[test]
    fn alter_owner_retains_function_signature() {
        assert_native_deparse_round_trip(
            "ALTER FUNCTION app.f(IN integer, VARIADIC text[]) OWNER TO CURRENT_USER",
        );
    }
}

impl SqlEmit for View {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        self.validate_emit(writer)?;
        writer.sql("CREATE ");
        if self.replace {
            writer.sql("OR REPLACE ");
        }
        if self.temporary {
            writer.sql("TEMPORARY ");
        }
        if self.materialized {
            writer.sql("MATERIALIZED ");
        }
        writer.sql("VIEW");
        if self.if_not_exists {
            writer.sql(" IF NOT EXISTS");
        }
        writer.sql(" ");
        self.name.emit(writer)?;
        if !self.aliases.is_empty() {
            writer.sql(" (");
            writer.names(&self.aliases, ", ")?;
            writer.sql(")");
        }
        if !self.options.is_empty() {
            writer.sql(" WITH (");
            writer.list(&self.options, ", ")?;
            writer.sql(")");
        }
        writer.sql(" AS ");
        self.query.emit(writer)?;
        self.check_option.emit(writer)
    }
}

impl View {
    fn validate_emit(&self, writer: &SqlWriter) -> Result<(), DeparseError> {
        if self.replace && !writer.is_postgres() {
            return writer.invalid(
                "CREATE OR REPLACE VIEW",
                "SQLite does not support OR REPLACE VIEW",
            );
        }
        if self.if_not_exists && writer.is_postgres() && !self.materialized {
            return writer.invalid(
                "CREATE VIEW IF NOT EXISTS",
                "PostgreSQL does not support IF NOT EXISTS for views",
            );
        }
        if self.materialized && !writer.is_postgres() {
            return writer.invalid(
                "CREATE MATERIALIZED VIEW",
                "SQLite does not support materialized views",
            );
        }
        if self.temporary && self.materialized {
            return writer.invalid(
                "CREATE TEMP MATERIALIZED VIEW",
                "a materialized view cannot be temporary",
            );
        }
        if self.materialized && self.replace {
            return writer.invalid(
                "CREATE OR REPLACE MATERIALIZED VIEW",
                "PostgreSQL does not support replacing a materialized view",
            );
        }
        if self.materialized && !matches!(self.check_option, ViewCheckOption::None) {
            return writer.invalid(
                "MATERIALIZED VIEW CHECK OPTION",
                "check options apply only to ordinary views",
            );
        }
        if !writer.is_postgres()
            && (!self.options.is_empty() || !matches!(self.check_option, ViewCheckOption::None))
        {
            return writer.invalid(
                "VIEW options",
                "view options and check clauses require PostgreSQL",
            );
        }
        Ok(())
    }
}

impl ViewCheckOption {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self {
            Self::None => Ok(()),
            Self::Local => {
                writer.postgres_only("WITH LOCAL CHECK OPTION")?;
                writer.sql(" WITH LOCAL CHECK OPTION");
                Ok(())
            }
            Self::Cascaded => {
                writer.postgres_only("WITH CASCADED CHECK OPTION")?;
                writer.sql(" WITH CASCADED CHECK OPTION");
                Ok(())
            }
        }
    }
}

impl SqlEmit for CreateTransform {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE TRANSFORM")?;
        writer.sql(if *self.replace() {
            "CREATE OR REPLACE TRANSFORM FOR "
        } else {
            "CREATE TRANSFORM FOR "
        });
        self.data_type().emit(writer)?;
        writer.sql(" LANGUAGE ");
        writer.ident(self.language())?;
        writer.sql(" (");
        if let Some(function) = self.from_sql() {
            writer.sql("FROM SQL WITH FUNCTION ");
            function.emit_named_target(writer)?;
            if self.to_sql().is_some() {
                writer.sql(", ");
            }
        }
        if let Some(function) = self.to_sql() {
            writer.sql("TO SQL WITH FUNCTION ");
            function.emit_named_target(writer)?;
        }
        writer.sql(")");
        Ok(())
    }
}

#[cfg(test)]
mod transform_tests {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[test]
    fn transform_preserves_both_directions_and_quoted_language() {
        assert_native_deparse_round_trip(
            r#"CREATE OR REPLACE TRANSFORM FOR "App".amount LANGUAGE "Lang"
                (FROM SQL WITH FUNCTION "App".read_value(internal),
                 TO SQL WITH FUNCTION "App".write_value(internal))"#,
        );
    }
}
