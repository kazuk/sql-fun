use std::sync::Arc;

use crate::{
    PostgresDialect,
    ast::{Dialect, ObjectKind, StatementNode, TryFromWithTokens, TypeName},
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, Kind, OwnershipIdentity, ParseContext, SemScalarExpr,
        SequenceId, TableId, TypeReference, ViewId, WithTypmod,
        ownership::RequestedIdentity,
        search_path::{expand_relation_search_path, postgres_database},
        traversal::SemanticVisitor,
    },
    syn::{ListOpt, Opt, Token},
};

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum OidAliasBinding {
    #[default]
    NotApplicable,
    Unresolved,
    InvalidLiteral,
    Bound(CatalogReference),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum CatalogReference {
    Table(TableId),
    View(ViewId),
    Sequence(SequenceId),
    Relation(Arc<FullName>),
    Routine(Arc<OwnershipIdentity>),
}

#[derive(Debug, thiserror::Error)]
enum SignatureError {
    #[error("malformed routine signature")]
    Malformed,
    #[error("unresolved signature argument type")]
    Unresolved,
    #[error(transparent)]
    Postgres(#[from] ::pg_query::Error),
    #[error(transparent)]
    Internal(AnalysisError),
}

struct RoutineSignature {
    name: FullName,
    arguments: Vec<TypeName>,
}

impl RoutineSignature {
    fn parse(literal: &str) -> Result<Self, SignatureError> {
        // Split before the first unquoted parenthesis. PostgreSQL's OID
        // input accepts relation-style names, including unquoted punctuation.
        let mut quoted = false;
        let Some(open) = literal.find(|character| {
            if character == '"' {
                quoted = !quoted;
            }
            character == '(' && !quoted
        }) else {
            return Err(SignatureError::Malformed);
        };
        let Some(name) = FullName::parse_regclass(&literal[..open]) else {
            return Err(SignatureError::Malformed);
        };
        let signature = literal[open..].trim_end();
        // Reuse PostgreSQL's type grammar within a synthetic routine target.
        let sql = format!("DROP FUNCTION sql_fun_oid_alias{signature}");
        let tokens = PostgresDialect::scan(&sql)?;
        let last = tokens.last().ok_or(SignatureError::Malformed)?;
        if !matches!(last.get_token().as_inner(), Some(Token::Ascii41))
            || last.get_end() as usize != sql.len()
        {
            return Err(SignatureError::Malformed);
        }
        let statements = PostgresDialect::parse(&sql)?
            .get_stmts()
            .as_inner()
            .ok_or_else(|| {
                SignatureError::Internal(AnalysisError::unexpected_input_error(
                    "routine signature parser returned no statement list",
                ))
            })?;
        let [statement] = statements.as_slice() else {
            return Err(SignatureError::Malformed);
        };
        let node = statement.get_stmt().as_inner().ok_or_else(|| {
            SignatureError::Internal(AnalysisError::unexpected_input_error(
                "routine signature parser returned an empty statement",
            ))
        })?;
        let StatementNode::DropFunction(drop) = StatementNode::try_from_with_tokens(&node, &tokens)
            .map_err(SignatureError::Internal)?
        else {
            return Err(SignatureError::Malformed);
        };
        let [target] = drop.targets().as_slice() else {
            return Err(SignatureError::Malformed);
        };
        let arguments = target
            .argument_types()
            .as_ref()
            .ok_or(SignatureError::Malformed)?;
        let types = arguments
            .iter()
            .map(|argument| {
                let ty = argument
                    .type_name()
                    .as_ref()
                    .ok_or(SignatureError::Malformed)?;
                if !argument.is_type_only() || ty.set_of() || ty.percent_type() {
                    return Err(SignatureError::Malformed);
                }
                Ok(ty.clone())
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            name,
            arguments: types,
        })
    }

    fn resolve(
        &self,
        context: &impl ParseContext,
    ) -> Result<Vec<Option<TypeReference>>, SignatureError> {
        self.arguments
            .iter()
            .map(|ty| Self::resolve_argument(ty, context).map(Some))
            .collect()
    }

    fn resolve_argument(
        ty: &TypeName,
        context: &impl ParseContext,
    ) -> Result<TypeReference, SignatureError> {
        let bound = OwnershipIdentity::argument_type_from_ast(ty, context)
            .map_err(SignatureError::Internal)?
            .ok_or(SignatureError::Unresolved)?;
        if !ty.modifiers().is_empty() {
            let declaration = WithTypmod::from_ast_declaration(ty, Some(&bound), context)
                .map_err(SignatureError::Internal)?;
            if declaration.validation_error().is_some() {
                return Err(SignatureError::Malformed);
            }
            if !declaration.is_validated() {
                return Err(SignatureError::Unresolved);
            }
        }
        Ok(bound)
    }
}

fn local_name(context: &impl ParseContext, name: FullName) -> Option<FullName> {
    let Some(catalog) = name.catalog() else {
        return Some(name);
    };
    postgres_database(Some(catalog.as_str()), context).ok()?;
    Some(FullName::with_schema(
        name.schema()?.as_str(),
        name.name().as_str(),
    ))
}

impl OidAliasBinding {
    pub(super) const fn sequence(id: SequenceId) -> Self {
        Self::Bound(CatalogReference::Sequence(id))
    }

    pub(super) fn analyze(
        context: &mut impl ParseContext,
        target: &TypeReference,
        operand: &SemScalarExpr,
    ) -> Result<Self, AnalysisError> {
        let binding = Self::resolve(context, target, operand)?;
        binding.report_problem(context, target, operand)?;
        Ok(binding)
    }

    fn resolve(
        context: &impl ParseContext,
        target: &TypeReference,
        operand: &SemScalarExpr,
    ) -> Result<Self, AnalysisError> {
        if context.dialect() != Dialect::postgres() {
            return Ok(Self::NotApplicable);
        }
        let Some(constant) = operand.as_const() else {
            return Ok(Self::NotApplicable);
        };
        let Some(literal) = constant.as_string() else {
            return Ok(Self::NotApplicable);
        };
        let is_target =
            |name| target.same_catalog_type(&TypeReference::from_master_type_name(name), context);
        if !is_target("regclass") && !is_target("regprocedure") {
            return Ok(Self::NotApplicable);
        }
        // PostgreSQL accepts the invalid-OID sentinel and raw unsigned OIDs.
        // Neither supplies a name that can be bound in the analysis catalog.
        if literal == "-" {
            return Ok(Self::NotApplicable);
        }
        if !literal.is_empty() && literal.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(if literal.parse::<u32>().is_ok() {
                Self::NotApplicable
            } else {
                Self::InvalidLiteral
            });
        }
        if is_target("regclass") {
            Ok(Self::resolve_relation(context, literal))
        } else {
            Self::resolve_routine(context, literal)
        }
    }

    fn resolve_relation(context: &impl ParseContext, literal: &str) -> Self {
        let Some(name) = FullName::parse_regclass(literal) else {
            return Self::InvalidLiteral;
        };
        let Some(name) = local_name(context, name) else {
            return Self::Unresolved;
        };
        expand_relation_search_path(context, &name, |key| match context.object_kind(key)? {
            Kind::Table => Some(CatalogReference::Table(context.get_table_impl(key)?.id())),
            Kind::View | Kind::MaterializedView => {
                Some(CatalogReference::View(context.get_view_impl(key)?.id()))
            }
            Kind::Sequence => Some(CatalogReference::Sequence(
                context.get_sequence_impl(key)?.id(),
            )),
            Kind::Index | Kind::CompositeType => {
                Some(CatalogReference::Relation(Arc::new(key.clone())))
            }
        })
        .map_or(Self::Unresolved, Self::Bound)
    }

    fn resolve_routine(context: &impl ParseContext, literal: &str) -> Result<Self, AnalysisError> {
        let resolved = match RoutineSignature::parse(literal) {
            Ok(signature) => signature
                .resolve(context)
                .map(|types| (signature.name, types)),
            Err(error) => Err(error),
        };
        let (name, types) = match resolved {
            Ok(resolved) => resolved,
            Err(
                SignatureError::Malformed
                | SignatureError::Postgres(::pg_query::Error::Scan(_) | ::pg_query::Error::Parse(_)),
            ) => return Ok(Self::InvalidLiteral),
            Err(SignatureError::Unresolved) => return Ok(Self::Unresolved),
            Err(SignatureError::Internal(error)) => return Err(error),
            Err(SignatureError::Postgres(error)) => {
                return Err(AnalysisError::GenericError(Box::new(error)));
            }
        };
        let Some(name) = local_name(context, name) else {
            return Ok(Self::Unresolved);
        };
        let identity = OwnershipIdentity::with_arguments(ObjectKind::ROUTINE, &name, &types);
        Ok(RequestedIdentity::new(&identity, &[])
            .resolve_routine(context)
            .identity()
            .map_or(Self::Unresolved, |identity| {
                Self::Bound(CatalogReference::Routine(Arc::new(identity.clone())))
            }))
    }

    fn report_problem(
        &self,
        context: &mut impl ParseContext,
        target: &TypeReference,
        operand: &SemScalarExpr,
    ) -> Result<(), AnalysisError> {
        if *self == Self::InvalidLiteral
            && let Some(constant) = operand.as_const()
            && let Some(literal) = constant.as_string()
        {
            context.report_analysis_problem(AnalysisProblem::invalid_oid_alias_literal(
                target.diagnostic_type(context).to_string(),
                literal,
            ))?;
        }
        Ok(())
    }

    pub(super) fn visit(&self, visitor: &mut impl SemanticVisitor) -> Result<(), AnalysisError> {
        match self {
            Self::Bound(CatalogReference::Table(id)) => visitor.schema_table(*id),
            Self::Bound(CatalogReference::View(id)) => visitor.schema_view(*id),
            Self::Bound(CatalogReference::Sequence(id)) => visitor.schema_sequence(*id),
            Self::Bound(CatalogReference::Relation(name)) => visitor.schema_relation_identity(name),
            Self::Bound(CatalogReference::Routine(identity)) => visitor.schema_routine(identity),
            Self::NotApplicable | Self::Unresolved | Self::InvalidLiteral => Ok(()),
        }
    }
}

#[cfg(test)]
mod test_oid_alias_binding {
    use std::{path::Path, sync::Arc};

    use crate::{
        ast::ObjectKind,
        context::{
            IndexInfoRead, MutSourcePathWithSpan, ParseContext, SequenceInfoRead, TableInfoRead,
            ViewInfoRead,
        },
        names::{FullName, SchemaName},
        sem::{
            AnalysisError, AnalysisProblem, OwnershipIdentity, PgBuiltInType, ScalarConstExpr,
            SemScalarExpr, SequenceId, TableId, TypeReference, traversal::SemanticVisitor,
        },
        test_helpers::{
            oid_alias::catalog, ownership::apply_ownership_sql, schema_layer, source_span,
        },
    };

    use crate::sem::scalar_expr::cast_expr::oid_alias::{CatalogReference, OidAliasBinding};

    #[rstest::rstest]
    #[case::numeric("regclass", "42", OidAliasBinding::NotApplicable)]
    #[case::sentinel("regprocedure", "-", OidAliasBinding::NotApplicable)]
    #[case::overflow("regclass", "4294967296", OidAliasBinding::InvalidLiteral)]
    #[case::broken_name("regclass", "public.", OidAliasBinding::InvalidLiteral)]
    #[case::missing_relation("regclass", "public.missing", OidAliasBinding::Unresolved)]
    #[case::missing_routine("regprocedure", "public.missing(integer)", OidAliasBinding::Unresolved)]
    #[case::named_parameter(
        "regprocedure",
        "public.missing(n integer)",
        OidAliasBinding::InvalidLiteral
    )]
    #[case::invalid_modifier(
        "regprocedure",
        "public.missing(int4(5))",
        OidAliasBinding::InvalidLiteral
    )]
    #[case::set_returning_argument(
        "regprocedure",
        "public.missing(SETOF integer)",
        OidAliasBinding::InvalidLiteral
    )]
    #[case::comment_tail(
        "regprocedure",
        "public.missing(integer) -- )",
        OidAliasBinding::InvalidLiteral
    )]
    #[case::second_statement(
        "regprocedure",
        "public.missing(integer); SELECT (1)",
        OidAliasBinding::InvalidLiteral
    )]
    fn retains_literal_outcome(
        #[case] target: &str,
        #[case] literal: &str,
        #[case] expected: OidAliasBinding,
    ) {
        let binding = OidAliasBinding::resolve(
            &catalog(),
            &TypeReference::from_master_type_name(target),
            &SemScalarExpr::Const(ScalarConstExpr::string(literal)),
        )
        .unwrap();
        assert_eq!(binding, expected);
    }

    #[test]
    fn preserves_postgres_conversion_error() {
        let error = OidAliasBinding::resolve(
            &catalog(),
            &TypeReference::from_master_type_name("regprocedure"),
            &SemScalarExpr::Const(ScalarConstExpr::string("f(int\0)")),
        )
        .unwrap_err();
        let AnalysisError::GenericError(source) = error else {
            panic!("expected original parser failure, got {error:?}");
        };
        assert!(matches!(
            source.downcast_ref::<::pg_query::Error>(),
            Some(::pg_query::Error::Conversion(_))
        ));
    }

    #[test]
    fn binds_visible_exact_overload() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE FUNCTION public.\"f(name)\"(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE FUNCTION app.\"f(name)\"(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        context.set_search_path(&[SchemaName::from("app"), SchemaName::from("public")]);
        let binding = OidAliasBinding::resolve(
            &context,
            &TypeReference::from_master_type_name("regprocedure"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#""f(name)"(int)"#)),
        )
        .unwrap();
        let OidAliasBinding::Bound(CatalogReference::Routine(identity)) = binding else {
            panic!("expected exact routine binding, got {binding:?}");
        };
        assert_eq!(identity.name(), &FullName::with_schema("public", "f(name)"));
        assert_eq!(
            identity.arguments(),
            Some([context.resolve_bound_type(&PgBuiltInType::int4())].as_slice()),
        );
        let context = apply_ownership_sql(
            context,
            r#"CREATE FUNCTION app."f(name)"(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'"#,
        )?
        .into_context();
        let binding = OidAliasBinding::resolve(
            &context,
            &TypeReference::from_master_type_name("regprocedure"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#""f(name)"(integer)"#)),
        )
        .unwrap();
        let OidAliasBinding::Bound(CatalogReference::Routine(identity)) = binding else {
            panic!("expected shadowing routine binding, got {binding:?}");
        };
        assert_eq!(identity.name(), &FullName::with_schema("app", "f(name)"));
        Ok(())
    }

    #[test]
    fn cast_references_reach_index_view_rule_and_implicit_cast_visitors() -> testresult::TestResult
    {
        let mut context = catalog();
        for sql in [
            "CREATE TABLE public.source_table (id integer)",
            r#"CREATE TABLE public."dependency.target" (id integer)"#,
            "CREATE FUNCTION public.lookup(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let table = context
            .get_table_impl(&FullName::with_schema("public", "dependency.target"))
            .unwrap()
            .id();
        for sql in [
            r#"CREATE INDEX expression_index ON public.source_table
                (('public."dependency.target"'::regclass), ('public.lookup(int)'::regprocedure))"#,
            r#"CREATE VIEW expression_view AS SELECT
                'public."dependency.target"'::regclass AS rel, 'public.lookup(int)'::regprocedure AS proc"#,
            r#"CREATE RULE expression_rule AS ON UPDATE TO public.source_table DO ALSO SELECT
                'public."dependency.target"'::regclass, 'public.lookup(int)'::regprocedure"#,
        ] {
            let result = apply_ownership_sql(context, sql)?;
            let mut references = References::default();
            result.ast().visit_references(&mut references)?;
            assert!(references.tables.contains(&table), "{sql}");
            assert_eq!(references.routines.len(), 1, "{sql}");
            assert_eq!(
                references.routines[0].name(),
                &FullName::with_schema("public", "lookup"),
                "{sql}",
            );
            context = result.into_context();
        }

        let cast = SemScalarExpr::wrap_resolved_implicit_cast(
            &mut context,
            &TypeReference::from_master_type_name("regclass"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#"public."dependency.target""#)),
        )?;
        let mut references = References::default();
        cast.visit(&mut references)?;
        assert_eq!(references.tables, [table]);
        Ok(())
    }

    #[rstest::rstest]
    #[case::array_and_typmod(
        "CREATE FUNCTION signature_test(character varying, integer[]) RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        "signature_test(character varying(5), integer ARRAY)",
        ObjectKind::FUNCTION
    )]
    #[case::procedure(
        "CREATE PROCEDURE signature_test() LANGUAGE sql AS 'SELECT 1'",
        "signature_test()",
        ObjectKind::PROCEDURE
    )]
    fn binds_postgres_routine_signature_forms(
        #[case] definition: &str,
        #[case] literal: &str,
        #[case] kind: ObjectKind,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(catalog(), definition)?.into_context();
        let binding = OidAliasBinding::resolve(
            &context,
            &TypeReference::from_master_type_name("regprocedure"),
            &SemScalarExpr::Const(ScalarConstExpr::string(literal)),
        )
        .unwrap();
        let OidAliasBinding::Bound(CatalogReference::Routine(identity)) = binding else {
            panic!("expected routine binding, got {binding:?}");
        };
        assert_eq!(identity.kind(), kind);
        assert_eq!(
            identity.name(),
            &FullName::with_schema("public", "signature_test")
        );
        Ok(())
    }

    #[test]
    fn binds_all_catalog_relation_kinds() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE TABLE items (id integer)",
            "CREATE VIEW v AS SELECT 1 AS id",
            "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS id",
            "CREATE INDEX ix ON items (id)",
            "CREATE TYPE c AS (id integer)",
            "CREATE SEQUENCE s",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let target = TypeReference::from_master_type_name("regclass");
        let v = context
            .get_view_impl(&FullName::with_schema("public", "v"))
            .unwrap();
        let mv = context
            .get_view_impl(&FullName::with_schema("public", "mv"))
            .unwrap();
        let sequence = context
            .get_sequence_impl(&FullName::with_schema("public", "s"))
            .unwrap();
        for (name, reference) in [
            ("v", CatalogReference::View(v.id())),
            ("mv", CatalogReference::View(mv.id())),
            (
                "ix",
                CatalogReference::Relation(Arc::new(FullName::with_schema("public", "ix"))),
            ),
            (
                "c",
                CatalogReference::Relation(Arc::new(FullName::with_schema("public", "c"))),
            ),
            ("s", CatalogReference::Sequence(sequence.id())),
        ] {
            let value = SemScalarExpr::Const(ScalarConstExpr::string(name));
            assert_eq!(
                OidAliasBinding::resolve(&context, &target, &value)?,
                OidAliasBinding::Bound(reference)
            );
        }
        Ok(())
    }

    #[test]
    fn retains_selected_relation_after_rename_and_name_reuse() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE TABLE app.target (id integer)",
            "CREATE TABLE public.target (id integer)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        context.set_search_path(&[SchemaName::from("app"), SchemaName::from("public")]);
        let name = FullName::with_schema("app", "target");
        let original = context.get_table_impl(&name).unwrap().id();
        let result = apply_ownership_sql(context, "SELECT 'target'::regclass")?;
        let (retained, context) = result.into_parts();
        let frozen = context.freeze();
        let mut child = schema_layer(Path::new("oid_alias_child.sql"), &frozen);
        child.set_source_path_with_span(&source_span());
        child.set_search_path(&[SchemaName::from("app"), SchemaName::from("public")]);
        let child =
            apply_ownership_sql(child, "ALTER TABLE app.target RENAME TO renamed")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TABLE app.target (id integer)")?.into_context();
        assert_eq!(frozen.get_table_impl(&name).unwrap().id(), original);
        let renamed = FullName::with_schema("app", "renamed");
        assert_eq!(child.get_table_impl(&renamed).unwrap().id(), original);
        let replacement = child.get_table_impl(&name).unwrap().id();
        assert_ne!(replacement, original);
        let mut references = References::default();
        retained.visit_references(&mut references)?;
        assert_eq!(references.tables, [original]);
        let mut references = References::default();
        apply_ownership_sql(child, "SELECT 'target'::regclass")?
            .ast()
            .visit_references(&mut references)?;
        assert_eq!(references.tables, [replacement]);
        Ok(())
    }

    #[test]
    fn visits_predicate_binding() -> testresult::TestResult {
        let context =
            apply_ownership_sql(catalog(), "CREATE TABLE items (id integer)")?.into_context();
        let context =
            apply_ownership_sql(context, "CREATE TABLE target (id integer)")?.into_context();
        let table = context
            .get_table_impl(&FullName::with_schema("public", "target"))
            .unwrap()
            .id();
        let result = apply_ownership_sql(
            context,
            "CREATE INDEX partial_items ON items (id) WHERE 'target'::regclass IS NOT NULL",
        )?;
        assert!(
            result
                .context()
                .get_index_impl(&FullName::with_schema("public", "partial_items"))
                .is_some()
        );
        let mut references = References::default();
        result.ast().visit_references(&mut references)?;
        assert!(references.tables.contains(&table));
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("SELECT NULL::regclass, 'public.missing'::regclass, p::regclass FROM inputs")]
    #[case::implicit("SELECT nextval(NULL), nextval('public.missing'), nextval(p) FROM inputs")]
    fn absent_and_runtime_operands_have_no_references(#[case] sql: &str) -> testresult::TestResult {
        let context =
            apply_ownership_sql(catalog(), "CREATE TABLE inputs (p text)")?.into_context();
        let result = apply_ownership_sql(context, sql)?;
        let mut references = References::default();
        result.ast().visit_references(&mut references)?;
        let source = result
            .context()
            .get_table_impl(&FullName::with_schema("public", "inputs"))
            .unwrap()
            .id();
        assert!(references.tables.iter().all(|id| *id == source));
        assert!(
            result.context().problems().is_empty(),
            "{:?}",
            result.context().problems()
        );
        assert!(references.routines.is_empty());
        assert!(references.sequences.is_empty());
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("SELECT 'public.'::regclass")]
    #[case::implicit("SELECT nextval('public.')")]
    fn reports_malformed_explicit_and_implicit_casts(#[case] sql: &str) -> testresult::TestResult {
        let result = apply_ownership_sql(catalog(), sql)?;
        assert_eq!(
            result
                .context()
                .problems()
                .iter()
                .filter(|problem| matches!(problem, AnalysisProblem::InvalidOidAliasLiteral(_)))
                .count(),
            1,
        );
        let mut references = References::default();
        result.ast().visit_references(&mut references)?;
        assert!(references.sequences.is_empty());
        Ok(())
    }

    #[test]
    fn reports_once_for_assignments_and_selected_operator_operands() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE TABLE alias_inputs (target regclass)",
            "CREATE FUNCTION alias_compare(regclass, regclass) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE OPERATOR public.=== (LEFTARG = regclass, RIGHTARG = regclass, FUNCTION = public.alias_compare)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let mut previous = 0;
        for sql in [
            "INSERT INTO alias_inputs VALUES ('public.')",
            "UPDATE alias_inputs SET target = 'public.'",
            "SELECT 'public.' OPERATOR(public.===) 'alias_inputs'::regclass",
        ] {
            let result = apply_ownership_sql(context, sql)?;
            let count = result
                .context()
                .problems()
                .iter()
                .filter(|problem| matches!(problem, AnalysisProblem::InvalidOidAliasLiteral(_)))
                .count();
            assert_eq!(
                count - previous,
                1,
                "{sql}: {:?}",
                result.context().problems()
            );
            previous = count;
            context = result.into_context();
        }
        Ok(())
    }

    #[derive(Default)]
    struct References {
        tables: Vec<TableId>,
        routines: Vec<OwnershipIdentity>,
        sequences: Vec<SequenceId>,
    }

    impl SemanticVisitor for References {
        fn schema_table(&mut self, id: TableId) -> Result<(), AnalysisError> {
            self.tables.push(id);
            Ok(())
        }

        fn schema_sequence(&mut self, id: SequenceId) -> Result<(), AnalysisError> {
            self.sequences.push(id);
            Ok(())
        }

        fn schema_routine(&mut self, identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
            self.routines.push(identity.clone());
            Ok(())
        }
    }
}
