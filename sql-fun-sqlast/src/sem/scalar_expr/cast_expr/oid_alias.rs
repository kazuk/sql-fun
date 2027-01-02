use crate::catalog_objects::CollationId;

use crate::sem::{ForeignTableId, IndexId, TextSearchConfigurationId, TextSearchDictionaryId};
use std::sync::Arc;

use crate::{
    PostgresDialect,
    ast::{Dialect, ObjectKind, StatementNode, TryFromWithTokens, TypeName},
    context::TypeId,
    names::{FullName, OperatorName},
    sem::{
        AnalysisError, AnalysisProblem, Kind, OperatorIdentity, OperatorLookupService,
        OwnershipIdentity, ParseContext, SemScalarExpr, SemanticVisitor, SequenceId, TableId,
        TypeReference, ViewId, WithTypmod,
        ownership::RequestedIdentity,
        search_path::{expand_relation_search_path, expand_search_path_inst, postgres_database},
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
    ForeignTable(ForeignTableId),
    Index(IndexId),
    Sequence(SequenceId),
    CompositeRelation(TypeId),
    Routine(Arc<OwnershipIdentity>),
    Type(TypeReference),
    Operator(Arc<OperatorIdentity>),
    Collation(Arc<FullName>, Option<CollationId>),
    Namespace(Arc<FullName>),
    Role(Arc<FullName>),
    Database(Arc<FullName>),
    TextSearchConfiguration(TextSearchConfigurationId),
    TextSearchDictionary(TextSearchDictionaryId),
}

impl CatalogReference {
    const fn composite_relation(id: TypeId) -> Self {
        Self::CompositeRelation(id)
    }

    const fn index(id: IndexId) -> Self {
        Self::Index(id)
    }

    fn visit(&self, visitor: &mut impl SemanticVisitor) -> Result<(), AnalysisError> {
        match self {
            Self::Table(id) => visitor.schema_table(*id),
            Self::ForeignTable(id) => visitor.schema_foreign_table(*id),
            Self::View(id) => visitor.schema_view(*id),
            Self::Index(id) => visitor.schema_index(*id),
            Self::Sequence(id) => visitor.schema_sequence(*id),
            Self::CompositeRelation(id) => visitor.schema_composite_relation(*id),
            Self::Routine(identity) => visitor.schema_routine(identity),
            Self::Type(reference) => visitor.schema_type(reference),
            Self::Operator(identity) => {
                visitor.operator_overload(identity);
                Ok(())
            }
            Self::Collation(name, id) => {
                visitor.schema_collation(name, *id);
                Ok(())
            }
            Self::Namespace(name) => visitor.schema_namespace(name),
            Self::Role(name) => visitor.catalog_role(name),
            Self::Database(name) => visitor.catalog_database(name),
            Self::TextSearchConfiguration(id) => visitor.schema_text_search_configuration(*id),
            Self::TextSearchDictionary(id) => visitor.schema_text_search_dictionary(*id),
        }
    }
}

#[derive(Clone, Copy)]
enum OidAliasKind {
    Relation,
    RoutineSignature,
    Type,
    RoutineName,
    OperatorSignature,
    OperatorName,
    Collation,
    Namespace,
    Role,
    Database,
    Dictionary,
    Configuration,
}

impl OidAliasKind {
    fn from_target(context: &impl ParseContext, target: &TypeReference) -> Option<Self> {
        let name = target.effective_name(context)?;
        if target.is_array() != Some(false)
            || !name
                .schema()
                .is_some_and(|schema| schema.as_str() == "pg_catalog")
        {
            return None;
        }
        Some(match name.name().as_str() {
            "regclass" => Self::Relation,
            "regprocedure" => Self::RoutineSignature,
            "regtype" => Self::Type,
            "regproc" => Self::RoutineName,
            "regoperator" => Self::OperatorSignature,
            "regoper" => Self::OperatorName,
            "regcollation" => Self::Collation,
            "regnamespace" => Self::Namespace,
            "regrole" => Self::Role,
            "regdatabase" => Self::Database,
            "regdictionary" => Self::Dictionary,
            "regconfig" => Self::Configuration,
            _ => return None,
        })
    }

    const fn accepts_dash(self) -> bool {
        !matches!(self, Self::OperatorName | Self::OperatorSignature)
    }

    const fn requires_unqualified_name(self) -> bool {
        matches!(self, Self::Namespace | Self::Role | Self::Database)
    }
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
        let (name, signature) = split_signature(literal)?;
        let StatementNode::DropFunction(drop) =
            parse_signature(&format!("DROP FUNCTION sql_fun_oid_alias{signature}"))?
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

fn split_signature(literal: &str) -> Result<(FullName, &str), SignatureError> {
    let mut quoted = false;
    let open = literal
        .find(|character| {
            if character == '"' {
                quoted = !quoted;
            }
            character == '(' && !quoted
        })
        .ok_or(SignatureError::Malformed)?;
    let name = FullName::parse_regclass(&literal[..open]).ok_or(SignatureError::Malformed)?;
    Ok((name, literal[open..].trim_end()))
}

fn parse_signature(sql: &str) -> Result<StatementNode, SignatureError> {
    let tokens = PostgresDialect::scan(sql)?;
    let last = tokens.last().ok_or(SignatureError::Malformed)?;
    if !matches!(last.get_token().as_inner(), Some(Token::Ascii41))
        || last.get_end() as usize != sql.len()
    {
        return Err(SignatureError::Malformed);
    }
    let tree = PostgresDialect::parse(sql)?;
    let statements = tree
        .get_stmts()
        .as_inner()
        .ok_or(SignatureError::Malformed)?;
    let [statement] = statements.as_slice() else {
        return Err(SignatureError::Malformed);
    };
    let node = statement
        .get_stmt()
        .as_inner()
        .ok_or(SignatureError::Malformed)?;
    StatementNode::try_from_with_tokens(&node, &tokens).map_err(SignatureError::Internal)
}

// NONE occupies an operand slot in regoperator input. It is not a SQL type
// name, so split the slots before passing each type through the shared parser.
fn operator_arguments(signature: &str) -> Result<(&str, &str), SignatureError> {
    let arguments = signature
        .strip_prefix('(')
        .ok_or(SignatureError::Malformed)?
        .strip_suffix(')')
        .ok_or(SignatureError::Malformed)?;
    let mut quoted = false;
    let mut depth = 0;
    let mut separator = None;
    for (index, character) in arguments.char_indices() {
        if character == '"' {
            quoted = !quoted;
        }
        if quoted {
            continue;
        }
        match character {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 && separator.is_some() => return Err(SignatureError::Malformed),
            ',' if depth == 0 => separator = Some(index),
            _ => {}
        }
    }
    let comma = separator.ok_or(SignatureError::Malformed)?;
    let left = arguments[..comma].trim();
    let right = arguments[comma + 1..].trim();
    if quoted || depth != 0 || left.is_empty() || right.is_empty() {
        return Err(SignatureError::Malformed);
    }
    Ok((left, right))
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
        let Some(alias) = OidAliasKind::from_target(context, target) else {
            return Ok(Self::NotApplicable);
        };
        if literal == "-" && alias.accepts_dash() {
            return Ok(Self::NotApplicable);
        }
        if !literal.is_empty() && literal.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(if literal.parse::<u32>().is_ok() {
                Self::NotApplicable
            } else {
                Self::InvalidLiteral
            });
        }
        let resolved = match alias {
            OidAliasKind::Relation => return Ok(Self::resolve_relation(context, literal)),
            OidAliasKind::RoutineSignature => Self::resolve_routine(context, literal),
            OidAliasKind::Type => Self::parse_type(context, literal)
                .map(|reference| Some(CatalogReference::Type(reference))),
            OidAliasKind::OperatorSignature => Self::resolve_operator(context, literal),
            _ => Self::resolve_named_alias(context, alias, literal),
        };
        match resolved {
            Ok(reference) => Ok(reference.map_or(Self::Unresolved, Self::Bound)),
            Err(
                SignatureError::Malformed
                | SignatureError::Postgres(::pg_query::Error::Scan(_) | ::pg_query::Error::Parse(_)),
            ) => Ok(Self::InvalidLiteral),
            Err(SignatureError::Unresolved) => Ok(Self::Unresolved),
            Err(SignatureError::Internal(error)) => Err(error),
            Err(SignatureError::Postgres(error)) => {
                Err(AnalysisError::GenericError(Box::new(error)))
            }
        }
    }

    fn resolve_operator(
        context: &impl ParseContext,
        literal: &str,
    ) -> Result<Option<CatalogReference>, SignatureError> {
        let (name, signature) = split_signature(literal)?;
        let (left, right) = operator_arguments(signature)?;
        let left = if left.eq_ignore_ascii_case("none") {
            None
        } else {
            Some(Self::parse_type(context, left)?)
        };
        if right.eq_ignore_ascii_case("none") {
            // PostgreSQL has no postfix operators on the supported versions.
            return Ok(None);
        }
        let right = Self::parse_type(context, right)?;
        let name = local_name(context, name).ok_or(SignatureError::Unresolved)?;
        Ok(OperatorIdentity::resolve(
            &OperatorName::from_full_name(&name),
            left.as_ref(),
            &right,
            context,
        )
        .map(|(identity, _)| CatalogReference::Operator(Arc::new(identity))))
    }

    fn parse_type(
        context: &impl ParseContext,
        literal: &str,
    ) -> Result<TypeReference, SignatureError> {
        let signature = RoutineSignature::parse(&format!("sql_fun_oid_alias({literal}\n)"))?;
        let [ty] = signature.arguments.as_slice() else {
            return Err(SignatureError::Malformed);
        };
        RoutineSignature::resolve_argument(ty, context)
    }

    fn resolve_named_alias(
        context: &impl ParseContext,
        alias: OidAliasKind,
        literal: &str,
    ) -> Result<Option<CatalogReference>, SignatureError> {
        let name = FullName::parse_regclass(literal).ok_or(SignatureError::Malformed)?;
        if alias.requires_unqualified_name() && name.schema().is_some() {
            return Err(SignatureError::Malformed);
        }
        let name = local_name(context, name).ok_or(SignatureError::Unresolved)?;
        let local = name.name().as_str();
        Ok(match alias {
            OidAliasKind::RoutineName => Self::bind_routine(
                context,
                &OwnershipIdentity::named(ObjectKind::ROUTINE, &name),
            ),
            OidAliasKind::OperatorName => OperatorLookupService::new(context)
                .unique_named(&OperatorName::from_full_name(&name))
                .map(|identity| CatalogReference::Operator(Arc::new(identity))),
            OidAliasKind::Collation => context
                .lookup_collation(&name)
                .resolved_name()
                .cloned()
                .map(|name| {
                    let id = context.collation_id(&name);
                    CatalogReference::Collation(Arc::new(name), id)
                }),
            OidAliasKind::Namespace => context
                .schema_definition(local)
                .map(|_| CatalogReference::Namespace(Arc::new(name))),
            OidAliasKind::Role => context
                .role_by_name(local)
                .map(|_| CatalogReference::Role(Arc::new(name))),
            OidAliasKind::Database => Self::resolve_database(context, name),
            OidAliasKind::Configuration => expand_search_path_inst(context, &name, |key| {
                let definition = context.text_search_configuration(key)?;
                Some(CatalogReference::TextSearchConfiguration(definition.id()))
            }),
            OidAliasKind::Dictionary => expand_search_path_inst(context, &name, |key| {
                let definition = context.text_search_dictionary(key)?;
                Some(CatalogReference::TextSearchDictionary(definition.id()))
            }),
            _ => None,
        })
    }

    fn resolve_database(context: &impl ParseContext, name: FullName) -> Option<CatalogReference> {
        let metadata = context.metadata();
        let local = name.name().as_str();
        if metadata.database_name() == Some(local)
            || metadata
                .related_database_names()
                .iter()
                .any(|database| database == local)
        {
            Some(CatalogReference::Database(Arc::new(name)))
        } else {
            None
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
            Kind::ForeignTable => Some(CatalogReference::ForeignTable(
                context.foreign_table(key)?.id(),
            )),
            Kind::Table => Some(CatalogReference::Table(context.get_table_impl(key)?.id())),
            Kind::View | Kind::MaterializedView => {
                Some(CatalogReference::View(context.get_view_impl(key)?.id()))
            }
            Kind::Sequence => Some(CatalogReference::Sequence(
                context.get_sequence_impl(key)?.id(),
            )),
            Kind::Index => Some(CatalogReference::index(context.get_index_impl(key)?.id())),
            Kind::CompositeType => context
                .type_id_impl(key)
                .map(CatalogReference::composite_relation),
        })
        .map_or(Self::Unresolved, Self::Bound)
    }

    fn resolve_routine(
        context: &impl ParseContext,
        literal: &str,
    ) -> Result<Option<CatalogReference>, SignatureError> {
        let signature = RoutineSignature::parse(literal)?;
        let types = signature.resolve(context)?;
        let name = local_name(context, signature.name).ok_or(SignatureError::Unresolved)?;
        let identity = OwnershipIdentity::with_arguments(ObjectKind::ROUTINE, &name, &types);
        Ok(Self::bind_routine(context, &identity))
    }

    fn bind_routine(
        context: &impl ParseContext,
        identity: &OwnershipIdentity,
    ) -> Option<CatalogReference> {
        RequestedIdentity::new(identity, &[])
            .resolve_routine(context)
            .identity()
            .map(|identity| CatalogReference::Routine(Arc::new(identity.clone())))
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
            Self::Bound(reference) => reference.visit(visitor),
            Self::NotApplicable | Self::Unresolved | Self::InvalidLiteral => Ok(()),
        }
    }
}

#[cfg(test)]
mod test_oid_alias_binding {
    use crate::{
        catalog_objects::CollationId, test_helpers::set_search_path as configure_search_path,
    };
    use std::{path::Path, sync::Arc};

    use crate::{
        ast::ObjectKind,
        context::{MutSourcePathWithSpan, ParseContext, TypeId},
        names::FullName,
        sem::{
            AnalysisError, AnalysisProblem, CatalogNameLookup, IndexId, OperatorIdentity,
            OwnershipIdentity, PgBuiltInType, ScalarConstExpr, SemScalarExpr, SemanticVisitor,
            SequenceId, TableId, TextSearchDictionaryId, TypeReference,
        },
        test_helpers::{
            apply_ownership_sql, oid_alias_catalog as catalog, schema_layer, source_span,
        },
    };

    use crate::{
        sem::scalar_expr::cast_expr::oid_alias::{CatalogReference, OidAliasBinding},
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::numeric("regclass", "42", OidAliasBinding::NotApplicable)]
    #[case::sentinel("regprocedure", "-", OidAliasBinding::NotApplicable)]
    #[case::overflow("regclass", "4294967296", OidAliasBinding::InvalidLiteral)]
    #[case::broken_name("regclass", "public.", OidAliasBinding::InvalidLiteral)]
    #[case::empty_quoted_namespace("regnamespace", r#""""#, OidAliasBinding::InvalidLiteral)]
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
        configure_search_path(&mut context, &["app", "public"]);
        let binding = OidAliasBinding::resolve(
            &context,
            &TypeReference::from_master_type_name("regprocedure"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#""f(name)"(int)"#)),
        )
        .unwrap();
        let OidAliasBinding::Bound(CatalogReference::Routine(identity)) = binding else {
            panic!("expected exact routine binding, got {binding:?}");
        };
        assert_eq!(
            identity.routine_name(),
            &FullName::with_schema("public", "f(name)")
        );
        assert_eq!(
            identity.arguments(),
            Some([Some(PgBuiltInType::int4().bind_in(&context))].as_slice()),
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
        assert_eq!(
            identity.routine_name(),
            &FullName::with_schema("app", "f(name)")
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
            .as_catalog()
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
                references.routines[0].routine_name(),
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
            identity.routine_name(),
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
            .as_catalog()
            .get_view_impl(&FullName::with_schema("public", "v"))
            .unwrap();
        let mv = context
            .as_catalog()
            .get_view_impl(&FullName::with_schema("public", "mv"))
            .unwrap();
        let sequence = context
            .as_catalog()
            .get_sequence_impl(&FullName::with_schema("public", "s"))
            .unwrap();
        for (name, reference) in [
            ("v", CatalogReference::View(v.id())),
            ("mv", CatalogReference::View(mv.id())),
            (
                "ix",
                CatalogReference::index(
                    context
                        .as_catalog()
                        .get_index_impl(&FullName::with_schema("public", "ix"))
                        .unwrap()
                        .id(),
                ),
            ),
            (
                "c",
                CatalogReference::composite_relation(
                    context
                        .as_catalog()
                        .type_id_impl(&FullName::with_schema("public", "c"))
                        .unwrap(),
                ),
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
    fn retained_composite_relation_survives_name_reuse_in_sibling_layers() -> testresult::TestResult
    {
        let create = "CREATE TYPE public.c AS (id integer)";
        let context = apply_ownership_sql(catalog(), create)?.into_context();
        let name = FullName::with_schema("public", "c");
        let original = context.as_catalog().type_id_impl(&name).unwrap();
        let query = "SELECT 'c'::regclass, 'public.c'::regclass, 'c'::regtype";
        let (retained, context) = apply_ownership_sql(context, query)?.into_parts();
        let parent = context.freeze();
        let renamed = FullName::with_schema("public", "renamed");
        let mut siblings = Vec::new();
        for (sql, expected) in [
            ("ALTER TYPE public.c RENAME TO renamed", Some(&renamed)),
            ("DROP TYPE public.c", None),
        ] {
            let mut child = schema_layer(Path::new("child.sql"), &parent);
            child.set_source_path_with_span(&source_span());
            configure_search_path(&mut child, &["public"]);
            let child = apply_ownership_sql(child, sql)?.into_context();
            let child = apply_ownership_sql(child, create)?.into_context();
            assert_eq!(
                child
                    .as_catalog()
                    .type_declaration_impl(original)
                    .map(|(name, _)| name),
                expected
            );
            let replacement = child.as_catalog().type_id_impl(&name).unwrap();
            assert_ne!(replacement, original);
            let mut references = References::default();
            retained.visit_references(&mut references)?;
            assert_eq!(references.composites, [original, original]);
            let ty = TypeReference::bound(original, false);
            assert_eq!(references.types.iter().filter(|r| **r == ty).count(), 1);
            let (fresh, child) = apply_ownership_sql(child, query)?.into_parts();
            let mut references = References::default();
            fresh.visit_references(&mut references)?;
            assert_eq!(references.composites, [replacement, replacement]);
            assert!(
                references
                    .types
                    .contains(&TypeReference::bound(replacement, false))
            );
            assert_eq!(parent.catalog().type_id_impl(&name), Some(original));
            siblings.push(child);
        }
        assert_eq!(
            siblings[0].as_catalog().type_id_impl(&renamed),
            Some(original)
        );
        assert_ne!(
            siblings[0].as_catalog().type_id_impl(&name),
            siblings[1].as_catalog().type_id_impl(&name)
        );
        Ok(())
    }

    #[test]
    fn retained_index_does_not_follow_name_reuse() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE TABLE app.items (id integer)",
            "CREATE TABLE public.items (id integer)",
            "CREATE INDEX ix ON app.items (id)",
            "CREATE INDEX ix ON public.items (id)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        configure_search_path(&mut context, &["app", "public"]);
        let name = FullName::with_schema("app", "ix");
        let original = context.as_catalog().get_index_impl(&name).unwrap().id();
        let query = "SELECT 'ix'::regclass";
        let (retained, context) = apply_ownership_sql(context, query)?.into_parts();
        let parent = context.freeze();
        let mut child = schema_layer(Path::new("index.sql"), &parent);
        child.set_source_path_with_span(&source_span());
        configure_search_path(&mut child, &["app", "public"]);
        for sql in ["DROP INDEX app.ix", "CREATE INDEX ix ON app.items (id)"] {
            child = apply_ownership_sql(child, sql)?.into_context();
            assert!(child.as_catalog().get_index_by_id(original).is_none());
        }
        assert_eq!(
            parent.catalog().get_index_by_id(original).unwrap().name(),
            &name
        );
        let replacement = child.as_catalog().get_index_impl(&name).unwrap().id();
        assert_ne!(replacement, original);
        let mut references = References::default();
        retained.visit_references(&mut references)?;
        assert_eq!(references.indexes, [original]);
        apply_ownership_sql(child, query)?
            .ast()
            .visit_references(&mut references)?;
        assert_eq!(references.indexes, [original, replacement]);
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
        configure_search_path(&mut context, &["app", "public"]);
        let name = FullName::with_schema("app", "target");
        let original = context.as_catalog().get_table_impl(&name).unwrap().id();
        let result = apply_ownership_sql(context, "SELECT 'target'::regclass")?;
        let (retained, context) = result.into_parts();
        let frozen = context.freeze();
        let mut child = schema_layer(Path::new("oid_alias_child.sql"), &frozen);
        child.set_source_path_with_span(&source_span());
        configure_search_path(&mut child, &["app", "public"]);
        let child =
            apply_ownership_sql(child, "ALTER TABLE app.target RENAME TO renamed")?.into_context();
        let child =
            apply_ownership_sql(child, "CREATE TABLE app.target (id integer)")?.into_context();
        assert_eq!(
            frozen.catalog().get_table_impl(&name).unwrap().id(),
            original
        );
        let renamed = FullName::with_schema("app", "renamed");
        assert_eq!(
            child.as_catalog().get_table_impl(&renamed).unwrap().id(),
            original
        );
        let replacement = child.as_catalog().get_table_impl(&name).unwrap().id();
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
            .as_catalog()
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
                .as_catalog()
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
            .as_catalog()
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
        assert!(references.indexes.is_empty());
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
        assert!(references.indexes.is_empty());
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

    #[rstest::rstest]
    #[case::postgres17("17")]
    #[case::postgres18("18")]
    #[case::postgres19("19")]
    fn regnamespace_uses_effective_catalog(#[case] version: &str) -> testresult::TestResult {
        use crate::{context::SchemaFileContext, test_helpers, test_helpers::heavy};
        let context = test_helpers::schema_creation_child(heavy::postgres_root(version)?);
        let context = apply_ownership_sql(context, r#"CREATE SCHEMA "App.Data""#)?.into_context();
        let context = test_helpers::schema_creation_child(context.freeze());
        let target = TypeReference::from_master_type_name("regnamespace");
        let check = |context: &SchemaFileContext,
                     literal: &str,
                     expected: Option<&str>|
         -> Result<(), AnalysisError> {
            let operand = SemScalarExpr::Const(ScalarConstExpr::string(literal));
            let binding = OidAliasBinding::resolve(context, &target, &operand)?;
            let mut references = References::default();
            binding.visit(&mut references)?;
            if let Some(name) = expected {
                let name = FullName::from_local_name(name);
                assert_eq!(
                    binding,
                    OidAliasBinding::Bound(CatalogReference::Namespace(Arc::new(name.clone())))
                );
                assert_eq!(references.namespaces, [name]);
            } else {
                assert_eq!(binding, OidAliasBinding::Unresolved);
                assert!(references.namespaces.is_empty());
            }
            Ok(())
        };
        check(&context, "pg_catalog", Some("pg_catalog"))?;
        check(&context, "pg_toast", Some("pg_toast"))?;
        check(&context, "public", None)?;
        check(&context, r#""App.Data""#, Some("App.Data"))?;
        check(&context, r#""app.data""#, None)?;
        check(&context, "absent", None)?;
        check(&context, "information_schema", Some("information_schema"))?;
        let removed = apply_ownership_sql(context, r#"DROP SCHEMA "App.Data""#)?.into_context();
        check(&removed, r#""App.Data""#, None)?;
        let recreated = apply_ownership_sql(removed, r#"CREATE SCHEMA "App.Data""#)?.into_context();
        check(&recreated, r#""App.Data""#, Some("App.Data"))?;
        Ok(())
    }

    #[test]
    fn visits_type_operator_routine_namespace_and_role_bindings() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE TYPE app.status AS ENUM ('ready')",
            "CREATE FUNCTION app.lexize(internal, internal, internal, internal) RETURNS internal LANGUAGE c AS 'alias_lexize'",
            "CREATE TEXT SEARCH TEMPLATE app.template (LEXIZE = app.lexize)",
            "CREATE TEXT SEARCH DICTIONARY app.dictionary (TEMPLATE = app.template)",
            "CREATE FUNCTION app.compare(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE FUNCTION app.prefix(integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE OPERATOR app.=== (LEFTARG = integer, RIGHTARG = integer, FUNCTION = app.compare)",
            "CREATE OPERATOR app.!! (RIGHTARG = integer, FUNCTION = app.prefix)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        configure_search_path(&mut context, &["app"]);
        let result = apply_ownership_sql(
            context,
            r#"
            SELECT 'status[]'::regtype, 'integer -- builtin'::regtype,
                   'compare'::regproc, '==='::regoper, '!!(NONE, integer)'::regoperator,
                   'app'::regnamespace, 'pg_catalog'::regnamespace, '"Alias Role"'::regrole,
                   'dictionary'::regdictionary
        "#,
        )?;
        assert!(
            result.context().problems().is_empty(),
            "{:?}",
            result.context().problems()
        );
        let mut references = References::default();
        result.ast().visit_references(&mut references)?;
        assert!(references.types.iter().any(|reference| {
            reference.is_array() == Some(true)
                && reference.effective_name(result.context())
                    == Some(&FullName::with_schema("app", "status"))
        }));
        assert!(references.types.iter().any(|reference| {
            reference.effective_name(result.context())
                == Some(&FullName::with_schema("pg_catalog", "int4"))
        }));
        assert_eq!(
            references.routines[0].routine_name(),
            &FullName::with_schema("app", "compare")
        );
        assert_eq!(references.operators.len(), 2);
        assert_eq!(
            references.operators[0].name().full_name(),
            Some(FullName::with_schema("app", "==="))
        );
        assert!(references.operators[0].operands().left().is_some());
        assert_eq!(
            references.operators[1].name().full_name(),
            Some(FullName::with_schema("app", "!!"))
        );
        assert!(references.operators[1].operands().left().is_none());
        assert_eq!(references.namespaces, [FullName::from_local_name("app")]);
        assert_eq!(references.roles, [FullName::from_local_name("Alias Role")]);
        let dictionary = result
            .context()
            .as_catalog()
            .text_search_dictionary(&FullName::with_schema("app", "dictionary"))
            .unwrap();
        assert_eq!(references.dictionaries, [dictionary.id()]);
        Ok(())
    }

    #[test]
    fn does_not_visit_ambiguous_name_only_overloads() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE FUNCTION compare(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE FUNCTION compare(text, text) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = compare)",
            "CREATE OPERATOR === (LEFTARG = text, RIGHTARG = text, FUNCTION = compare)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let result = apply_ownership_sql(
            context,
            "SELECT 'compare'::regproc, '==='::regoper, '===(integer,integer)'::regoperator",
        )?;
        let mut references = References::default();
        result.ast().visit_references(&mut references)?;
        assert!(references.routines.is_empty());
        assert_eq!(references.operators.len(), 1);
        Ok(())
    }

    #[test]
    fn visits_only_the_exact_operator_signature() -> testresult::TestResult {
        let mut context = catalog();
        for sql in [
            "CREATE TABLE alias_args (value smallint)",
            "CREATE FUNCTION compare(integer, integer) RETURNS boolean LANGUAGE sql AS 'SELECT true'",
            "CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = compare)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let expression = apply_ownership_sql(
            context,
            "SELECT value OPERATOR(public.===) 1 FROM alias_args",
        )?;
        let mut references = References::default();
        expression.ast().visit_references(&mut references)?;
        assert_eq!(
            references.operators.len(),
            1,
            "ordinary lookup can coerce smallint"
        );

        let context = expression.into_context();
        for (literal, expected) in [("===(smallint,integer)", 0), ("===(integer,integer)", 1)] {
            let binding = OidAliasBinding::resolve(
                &context,
                &TypeReference::from_master_type_name("regoperator"),
                &SemScalarExpr::Const(ScalarConstExpr::string(literal)),
            )?;
            if expected == 0 {
                assert_eq!(binding, OidAliasBinding::Unresolved);
            }
            let mut references = References::default();
            binding.visit(&mut references)?;
            assert_eq!(references.operators.len(), expected);
        }
        Ok(())
    }

    #[test]
    fn visits_the_resolved_collation_identity() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        let requested = FullName::from_local_name("C");
        let resolved = FullName::with_schema("pg_catalog", "C");
        context.set_collation_lookup(&requested, &CatalogNameLookup::found(&requested, &resolved));
        let binding = OidAliasBinding::resolve(
            &context,
            &TypeReference::from_master_type_name("regcollation"),
            &SemScalarExpr::Const(ScalarConstExpr::string(r#""C""#)),
        )?;
        let mut references = References::default();
        binding.visit(&mut references)?;
        assert_eq!(references.collations, [resolved]);
        Ok(())
    }

    #[test]
    fn visits_databases_from_selected_metadata() -> testresult::TestResult {
        let metadata = ::serde_json::from_value(::serde_json::json!({
            "engine": "postgres", "dialect": "postgres", "version": "19beta1",
            "database-name": "Local DB", "related-database-names": ["related"]
        }))?;
        let context = TestParseContext::default().with_metadata(&metadata);
        let target = TypeReference::from_master_type_name("regdatabase");
        let mut references = References::default();
        for literal in [r#""Local DB""#, "related", "missing"] {
            OidAliasBinding::resolve(
                &context,
                &target,
                &SemScalarExpr::Const(ScalarConstExpr::string(literal)),
            )?
            .visit(&mut references)?;
        }
        assert_eq!(
            references.databases,
            [
                FullName::from_local_name("Local DB"),
                FullName::from_local_name("related"),
            ]
        );
        Ok(())
    }

    #[derive(Default)]
    struct References {
        tables: Vec<TableId>,
        types: Vec<TypeReference>,
        operators: Vec<OperatorIdentity>,
        namespaces: Vec<FullName>,
        roles: Vec<FullName>,
        databases: Vec<FullName>,
        dictionaries: Vec<TextSearchDictionaryId>,
        collations: Vec<FullName>,
        routines: Vec<OwnershipIdentity>,
        composites: Vec<TypeId>,
        indexes: Vec<IndexId>,
        sequences: Vec<SequenceId>,
    }

    impl SemanticVisitor for References {
        fn schema_collation(&mut self, name: &FullName, _id: Option<CollationId>) {
            self.collations.push(name.clone());
        }

        fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
            self.types.push(reference.clone());
            Ok(())
        }

        fn operator_overload(&mut self, identity: &OperatorIdentity) {
            self.operators.push(identity.clone());
        }

        fn schema_namespace(&mut self, name: &FullName) -> Result<(), AnalysisError> {
            self.namespaces.push(name.clone());
            Ok(())
        }

        fn catalog_role(&mut self, name: &FullName) -> Result<(), AnalysisError> {
            self.roles.push(name.clone());
            Ok(())
        }

        fn catalog_database(&mut self, name: &FullName) -> Result<(), AnalysisError> {
            self.databases.push(name.clone());
            Ok(())
        }

        fn schema_text_search_dictionary(
            &mut self,
            id: TextSearchDictionaryId,
        ) -> Result<(), AnalysisError> {
            self.dictionaries.push(id);
            Ok(())
        }

        fn schema_table(&mut self, id: TableId) -> Result<(), AnalysisError> {
            self.tables.push(id);
            Ok(())
        }

        fn schema_composite_relation(&mut self, id: TypeId) -> Result<(), AnalysisError> {
            self.composites.push(id);
            Ok(())
        }

        fn schema_index(&mut self, id: IndexId) -> Result<(), AnalysisError> {
            self.indexes.push(id);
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
