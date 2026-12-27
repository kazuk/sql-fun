use crate::{
    ast::{
        AlterEnum, AlterTypeSettings, BaseTypeOption, CreateTableMode, DropBehavior, DropView,
        EnumChange, EnumPosition, EnumValueAddition, EnumValueRename, Expr, Literal, Name,
        PartitionBound, PartitionDatum, PartitionSpec, StatementNode, SyntaxOption, SyntaxValue,
        Table, TableExtras, TablespaceAction, TablespaceStatement, Vacuum,
        create_operator::{
            AlterOperator, CreateOperator, DropOperator, OperatorOption, OperatorOptionValue,
            OperatorSignature, valid_operator_token,
        },
        deparse::{DeparseError, SqlEmit, SqlWriter},
        operator_family::CreateOperatorFamily,
    },
    stack::with_stack,
};

impl SqlEmit for StatementNode {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        with_stack(|| match self {
            Self::Notify(_) => writer.unsupported("NOTIFY"),
            Self::Call(call) => {
                writer.postgres_only("CALL")?;
                writer.sql("CALL ");
                call.emit(writer)
            }
            Self::Do(_) => writer.unsupported("DO"),
            Self::ObjectPrivileges(value) => writer.unsupported(value.command()),
            Self::RoleMembership(value) => writer.unsupported(value.command()),
            Self::Query(v) => v.emit(writer),
            Self::Insert(v) => v.emit(writer),
            Self::Update(v) => v.emit(writer),
            Self::Delete(v) => v.emit(writer),
            Self::Merge(v) => v.emit(writer),
            Self::View(v) => v.emit(writer),
            Self::Reindex(target) => emit_optional_target("REINDEX", target.as_ref(), writer),
            Self::OptimizeIndex(target) => {
                emit_optional_target("OPTIMIZE INDEX", target.as_ref(), writer)
            }
            Self::Analyze(target) => emit_optional_target("ANALYZE", target.as_ref(), writer),
            Self::Vacuum(value) => value.emit(writer),
            Self::DropTrigger(_) => writer.unsupported("DROP TRIGGER"),
            Self::CreateTrigger(v) => v.emit(writer),
            Self::CreateRule(_) => writer.unsupported("CREATE RULE"),
            Self::AlterFunction(v) => v.emit(writer),
            Self::AlterProcedure(v) => v.emit(writer),
            Self::DropProcedure(v) => v.emit(writer),
            Self::DropFunction(v) => v.emit(writer),
            Self::DropRule(_) => writer.unsupported("DROP RULE"),
            Self::ExtensionMembership(value) => value.emit(writer),
            Self::Extension(v) => v.emit(writer),
            Self::VariableSet(v) => v.emit(writer),
            Self::EnumType(v) => v.emit(writer),
            Self::CreateOperator(operator) => operator.emit(writer),
            Self::CreateConversion(value) => value.emit(writer),
            Self::CreateTextSearchTemplate(_) => writer.unsupported("CREATE TEXT SEARCH TEMPLATE"),
            Self::CreateTextSearchParser(_) => writer.unsupported("CREATE TEXT SEARCH PARSER"),
            Self::CreateCollation(..) => writer.unsupported("CREATE COLLATION"),
            Self::DropCollation(_) => writer.unsupported("DROP COLLATION"),
            Self::DropOperatorClass(v) => {
                writer.sql("DROP OPERATOR CLASS ");
                v.emit(writer)
            }
            Self::DropOperatorFamily(v) => {
                writer.sql("DROP OPERATOR FAMILY ");
                v.emit(writer)
            }
            Self::AlterTextSearchConfiguration(_) => {
                writer.unsupported("ALTER TEXT SEARCH CONFIGURATION")
            }
            Self::CreateTextSearchConfiguration(_) => {
                writer.unsupported("CREATE TEXT SEARCH CONFIGURATION")
            }
            Self::CreateTextSearchDictionary(_) => {
                writer.unsupported("CREATE TEXT SEARCH DICTIONARY")
            }
            Self::AlterOperator(operator) => operator.emit(writer),
            Self::CreateAggregate(_) => writer.unsupported("CREATE AGGREGATE"),
            Self::DropOperator(operator) => operator.emit(writer),
            Self::DropCast(cast) => cast.emit(writer),
            Self::CreateTransform(transform) => transform.emit(writer),
            Self::CreateCast(cast) => cast.emit(writer),
            Self::CreateLanguage(_) => writer.unsupported("CREATE LANGUAGE"),
            Self::CreateAccessMethod(_) => writer.unsupported("CREATE ACCESS METHOD"),
            Self::Tablespace(value) => value.emit(writer),
            Self::CreateOperatorClass(_) => writer.unsupported("CREATE OPERATOR CLASS"),
            Self::CreateOperatorFamily(family) => family.emit(writer),
            Self::AlterOperatorFamily(_) => writer.unsupported("ALTER OPERATOR FAMILY"),
            Self::AlterEnum(value) => value.emit(writer),
            Self::AlterTypeSettings(value) => value.emit(writer),
            Self::CreateType(_) => writer.unsupported("CREATE TYPE"),
            Self::Sequence(v) => v.emit(writer),
            Self::DropSequence(v) => v.emit(writer),
            Self::DropExtension(v) => v.emit(writer),
            Self::DropIndex(v) => v.emit(writer),
            Self::RenameSchema(v) => v.emit(writer),
            Self::DropSchema(v) => v.emit(writer),
            Self::DropType(v) => v.emit(writer),
            Self::DropTable(v) => v.emit(writer),
            Self::DropView(value) => value.emit(writer),
            Self::DropMaterializedView(_) => writer.unsupported("DROP MATERIALIZED VIEW"),
            Self::AlterSequence(v) => v.emit(writer),
            Self::Comment(v) => v.emit(writer),
            Self::AlterOwner(v) => v.emit(writer),
            Self::CompositeType(v) => v.emit(writer),
            Self::Domain(v) => v.emit(writer),
            Self::Function(v) => v.emit(writer),
            Self::Schema(v) => v.emit(writer),
            Self::Index(v) => v.emit(writer),
            Self::TableAs(v) => v.emit(writer),
            Self::Table(v) => v.emit(writer),
            Self::DefaultPrivileges(v) => v.emit(writer),
            Self::AlterEventTrigger(v) | Self::DropEventTrigger(v) => v.emit(writer),
            Self::CreateEventTrigger(v) => v.emit(writer),
            Self::ForeignDataWrapper(v) => v.emit(writer),
            Self::ForeignServer(v) => v.emit(writer),
            Self::UserMapping(v) => v.emit(writer),
            Self::ForeignTable(v) => v.emit(writer),
            Self::AlterRelation(v) => v.emit(writer),
        })
        .map_err(|error| error.context(&self.kind().to_string()))
    }
}

impl SqlEmit for CreateOperatorFamily {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE OPERATOR FAMILY")?;
        writer.sql("CREATE OPERATOR FAMILY ");
        self.name().emit(writer)?;
        writer.sql(" USING ");
        writer.ident(self.access_method())
    }
}

#[cfg(test)]
mod test_create_operator_family {
    use crate::{ast::Dialect, parse_statements};

    #[test]
    fn preserves_qualified_family_name_and_access_method() {
        let dialect = Dialect::postgres();
        let sql =
            r#"CREATE OPERATOR FAMILY "App.Schema"."Family""Ops" USING "Custom.Method""Name""#;
        let statement = parse_statements(sql, dialect).next().unwrap().unwrap();
        let rendered = statement.deparse_sql(dialect).unwrap();
        assert_eq!(rendered, sql);

        let reparsed = parse_statements(&rendered, dialect)
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(reparsed.deparse_sql(dialect).unwrap(), rendered);
    }
}

impl SqlEmit for AlterEnum {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("enum label alteration")?;
        writer.sql("ALTER TYPE ");
        self.name().emit(writer)?;
        match self.change() {
            EnumChange::Add(addition) => addition.emit(writer),
            EnumChange::Rename(rename) => rename.emit(writer),
        }
    }
}

impl SqlEmit for EnumValueAddition {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" ADD VALUE ");
        if self.if_not_exists() {
            writer.sql("IF NOT EXISTS ");
        }
        writer.string(self.label())?;
        if let Some(position) = self.position() {
            position.emit(writer)?;
        }
        Ok(())
    }
}

impl SqlEmit for EnumPosition {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let (keyword, anchor) = match self {
            Self::Before(anchor) => (" BEFORE ", anchor),
            Self::After(anchor) => (" AFTER ", anchor),
        };
        writer.sql(keyword);
        writer.string(anchor)
    }
}

impl SqlEmit for EnumValueRename {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql(" RENAME VALUE ");
        writer.string(self.old())?;
        writer.sql(" TO ");
        writer.string(self.new_label())
    }
}

impl SqlEmit for AlterTypeSettings {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER TYPE settings")?;
        writer.sql("ALTER TYPE ");
        self.name().emit(writer)?;
        writer.sql(" SET (");
        writer.list(self.options(), ", ")?;
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for BaseTypeOption {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        let option = self.syntax();
        if let Some(SyntaxValue::Expression(Expr::List(parts))) = option.value() {
            return emit_type_setting_operator(option, parts, writer);
        }
        option.emit(writer)?;
        if self.explicit_none() {
            writer.sql(" = NONE");
        }
        Ok(())
    }
}

fn emit_type_setting_operator(
    option: &SyntaxOption,
    parts: &[Expr],
    writer: &mut SqlWriter,
) -> Result<(), DeparseError> {
    // The option grammar represents an operator name as a list of string nodes.
    let Some(parts) = parts
        .iter()
        .map(|part| match part {
            Expr::Literal(Literal::String(name)) => Some(name.clone()),
            _ => None,
        })
        .collect::<Option<_>>()
    else {
        return writer.invalid("ALTER TYPE setting", "expected an operator name");
    };
    option.emit_name(writer)?;
    writer.sql(" = ");
    Name(parts).emit_operator(writer)
}

#[cfg(test)]
mod test_alter_type_settings_emit {
    use crate::{ast::Dialect, parse_statements};

    #[test]
    fn round_trips_base_type_settings() -> testresult::TestResult {
        let sql = r#"ALTER TYPE "App.Schema"."Base""Type" SET (
            SEND = /* removal */ NONE, SEND = "Support"."Write",
            RECEIVE = "none", STORAGE = E'exter''nal\\path',
            TYPMOD_IN, bogus = -1, probe = OPERATOR("Operators".+)
        )"#;
        let dialect = Dialect::postgres();
        let statement = parse_statements(sql, dialect).next().expect("ALTER TYPE")?;
        let emitted = statement.deparse_sql(dialect)?;
        assert!(emitted.contains(r#""send" = NONE, "send" = "Support"."Write""#));
        assert!(emitted.contains(r#""typmod_in", "bogus" = -1"#));

        let native_structure = |sql| -> testresult::TestResult<String> {
            Ok(pg_query::parse(sql, ::pg_query::ParserOptions::default())?
                .deparse(::pg_query::DeparseOptions::default())?)
        };
        assert_eq!(native_structure(sql)?, native_structure(&emitted)?);
        let reparsed = parse_statements(&emitted, dialect)
            .next()
            .expect("reparsed ALTER TYPE")?;
        assert_eq!(reparsed.deparse_sql(dialect)?, emitted);
        Ok(())
    }
}

fn emit_optional_target(
    keyword: &str,
    target: Option<&Name>,
    writer: &mut SqlWriter,
) -> Result<(), DeparseError> {
    writer.sql(keyword);
    if let Some(target) = target {
        writer.sql(" ");
        target.emit(writer)?;
    }
    Ok(())
}

impl SqlEmit for Vacuum {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.sql("VACUUM");
        if let Some(database) = self.database() {
            writer.sql(" ");
            database.emit(writer)?;
        }
        if let Some(destination) = self.destination() {
            writer.sql(" INTO ");
            destination.emit(writer)?;
        }
        Ok(())
    }
}

impl SqlEmit for CreateOperator {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("CREATE OPERATOR")?;
        writer.sql("CREATE OPERATOR ");
        emit_operator_declaration_name(self.name(), "CREATE OPERATOR", writer)?;
        writer.sql(" (");
        writer.list(self.options(), ", ")?;
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for AlterOperator {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("ALTER OPERATOR")?;
        writer.sql("ALTER OPERATOR ");
        emit_operator_declaration_name(self.name(), "ALTER OPERATOR", writer)?;
        writer.sql(" (");
        writer.list(self.operands(), ", ")?;
        writer.sql(") SET (");
        for (index, option) in self.options().iter().enumerate() {
            if index != 0 {
                writer.sql(", ");
            }
            if option.value().is_none() && matches!(option.key(), "restrict" | "join") {
                writer.ident(option.key())?;
                writer.sql(" = NONE");
            } else {
                option.emit(writer)?;
            }
        }
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for OperatorSignature {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        emit_operator_declaration_name(self.name(), "DROP OPERATOR", writer)?;
        writer.sql(" (");
        writer.list(self.operands(), ", ")?;
        writer.sql(")");
        Ok(())
    }
}

impl SqlEmit for DropView {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        if !writer.is_postgres() {
            return writer.unsupported("DROP VIEW");
        }
        writer.sql("DROP VIEW ");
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
mod test_drop_view_emit {
    use crate::test_helpers::assert_native_deparse_round_trip;

    #[rstest::rstest]
    #[case::default_restrict("DROP VIEW v")]
    #[case::cascade("DROP VIEW public.v CASCADE")]
    #[case::restrict(r#"DROP VIEW IF EXISTS "My.Schema"."First", public."Second" RESTRICT"#)]
    fn round_trips_postgres_drop_view(#[case] sql: &str) {
        assert_native_deparse_round_trip(sql);
    }
}

impl SqlEmit for DropOperator {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("DROP OPERATOR")?;
        writer.sql("DROP OPERATOR ");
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
mod test_drop_operator_emit {
    use crate::{
        ast::{Dialect, StatementKind},
        parse_statements,
    };

    #[rstest::rstest]
    #[case::cascade(
        r#"DROP OPERATOR IF EXISTS "My.Schema".## (NONE, app.amount[]), public.## (app.amount, app.flag) CASCADE"#,
        r#"DROP OPERATOR IF EXISTS "My.Schema".## (NONE, "app"."amount"[]), "public".## ("app"."amount", "app"."flag") CASCADE"#
    )]
    #[case::restrict(
        "DROP OPERATOR ## (app.amount, app.flag) RESTRICT",
        r#"DROP OPERATOR ## ("app"."amount", "app"."flag") RESTRICT"#
    )]
    #[case::default_restrict(
        "DROP OPERATOR ## (app.amount, app.flag)",
        r#"DROP OPERATOR ## ("app"."amount", "app"."flag") RESTRICT"#
    )]
    fn renders_operator_signatures(
        #[case] sql: &str,
        #[case] expected: &str,
    ) -> testresult::TestResult {
        let dialect = Dialect::postgres();
        let statement = parse_statements(sql, dialect)
            .next()
            .expect("DROP OPERATOR")?;
        let rendered = statement.deparse_sql(dialect)?;
        assert_eq!(rendered, expected);
        let reparsed = parse_statements(&rendered, dialect)
            .next()
            .expect("DROP OPERATOR")?;
        assert_eq!(reparsed.kind(), StatementKind::DropOperator);
        assert_eq!(reparsed.deparse_sql(dialect)?, rendered);
        Ok(())
    }
}

fn emit_operator_declaration_name(
    name: &Name,
    statement: &str,
    writer: &mut SqlWriter,
) -> Result<(), DeparseError> {
    let Some((token, qualifiers)) = name.parts().split_last() else {
        return writer.invalid(statement, "operator name is required");
    };
    if !valid_operator_token(token) {
        return writer.invalid(statement, "operator contains invalid punctuation");
    }
    if !qualifiers.is_empty() {
        writer.names(qualifiers, ".")?;
        writer.sql(".");
    }
    writer.sql(token);
    Ok(())
}

impl SqlEmit for OperatorOption {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.ident(self.key())?;
        let Some(value) = self.value() else {
            return Ok(());
        };
        writer.sql(" = ");
        match value {
            OperatorOptionValue::Type(value) => value.emit(writer),
            OperatorOptionValue::Literal(value) => value.emit(writer),
            OperatorOptionValue::Name(value) if matches!(self.key(), "commutator" | "negator") => {
                match value.parts() {
                    [token] => writer.string(token),
                    _ => value.emit_operator(writer),
                }
            }
            OperatorOptionValue::Name(value) => value.emit(writer),
        }
    }
}

impl SqlEmit for CreateTableMode {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        match self {
            Self::Default => {}
            Self::IfNotExists => writer.sql("IF NOT EXISTS "),
            Self::OrReplace => {
                return writer.invalid(
                    "CREATE TABLE",
                    "OR REPLACE is not supported by the selected SQL dialect",
                );
            }
        }
        Ok(())
    }
}
impl SqlEmit for Table {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.sql("CREATE ");
        if self.temporary {
            w.sql("TEMPORARY ");
        } else if self.extras.unlogged {
            w.postgres_only("UNLOGGED")?;
            w.sql("UNLOGGED ");
        }
        w.sql("TABLE ");
        self.mode.emit(w)?;
        self.name.emit(w)?;
        if let Some(query) = &self.query {
            w.sql(" AS ");
            query.emit(w)?;
            return Ok(());
        }
        self.extras.emit_parent(w)?;
        self.emit_elements(w)?;
        self.extras.emit(w)?;
        self.emit_options(w)?;
        if let Some(commit) = &self.extras.on_commit {
            commit.emit(w)?;
        }
        if let Some(tablespace) = &self.extras.tablespace {
            w.sql(" TABLESPACE ");
            w.ident(tablespace)?;
        }
        Ok(())
    }
}

impl TableExtras {
    fn emit_parent(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        if let Some(ty) = &self.of_type {
            w.sql(" OF ");
            ty.emit(w)?;
        }
        if self.partition_bound.is_some() {
            let [parent] = self.inherits.as_slice() else {
                return w.invalid("PARTITION OF", "exactly one parent is required");
            };
            w.sql(" PARTITION OF ");
            parent.emit(w)?;
        }
        Ok(())
    }
}

impl Table {
    fn emit_elements(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        if !self.columns.is_empty()
            || !self.constraints.is_empty()
            || (self.extras.of_type.is_none() && self.extras.partition_bound.is_none())
        {
            w.sql(" (");
            w.list(&self.columns, ", ")?;
            if !self.columns.is_empty() && !self.constraints.is_empty() {
                w.sql(", ");
            }
            w.list(&self.constraints, ", ")?;
            w.sql(")");
        }
        Ok(())
    }

    fn emit_options(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.options.is_empty() {
            return Ok(());
        }
        if w.is_postgres() {
            w.sql(" WITH (");
            w.list(&self.options, ", ")?;
            w.sql(")");
        } else {
            for (i, option) in self.options.iter().enumerate() {
                w.sql(if i == 0 { " " } else { ", " });
                option.emit_sqlite_table_option(w)?;
            }
        }
        Ok(())
    }
}
impl SqlEmit for TableExtras {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        if let Some(bound) = &self.partition_bound {
            bound.emit(w)?;
        } else if !self.inherits.is_empty() {
            w.sql(" INHERITS (");
            w.list(&self.inherits, ", ")?;
            w.sql(")");
        }
        if let Some(spec) = &self.partition_spec {
            spec.emit(w)?;
        }
        if let Some(method) = &self.access_method {
            w.sql(" USING ");
            w.ident(method)?;
        }
        Ok(())
    }
}
impl SqlEmit for PartitionSpec {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.postgres_only("PARTITION BY")?;
        if !matches!(self.strategy.as_str(), "LIST" | "RANGE" | "HASH") || self.keys.is_empty() {
            return w.invalid("PARTITION BY", "unknown strategy or missing keys");
        }
        w.sql(" PARTITION BY ");
        w.sql(&self.strategy);
        w.sql(" (");
        w.list(&self.keys, ", ")?;
        w.sql(")");
        Ok(())
    }
}
impl SqlEmit for PartitionBound {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.postgres_only("partition bound")?;
        if self.is_default {
            w.sql(" DEFAULT");
            return Ok(());
        }
        w.sql(" FOR VALUES ");
        match self.strategy.as_str() {
            "l" => self.emit_list_bound(w)?,
            "r" => self.emit_range_bound(w)?,
            "h" => self.emit_hash_bound(w),
            _ => return w.invalid("partition bound", "unknown strategy"),
        }
        Ok(())
    }
}

impl PartitionBound {
    fn emit_list_bound(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.sql("IN (");
        w.list(&self.list, ", ")?;
        w.sql(")");
        Ok(())
    }

    fn emit_range_bound(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        w.sql("FROM (");
        w.list(&self.lower, ", ")?;
        w.sql(") TO (");
        w.list(&self.upper, ", ")?;
        w.sql(")");
        Ok(())
    }

    fn emit_hash_bound(&self, w: &mut SqlWriter) {
        w.sql("WITH (MODULUS ");
        w.number(self.modulus);
        w.sql(", REMAINDER ");
        w.number(self.remainder);
        w.sql(")");
    }
}
impl SqlEmit for PartitionDatum {
    fn emit(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        match self {
            Self::Min => w.sql("MINVALUE"),
            Self::Max => w.sql("MAXVALUE"),
            Self::Value(v) => v.emit(w)?,
        };
        Ok(())
    }
}
impl SyntaxOption {
    fn emit_sqlite_table_option(&self, w: &mut SqlWriter) -> Result<(), DeparseError> {
        if self.value.is_some() || self.namespace.is_some() {
            return w.invalid("SQLite table option", "unexpected option payload");
        }
        match self.name.as_str() {
            "strict" => w.sql("STRICT"),
            "without_rowid" => w.sql("WITHOUT ROWID"),
            _ => return w.invalid("SQLite table option", "unknown option"),
        };
        Ok(())
    }
}

impl SqlEmit for TablespaceStatement {
    fn emit(&self, writer: &mut SqlWriter) -> Result<(), DeparseError> {
        writer.postgres_only("tablespace statement")?;
        match &self.action {
            TablespaceAction::Create {
                owner,
                location,
                options,
            } => {
                writer.sql("CREATE TABLESPACE ");
                writer.ident(&self.name)?;
                if let Some(owner) = owner {
                    writer.sql(" OWNER ");
                    owner.emit(writer)?;
                }
                writer.sql(" LOCATION ");
                writer.string(location)?;
                if !options.is_empty() {
                    writer.sql(" WITH (");
                    writer.list(options, ", ")?;
                    writer.sql(")");
                }
            }
            TablespaceAction::Drop { if_exists } => {
                writer.sql("DROP TABLESPACE ");
                if *if_exists {
                    writer.sql("IF EXISTS ");
                }
                writer.ident(&self.name)?;
            }
            action => {
                writer.sql("ALTER TABLESPACE ");
                writer.ident(&self.name)?;
                match action {
                    TablespaceAction::Rename(new_name) => {
                        writer.sql(" RENAME TO ");
                        writer.ident(new_name)?;
                    }
                    TablespaceAction::Owner(owner) => {
                        writer.sql(" OWNER TO ");
                        owner.emit(writer)?;
                    }
                    TablespaceAction::SetOptions(options) => {
                        writer.sql(" SET (");
                        writer.list(options, ", ")?;
                        writer.sql(")");
                    }
                    TablespaceAction::ResetOptions(options) => {
                        writer.sql(" RESET (");
                        writer.list(options, ", ")?;
                        writer.sql(")");
                    }
                    TablespaceAction::Create { .. } | TablespaceAction::Drop { .. } => {
                        unreachable!("handled by the outer match")
                    }
                }
            }
        }
        Ok(())
    }
}
