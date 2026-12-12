use std::sync::Arc;

use crate::{
    PostgresDialect,
    ast::{Dialect, DropFunction, ObjectKind, StatementNode, TryFromWithTokens},
    names::FullName,
    sem::{
        AnalysisError, Kind, OwnershipIdentity, ParseContext, SemScalarExpr, SequenceId, TableId,
        TypeReference, ViewId, WithTypmod,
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

fn parse_signature(signature: &str) -> Option<DropFunction> {
    // Reuse PostgreSQL's signature grammar with a fixed routine name.
    let sql = format!("DROP FUNCTION sql_fun_oid_alias{signature}");
    let tokens = PostgresDialect::scan(&sql).ok()?;
    let last = tokens.last()?;
    if !matches!(last.get_token().as_inner(), Some(Token::Ascii41))
        || last.get_end() as usize != sql.len()
    {
        return None;
    }
    let statements = PostgresDialect::parse(&sql).ok()?.get_stmts().as_inner()?;
    let [statement] = statements.as_slice() else {
        return None;
    };
    let node = statement.get_stmt().as_inner()?;
    match StatementNode::try_from_with_tokens(&node, &tokens).ok()? {
        StatementNode::DropFunction(drop) => Some(drop),
        _ => None,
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

    pub(super) fn resolve(
        context: &impl ParseContext,
        target: &TypeReference,
        operand: &SemScalarExpr,
    ) -> Self {
        if context.dialect() != Dialect::postgres() {
            return Self::NotApplicable;
        }
        let Some(constant) = operand.as_const() else {
            return Self::NotApplicable;
        };
        let Some(literal) = constant.as_string() else {
            return Self::NotApplicable;
        };
        let is_target =
            |name| target.same_catalog_type(&TypeReference::from_master_type_name(name), context);
        let resolve_name: fn(&_, &str) -> Self = if is_target("regclass") {
            Self::resolve_relation
        } else if is_target("regprocedure") {
            Self::resolve_routine
        } else {
            return Self::NotApplicable;
        };
        // PostgreSQL accepts the invalid-OID sentinel and raw unsigned OIDs.
        // Neither supplies a name that can be bound in the analysis catalog.
        if literal == "-" {
            return Self::NotApplicable;
        }
        if !literal.is_empty() && literal.bytes().all(|byte| byte.is_ascii_digit()) {
            return if literal.parse::<u32>().is_ok() {
                Self::NotApplicable
            } else {
                Self::InvalidLiteral
            };
        }
        resolve_name(context, literal)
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

    fn resolve_routine(context: &impl ParseContext, literal: &str) -> Self {
        // Split before the first unquoted parenthesis. PostgreSQL's OID
        // input accepts relation-style names, including unquoted punctuation.
        let mut quoted = false;
        let Some(open) = literal.find(|character| {
            if character == '"' {
                quoted = !quoted;
            }
            character == '(' && !quoted
        }) else {
            return Self::InvalidLiteral;
        };
        let Some(name) = FullName::parse_regclass(&literal[..open]) else {
            return Self::InvalidLiteral;
        };
        let Some(name) = local_name(context, name) else {
            return Self::Unresolved;
        };
        let Some(drop) = parse_signature(literal[open..].trim_end()) else {
            return Self::InvalidLiteral;
        };
        let [target] = drop.targets().as_slice() else {
            return Self::InvalidLiteral;
        };
        let Some(arguments) = target.argument_types() else {
            return Self::InvalidLiteral;
        };
        if arguments.iter().any(|arg| !arg.is_type_only()) {
            return Self::InvalidLiteral;
        }
        let mut types = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let Some(ty) = argument.type_name() else {
                return Self::InvalidLiteral;
            };
            if ty.set_of() || ty.percent_type() {
                return Self::InvalidLiteral;
            }
            let Ok(Some(bound)) = OwnershipIdentity::argument_type_from_ast(ty, context) else {
                return Self::Unresolved;
            };
            if !ty.modifiers().is_empty() {
                let Ok(declaration) = WithTypmod::from_ast_declaration(ty, Some(&bound), context)
                else {
                    return Self::Unresolved;
                };
                if declaration.validation_error().is_some() {
                    return Self::InvalidLiteral;
                }
                if !declaration.is_validated() {
                    return Self::Unresolved;
                }
            }
            types.push(Some(bound));
        }
        let identity = OwnershipIdentity::with_arguments(ObjectKind::ROUTINE, &name, &types);
        RequestedIdentity::new(&identity, &[])
            .resolve_routine(context)
            .identity()
            .map_or(Self::Unresolved, |identity| {
                Self::Bound(CatalogReference::Routine(Arc::new(identity.clone())))
            })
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
    use crate::{
        context::{MutSourcePathWithSpan, ParseContext, SchemaFileContext, TableInfoRead},
        names::{FullName, SchemaName},
        sem::{
            AnalysisError, CastContext, CastDefinition, OwnershipIdentity, PgBuiltInType,
            ScalarConstExpr, SemScalarExpr, TableId, TypeReference, traversal::SemanticVisitor,
        },
        test_helpers::{
            TestParseContext, ownership::apply_ownership_sql, schema_layer, source_span,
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
        );
        assert_eq!(binding, expected);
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
        );
        let OidAliasBinding::Bound(CatalogReference::Routine(identity)) = binding else {
            panic!("expected exact routine binding, got {binding:?}");
        };
        assert_eq!(identity.name(), &FullName::with_schema("public", "f(name)"));
        assert_eq!(
            identity.arguments(),
            Some([context.resolve_bound_type(&PgBuiltInType::int4())].as_slice()),
        );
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
            &context,
            &TypeReference::from_master_type_name("regclass"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#"public."dependency.target""#)),
        );
        let mut references = References::default();
        cast.visit(&mut references)?;
        assert_eq!(references.tables, [table]);
        Ok(())
    }

    #[derive(Default)]
    struct References {
        tables: Vec<TableId>,
        routines: Vec<OwnershipIdentity>,
    }

    impl SemanticVisitor for References {
        fn schema_table(&mut self, id: TableId) -> Result<(), AnalysisError> {
            self.tables.push(id);
            Ok(())
        }

        fn schema_routine(&mut self, identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
            self.routines.push(identity.clone());
            Ok(())
        }
    }

    fn catalog() -> SchemaFileContext {
        let mut base = TestParseContext::default();
        base.set_search_path(&[SchemaName::from("public")]);
        for name in ["int4", "text", "regclass", "regprocedure"] {
            base.setup_type(TypeReference::from_master_type_name(name));
        }
        for name in ["regclass", "regprocedure"] {
            base.set_get_implicit_cast_result(
                &PgBuiltInType::text(),
                &TypeReference::from_master_type_name(name),
                Some(CastDefinition::new(CastContext::implicit())),
            );
        }
        let mut context = schema_layer(std::path::Path::new("oid_alias.sql"), &base.freeze());
        context.set_source_path_with_span(&source_span());
        context
    }
}
