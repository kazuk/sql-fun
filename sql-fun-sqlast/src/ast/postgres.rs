mod ddl;
mod query;

use crate::{
    StringSpan,
    ast::{
        Access, AlterCommand, AlterEnum, AlterFunction, AlterOwner, AlterProcedure, AlterRelation,
        AlterRelationKind, AlterSequence, AlterTypeSettings, BooleanExpr, BooleanOperator, Call,
        CallKind, Case, CaseArm, Cast, CastTarget, Change as EventTriggerChange, Collate, Comment,
        CompositeType, CreateOperator, CreateRule, CreateTrigger, CreateType, CurrentOf,
        DefaultPrivileges, Delete, DomainConstraintTarget, DropBehavior, DropCollation,
        DropConversion, DropExtension, DropForeignDataWrapper, DropFunction, DropIndex,
        DropMaterializedView, DropProcedure, DropRule, DropSchema, DropSequence, DropTable,
        DropTrigger, DropType, DropView, EnumType, EventTrigger, Expr, Extension,
        ExtensionMembership, ForeignDataWrapper, ForeignServer, ForeignTable, Indirection, Insert,
        Literal, Merge, Name, NamedArgument, Notify, NullTest, ObjectArgument, ObjectKind,
        ObjectPrivileges, ObjectTarget, OperatorExpr, OperatorKind, Order, Parameter,
        ProcedureChange, Query, RenameSchema, Role, RoleMembership, Sequence, Slice, SqlValue,
        StatementNode, Subquery, SubqueryKind, SyntaxOption, Table, TableConstraint,
        TablespaceStatement, TransformTarget, TruthTest, TryCollectFromWithTokens,
        TryFromWithTokens, TryFromWithTokensOpt, TypeName, Update, UserMapping, VariableSet,
        VariableSetKind as AstVariableSetKind, View, ViewCheckOption, Window,
        create_aggregate::CreateAggregate,
        create_cast::CreateCast,
        create_language::CreateLanguage,
        create_operator::{AlterOperator, DropOperator},
        create_operator_class::CreateOperatorClass,
        create_transform::CreateTransform,
        ddl::{Domain, Function, FunctionOption, Index as DdlIndex, Schema, TableAs},
        do_statement::DoStatement,
        document::DocumentExpr,
        drop_cast::DropCast,
        mapping::Mapping,
        operator_family::{AlterOperatorFamily, CreateOperatorFamily, DropAccessMethodObject},
        option_declaration::OptionDeclaration,
    },
    create_access_method::CreateAccessMethod,
    error::AnalysisError,
    stack::with_stack,
    syn::{
        self, FunctionParameterMode as SynFunctionParameterMode, ListOpt, Opt, ScanToken,
        String as SynString,
    },
};

use ::sql_fun_core::IVec;

pub(crate) fn required<T>(value: Option<T>, field: &str) -> Result<T, AnalysisError> {
    match value {
        Some(value) => Ok(value),
        None => AnalysisError::raise_unexpected_none(field),
    }
}

#[cfg(test)]
mod test_required {
    #[test]
    fn preserves_value_and_reports_missing_field() {
        assert_eq!(super::required(Some(42), "answer").unwrap(), 42);
        assert!(
            super::required::<i32>(None, "answer")
                .unwrap_err()
                .to_string()
                .contains("answer")
        );
    }
}

fn nonempty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

impl TryFrom<syn::NodeListOpt> for Name {
    type Error = AnalysisError;

    fn try_from(nodes: syn::NodeListOpt) -> Result<Self, Self::Error> {
        Self::try_from_node_parts(&nodes.as_inner().unwrap_or_default())
    }
}

impl Name {
    pub(super) fn try_from_node_parts(nodes: &[syn::Node]) -> Result<Self, AnalysisError> {
        let mut parts = Vec::new();
        for node in nodes {
            parts.push(required(node.as_string().get_sval(), "name component")?);
        }
        Ok(Self::from_parts(&parts))
    }
}

#[cfg(test)]
mod tests {
    use crate::{ast::Name, names::FullName, test_helpers::build_string_node_list_opt};

    #[test]
    fn test_try_from_nodelistopt_two_elements() {
        let nlo = build_string_node_list_opt(&["schema", "name"]);
        let qt = FullName::from_ast_name(&Name::try_from(nlo).unwrap()).unwrap();
        assert!(qt.catalog().is_none());
        assert_eq!(qt.schema().unwrap().as_str(), "schema");
        assert_eq!(qt.name().as_str(), "name");
    }

    #[test]
    fn test_try_from_nodelistopt_three_elements() {
        let nlo = build_string_node_list_opt(&["cat", "sch", "nm"]);
        let qt = FullName::from_ast_name(&Name::try_from(nlo).unwrap()).unwrap();
        assert_eq!(qt.catalog().unwrap().as_str(), "cat");
        assert_eq!(qt.schema().unwrap().as_str(), "sch");
        assert_eq!(qt.name().as_str(), "nm");
    }
}

#[cfg(test)]
mod test_name_from_nodes {
    use crate::{
        ast::Name,
        syn::{Node, NodeListOpt},
        test_helpers::SynBuilder,
    };

    #[test]
    fn rejects_non_string_name_components() {
        let nodes = SynBuilder::new().as_node_list(&[Node::none()]);
        assert!(Name::try_from(NodeListOpt::from(&nodes)).is_err());
    }

    #[test]
    fn absent_list_is_an_empty_name() {
        assert!(Name::try_from(NodeListOpt::none()).unwrap().0.is_empty());
    }
}

impl TryFrom<&syn::RangeVar> for Name {
    type Error = AnalysisError;

    fn try_from(value: &syn::RangeVar) -> Result<Self, Self::Error> {
        let catalog = nonempty(value.get_catalogname());
        let schema = nonempty(value.get_schemaname());
        if catalog.is_some() && schema.is_none() {
            return Err(AnalysisError::unexpected_input_error(
                "a catalog requires a schema",
            ));
        }
        let mut parts = Vec::new();
        if let Some(catalog) = catalog {
            parts.push(catalog);
        }
        if let Some(schema) = schema {
            parts.push(schema);
        }
        parts.push(value.get_relname());
        Ok(Self::from_parts(&parts))
    }
}

#[cfg(test)]
mod range_var_tests {
    use crate::{ast::Name, syn::RangeVar};

    #[test]
    fn rejects_catalog_without_schema() {
        let relation = ::pg_query::protobuf::RangeVar {
            catalogname: "db".to_owned(),
            relname: "items".to_owned(),
            ..Default::default()
        };
        let relation = RangeVar::from(relation);
        assert!(Name::try_from(&relation).is_err());
    }
}

#[cfg(test)]
mod sql_name_conversion_tests {
    use crate::{
        ast::{Dialect, Name},
        names::FullName,
        test_helpers::SynBuilder,
    };
    #[cfg(feature = "sqlite")]
    use crate::{syn::sqlite::Stmt, test_helpers::SqliteSynBuilder};

    #[rstest::rstest]
    #[case::dot(FullName::with_schema("a.b", "c"))]
    #[case::quote(FullName::with_schema("a", "b\"c"))]
    #[case::catalog(FullName::with_catalog("my.db", "a.b", "c.d"))]
    #[case::case(FullName::from_local_name("Mixed"))]
    #[case::keyword(FullName::from_local_name("select"))]
    #[case::unicode(FullName::from_local_name("éclair"))]
    fn postgres_sql_parser_recovers_logical_names(
        #[case] name: FullName,
    ) -> testresult::TestResult {
        use crate::syn::ListOpt;
        let spelling = name.to_sql(Dialect::postgres())?;
        let node = SynBuilder::new().parse(&format!("SELECT * FROM {spelling}"));
        let relation = node
            .as_select_stmt()
            .get_from_clause()
            .map(|node| node.as_range_var())
            .expect("FROM");
        assert_eq!(
            FullName::from_ast_name(&Name::try_from(&relation[0])?)?,
            name
        );
        Ok(())
    }

    #[test]
    fn postgres_case_folding_belongs_to_sql_parsing() -> testresult::TestResult {
        use crate::syn::ListOpt;
        let node = SynBuilder::new().parse("SELECT * FROM Mixed");
        let relations = node
            .as_select_stmt()
            .get_from_clause()
            .map(|node| node.as_range_var())
            .expect("FROM");
        assert_eq!(
            FullName::from_ast_name(&Name::try_from(&relations[0])?)?,
            FullName::from_local_name("mixed")
        );
        assert_eq!(
            "Mixed".parse::<FullName>()?,
            FullName::from_local_name("Mixed")
        );
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::empty("")]
    #[case::dot("a.b")]
    #[case::quote("a\"b")]
    #[case::case("Mixed")]
    #[case::keyword("select")]
    fn sqlite_parser_preserves_quoted_names(#[case] component: &str) -> testresult::TestResult {
        let name = FullName::with_schema("main", component);
        let sql = format!(
            "CREATE TABLE {} (id INTEGER)",
            name.to_sql(Dialect::sqlite())?
        );
        let statement = SqliteSynBuilder.parse_as_stmt(&sql);
        let Stmt::CreateTable(table) = statement else {
            panic!("CREATE TABLE")
        };
        assert_eq!(
            FullName::from_ast_name(&Name::from(table.table_name()))?,
            name
        );
        Ok(())
    }
}

impl ObjectTarget {
    fn drop_routine_targets(
        value: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Vec<Self>, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        objects
            .iter()
            .map(|object| Self::try_from_drop_routine_target(object, tokens))
            .collect()
    }

    fn try_from_drop_routine_target(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let signature = required(
            object.as_object_with_args().as_inner(),
            "drop routine target",
        )?;
        Self::try_from_object_with_args(&signature, tokens)
    }

    pub(super) fn try_from_object_with_args(
        object: &syn::ObjectWithArgs,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let name = Name::try_from(object.get_objname())?.0;
        let argument_types = if object.get_args_unspecified() {
            None
        } else {
            let function_arguments = object.get_objfuncargs().as_inner().unwrap_or_default();
            let mut types = Vec::new();
            if function_arguments.is_empty() {
                for argument in object.get_objargs().as_inner().unwrap_or_default() {
                    types.push(ObjectArgument::try_from_node(&argument, tokens)?);
                }
            } else {
                for argument in function_arguments {
                    let argument = required(
                        argument.as_function_parameter().as_inner(),
                        "object_with_args.objfuncargs.function_parameter",
                    )?;
                    types.push(ObjectArgument::try_from_function_parameter(
                        &argument, tokens,
                    )?);
                }
            }
            Some(types)
        };
        Ok(Self::new(&name, argument_types.as_deref()))
    }

    pub(super) fn try_from_node(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        if let Some(object) = object.as_object_with_args().as_inner() {
            Self::try_from_object_with_args(&object, tokens)
        } else if let Some(items) = object.as_list().get_items().map(|items| items.as_string()) {
            let name: Vec<_> = items.iter().map(SynString::get_sval).collect();
            Ok(Self::new(&name, None))
        } else if let Some(item) = object.as_string().get_sval() {
            Ok(Self::new(std::slice::from_ref(&item), None))
        } else if let Some(item) = object.as_integer().get_ival() {
            let name = item.to_string();
            Ok(Self::new(std::slice::from_ref(&name), None))
        } else if let Some(value) = object.as_a_const().as_inner() {
            let Literal::Integer(value) = Literal::from(&value) else {
                return AnalysisError::raise_unexpected_input("numeric database object target");
            };
            let name = value.to_string();
            Ok(Self::new(std::slice::from_ref(&name), None))
        } else if let Some(type_name) = object.as_type_name().as_inner() {
            let type_name = TypeName::try_from_with_tokens(&type_name, tokens)?;
            Ok(Self::with_type_name(&type_name))
        } else {
            AnalysisError::raise_unexpected_input("database object target")
        }
    }
}

#[cfg(test)]
mod test_object_target {
    use crate::{ast::ObjectTarget, syn::Opt, test_helpers::postgres_node};
    use ::sql_fun_core::IVec;

    #[rstest::rstest]
    #[case::unspecified("COMMENT ON FUNCTION app.f IS 'function'", None)]
    #[case::no_arguments("COMMENT ON FUNCTION app.f() IS 'function'", Some(0))]
    #[case::typed_arguments("COMMENT ON FUNCTION app.f(integer, text) IS 'function'", Some(2))]
    fn distinguishes_unspecified_and_explicit_signatures(
        #[case] sql: &str,
        #[case] argument_count: Option<usize>,
    ) {
        let node = postgres_node(sql)
            .as_comment_stmt()
            .get_object()
            .as_inner()
            .unwrap();
        let target = ObjectTarget::try_from_node(&node, &IVec::default()).unwrap();
        assert_eq!(target.name, ["app", "f"]);
        assert_eq!(target.argument_types.as_ref().map(Vec::len), argument_count);
    }
}

impl ObjectTarget {
    pub(super) fn try_from_cast_node(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let cast = CastTarget::try_from_node(object, tokens)?;
        Ok(Self::with_cast(&cast))
    }
}

impl ObjectTarget {
    fn try_from_domain_constraint_node(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let target = DomainConstraintTarget::try_from_node(object, tokens)?;
        Ok(Self::with_domain_constraint(&target))
    }
}

impl ObjectTarget {
    pub(super) fn try_from_transform_node(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let target = TransformTarget::try_from_node(object, tokens)?;
        Ok(Self::with_transform(&target))
    }
}

impl ObjectTarget {
    fn new(name: &[String], argument_types: Option<&[ObjectArgument]>) -> Self {
        Self {
            name: name.to_vec(),
            argument_types: argument_types.map(<[ObjectArgument]>::to_vec),
            cast: None,
            type_name: None,
            domain_constraint: None,
            transform: None,
        }
    }
}

impl ObjectTarget {
    fn with_type_name(type_name: &TypeName) -> Self {
        Self {
            name: type_name.name.0.clone(),
            argument_types: None,
            cast: None,
            type_name: Some(type_name.clone()),
            domain_constraint: None,
            transform: None,
        }
    }
}

impl ObjectTarget {
    fn with_cast(cast: &CastTarget) -> Self {
        Self {
            name: Vec::new(),
            argument_types: None,
            cast: Some(cast.clone()),
            type_name: None,
            domain_constraint: None,
            transform: None,
        }
    }
}

impl ObjectTarget {
    fn with_domain_constraint(domain_constraint: &DomainConstraintTarget) -> Self {
        Self {
            name: Vec::new(),
            argument_types: None,
            cast: None,
            type_name: None,
            domain_constraint: Some(domain_constraint.clone()),
            transform: None,
        }
    }
}

impl ObjectTarget {
    fn with_transform(transform: &TransformTarget) -> Self {
        Self {
            name: Vec::new(),
            argument_types: None,
            cast: None,
            type_name: None,
            domain_constraint: None,
            transform: Some(transform.clone()),
        }
    }
}

impl ObjectArgument {
    pub(super) fn try_from_node(
        argument: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let type_name = if argument.as_inner().is_none() {
            None
        } else if let Some(type_name) = argument.as_type_name().as_inner() {
            Some(TypeName::try_from_with_tokens(&type_name, tokens)?)
        } else if argument
            .as_string()
            .get_sval()
            .is_some_and(|value| value.eq_ignore_ascii_case("none"))
        {
            None
        } else {
            return AnalysisError::raise_unexpected_input("object_with_args.objargs.type_name");
        };
        Ok(Self::new(None, None, type_name.as_ref()))
    }
}

#[cfg(test)]
mod test_object_argument {
    use crate::{
        ast::ObjectArgument,
        syn::{Node, NodeInner},
        test_helpers::SynBuilder,
    };
    use ::sql_fun_core::IVec;

    #[rstest::rstest]
    #[case::absent(None)]
    #[case::none(Some("none"))]
    #[case::mixed_case(Some("NoNe"))]
    fn preserves_absent_argument_type(#[case] spelling: Option<&str>) {
        let builder = SynBuilder::new();
        let node = spelling.map_or_else(Node::none, |text| {
            builder.as_string_node(builder.string(text))
        });
        let argument = ObjectArgument::try_from_node(&node, &IVec::default()).unwrap();
        assert!(argument.type_name.is_none());
        assert!(argument.name.is_none());
        assert!(argument.mode.is_none());
    }

    #[test]
    fn retains_qualified_type() {
        let node = Node::from(NodeInner::from(
            SynBuilder::new().type_name(&["app", "amount"]),
        ));
        let argument = ObjectArgument::try_from_node(&node, &IVec::default()).unwrap();
        assert_eq!(argument.type_name.unwrap().name.0, ["app", "amount"]);
    }

    #[test]
    #[should_panic(expected = "unexpected input object_with_args.objargs.type_name")]
    fn rejects_non_type_argument() {
        let builder = SynBuilder::new();
        let node = builder.as_string_node(builder.string("integer"));
        assert!(ObjectArgument::try_from_node(&node, &IVec::default()).is_err());
    }
}

impl ObjectArgument {
    fn try_from_function_parameter(
        argument: &syn::FunctionParameter,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let type_name = required(
            argument.get_arg_type().as_inner(),
            "object_with_args.objfuncargs.arg_type",
        )?;
        let mode = match argument.get_mode().as_inner() {
            Some(SynFunctionParameterMode::FuncParamIn) => Some("IN"),
            Some(SynFunctionParameterMode::FuncParamOut) => Some("OUT"),
            Some(SynFunctionParameterMode::FuncParamInout) => Some("INOUT"),
            Some(SynFunctionParameterMode::FuncParamVariadic) => Some("VARIADIC"),
            _ => None,
        }
        .map(str::to_owned);
        let name = argument.get_name();
        let type_name = TypeName::try_from_with_tokens(&type_name, tokens)?;
        Ok(Self::new(
            mode.as_deref(),
            if name.is_empty() {
                None
            } else {
                Some(name.as_str())
            },
            Some(&type_name),
        ))
    }
}

#[cfg(test)]
mod test_object_function_parameter {
    use crate::{
        ast::ObjectArgument,
        syn::{FunctionParameterMode, TypeNameOpt},
        test_helpers::SynBuilder,
    };
    use ::sql_fun_core::IVec;

    #[rstest::rstest]
    #[case::input(FunctionParameterMode::FuncParamIn, "IN")]
    #[case::output(FunctionParameterMode::FuncParamOut, "OUT")]
    #[case::inout(FunctionParameterMode::FuncParamInout, "INOUT")]
    #[case::variadic(FunctionParameterMode::FuncParamVariadic, "VARIADIC")]
    fn retains_mode_name_and_type(#[case] mode: FunctionParameterMode, #[case] expected: &str) {
        let builder = SynBuilder::new();
        let parameter = builder.function_parameter(
            "value",
            TypeNameOpt::from(builder.type_name(&["int4"])),
            mode,
        );
        let argument =
            ObjectArgument::try_from_function_parameter(&parameter, &IVec::default()).unwrap();
        assert_eq!(argument.mode.as_deref(), Some(expected));
        assert_eq!(argument.name.as_deref(), Some("value"));
        assert_eq!(argument.type_name.unwrap().name.0, ["int4"]);
    }

    #[test]
    fn rejects_missing_parameter_type() {
        let parameter = SynBuilder::new().function_parameter(
            "",
            TypeNameOpt::none(),
            FunctionParameterMode::FuncParamIn,
        );
        assert!(ObjectArgument::try_from_function_parameter(&parameter, &IVec::default()).is_err());
    }
}

impl ObjectArgument {
    fn new(mode: Option<&str>, name: Option<&str>, type_name: Option<&TypeName>) -> Self {
        Self {
            mode: mode.map(str::to_owned),
            name: name.map(str::to_owned),
            type_name: type_name.cloned(),
        }
    }
}

impl CastTarget {
    pub(super) fn try_from_node(
        object: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let Some(items) = object.as_list().get_items().as_inner() else {
            return AnalysisError::raise_unexpected_input("COMMENT ON CAST target");
        };
        if items.len() != 2 {
            return AnalysisError::raise_unexpected_input(
                "COMMENT ON CAST source and target types",
            );
        }
        let source = required(
            items[0].as_type_name().as_inner(),
            "comment_stmt.object.cast.source",
        )?;
        let target = required(
            items[1].as_type_name().as_inner(),
            "comment_stmt.object.cast.target",
        )?;
        let source = TypeName::try_from_with_tokens(&source, tokens)?;
        let target = TypeName::try_from_with_tokens(&target, tokens)?;
        Ok(Self::new(&source, &target))
    }
}

#[cfg(test)]
mod test_cast_target {
    use crate::{ast::CastTarget, syn::Node, test_helpers::SynBuilder};
    use ::sql_fun_core::IVec;

    #[test]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_non_list_target() {
        assert!(CastTarget::try_from_node(&Node::none(), &IVec::default()).is_err());
    }

    #[rstest::rstest]
    #[case::empty(0)]
    #[case::one(1)]
    #[case::three(3)]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_wrong_target_arity(#[case] count: usize) {
        let node = SynBuilder::new().build_list_node(vec![Node::none(); count]);
        assert!(CastTarget::try_from_node(&node, &IVec::default()).is_err());
    }

    #[test]
    fn rejects_missing_first_component() {
        let node = SynBuilder::new().build_list_node(vec![Node::none(), Node::none()]);
        let error = CastTarget::try_from_node(&node, &IVec::default()).unwrap_err();
        assert!(error.to_string().contains("comment_stmt.object"));
    }
}

impl CastTarget {
    fn new(source: &TypeName, target: &TypeName) -> Self {
        Self {
            source: source.clone(),
            target: target.clone(),
        }
    }
}

impl DomainConstraintTarget {
    fn try_from_node(object: &syn::Node, tokens: &IVec<ScanToken>) -> Result<Self, AnalysisError> {
        let Some(items) = object.as_list().get_items().as_inner() else {
            return AnalysisError::raise_unexpected_input("COMMENT ON DOMAIN CONSTRAINT target");
        };
        if items.len() != 2 {
            return AnalysisError::raise_unexpected_input("COMMENT ON DOMAIN CONSTRAINT target");
        }
        let domain = required(
            items[0].as_type_name().as_inner(),
            "comment_stmt.object.domain_constraint.domain",
        )?;
        let constraint = required(
            items[1].as_string().get_sval(),
            "comment_stmt.object.domain_constraint.constraint",
        )?;
        let domain = TypeName::try_from_with_tokens(&domain, tokens)?;
        Ok(Self::new(&domain, &constraint))
    }
}

#[cfg(test)]
mod test_domain_constraint_target {
    use crate::{ast::DomainConstraintTarget, syn::Node, test_helpers::SynBuilder};
    use ::sql_fun_core::IVec;

    #[test]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_non_list_target() {
        assert!(DomainConstraintTarget::try_from_node(&Node::none(), &IVec::default()).is_err());
    }

    #[rstest::rstest]
    #[case::empty(0)]
    #[case::one(1)]
    #[case::three(3)]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_wrong_target_arity(#[case] count: usize) {
        let node = SynBuilder::new().build_list_node(vec![Node::none(); count]);
        assert!(DomainConstraintTarget::try_from_node(&node, &IVec::default()).is_err());
    }

    #[test]
    fn rejects_missing_first_component() {
        let node = SynBuilder::new().build_list_node(vec![Node::none(), Node::none()]);
        let error = DomainConstraintTarget::try_from_node(&node, &IVec::default()).unwrap_err();
        assert!(error.to_string().contains("comment_stmt.object"));
    }
}

impl DomainConstraintTarget {
    fn new(domain: &TypeName, constraint: &str) -> Self {
        Self {
            domain: domain.clone(),
            constraint: constraint.to_owned(),
        }
    }
}

impl TransformTarget {
    fn try_from_node(object: &syn::Node, tokens: &IVec<ScanToken>) -> Result<Self, AnalysisError> {
        let Some(items) = object.as_list().get_items().as_inner() else {
            return AnalysisError::raise_unexpected_input("COMMENT ON TRANSFORM target");
        };
        if items.len() != 2 {
            return AnalysisError::raise_unexpected_input("COMMENT ON TRANSFORM target");
        }
        let type_name = required(
            items[0].as_type_name().as_inner(),
            "comment_stmt.object.transform.type_name",
        )?;
        let language = required(
            items[1].as_string().get_sval(),
            "comment_stmt.object.transform.language",
        )?;
        let type_name = TypeName::try_from_with_tokens(&type_name, tokens)?;
        Ok(Self::new(&type_name, &language))
    }
}

#[cfg(test)]
mod test_transform_target {
    use crate::{ast::TransformTarget, syn::Node, test_helpers::SynBuilder};
    use ::sql_fun_core::IVec;

    #[test]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_non_list_target() {
        assert!(TransformTarget::try_from_node(&Node::none(), &IVec::default()).is_err());
    }

    #[rstest::rstest]
    #[case::empty(0)]
    #[case::one(1)]
    #[case::three(3)]
    #[should_panic(expected = "unexpected input COMMENT ON")]
    fn rejects_wrong_target_arity(#[case] count: usize) {
        let node = SynBuilder::new().build_list_node(vec![Node::none(); count]);
        assert!(TransformTarget::try_from_node(&node, &IVec::default()).is_err());
    }

    #[test]
    fn rejects_missing_first_component() {
        let node = SynBuilder::new().build_list_node(vec![Node::none(), Node::none()]);
        let error = TransformTarget::try_from_node(&node, &IVec::default()).unwrap_err();
        assert!(error.to_string().contains("comment_stmt.object"));
    }
}

impl TransformTarget {
    fn new(type_name: &TypeName, language: &str) -> Self {
        Self {
            type_name: type_name.clone(),
            language: language.to_owned(),
        }
    }
}

impl TryFromWithTokens<&syn::Node> for StatementNode {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        match value.kind() {
            syn::NodeKind::GrantStmt => {
                let grant = statement_payload(value.as_grant_stmt())?;
                let privileges = ObjectPrivileges::try_from_with_tokens(&grant, tokens)?;
                Ok(Self::object_privileges(privileges))
            }
            syn::NodeKind::GrantRoleStmt => {
                let grant = statement_payload(value.as_grant_role_stmt())?;
                Ok(Self::role_membership(RoleMembership::try_from_with_tokens(
                    &grant, tokens,
                )?))
            }
            syn::NodeKind::AlterDefaultPrivilegesStmt => {
                let value = statement_payload(value.as_alter_default_privileges_stmt())?;
                let value = DefaultPrivileges::try_from_with_tokens(&value, tokens)?;
                Ok(Self::default_privileges(value))
            }
            syn::NodeKind::CreateFdwStmt => {
                let value = statement_payload(value.as_create_fdw_stmt())?;
                let wrapper = ForeignDataWrapper::try_from(&value)?;
                Ok(Self::foreign_data_wrapper(wrapper))
            }
            syn::NodeKind::CreateUserMappingStmt => {
                let stmt = statement_payload(value.as_create_user_mapping_stmt())?;
                Ok(Self::user_mapping(UserMapping::try_from(&stmt)?))
            }
            syn::NodeKind::DropUserMappingStmt => {
                let stmt = statement_payload(value.as_drop_user_mapping_stmt())?;
                Ok(Self::user_mapping(UserMapping::try_from(&stmt)?))
            }
            syn::NodeKind::CreateForeignServerStmt => {
                let value = statement_payload(value.as_create_foreign_server_stmt())?;
                Ok(Self::foreign_server(ForeignServer::try_from_with_tokens(
                    &value, tokens,
                )?))
            }
            syn::NodeKind::CreateForeignTableStmt => {
                let value = statement_payload(value.as_create_foreign_table_stmt())?;
                let value = ForeignTable::try_from_with_tokens(&value, tokens)?;
                Ok(Self::foreign_table(value))
            }
            syn::NodeKind::CallStmt => {
                let call = statement_payload(value.as_call_stmt().get_funccall())?;
                Ok(Self::Call(Box::new(Call::try_from_with_tokens(
                    &call, tokens,
                )?)))
            }
            syn::NodeKind::DoStmt => {
                let statement = statement_payload(value.as_do_stmt())?;
                let statement = DoStatement::try_from_with_tokens(&statement, tokens)?;
                Ok(Self::do_statement(statement))
            }
            syn::NodeKind::NotifyStmt => {
                let notify = statement_payload(value.as_notify_stmt())?;
                let notify = Notify::try_from(&notify)?;
                Ok(Self::notify(notify))
            }
            syn::NodeKind::SelectStmt => {
                let query = statement_payload(value.as_select_stmt())?;
                Ok(Self::query(Query::try_from_with_tokens(&query, tokens)?))
            }
            syn::NodeKind::InsertStmt => {
                let insert = statement_payload(value.as_insert_stmt())?;
                Ok(Self::insert(Insert::try_from_with_tokens(&insert, tokens)?))
            }
            syn::NodeKind::UpdateStmt => {
                let update = statement_payload(value.as_update_stmt())?;
                Ok(Self::update(Update::try_from_with_tokens(&update, tokens)?))
            }
            syn::NodeKind::DeleteStmt => {
                let delete = statement_payload(value.as_delete_stmt())?;
                Ok(Self::delete(Delete::try_from_with_tokens(&delete, tokens)?))
            }
            syn::NodeKind::MergeStmt => {
                let merge = statement_payload(value.as_merge_stmt())?;
                Ok(Self::merge(Merge::try_from_with_tokens(&merge, tokens)?))
            }
            syn::NodeKind::AlterEventTrigStmt => {
                let alter = statement_payload(value.as_alter_event_trig_stmt())?;
                Ok(Self::alter_event_trigger(EventTriggerChange::try_from(
                    &alter,
                )?))
            }
            syn::NodeKind::CreateEventTrigStmt => {
                let trigger = statement_payload(value.as_create_event_trig_stmt())?;
                Ok(Self::create_event_trigger(EventTrigger::try_from(
                    &trigger,
                )?))
            }
            syn::NodeKind::CreateTrigStmt => {
                let trigger = statement_payload(value.as_create_trig_stmt())?;
                Ok(Self::create_trigger(CreateTrigger::try_from_with_tokens(
                    &trigger, tokens,
                )?))
            }
            syn::NodeKind::RuleStmt => {
                let rule = statement_payload(value.as_rule_stmt())?;
                Ok(Self::create_rule(CreateRule::try_from_with_tokens(
                    &rule, tokens,
                )?))
            }
            syn::NodeKind::ViewStmt => {
                let view = statement_payload(value.as_view_stmt())?;
                Ok(Self::view(View::try_from_with_tokens(&view, tokens)?))
            }
            syn::NodeKind::AlterExtensionContentsStmt => {
                let membership = statement_payload(value.as_alter_extension_contents_stmt())?;
                Ok(Self::extension_membership(
                    ExtensionMembership::try_from_with_tokens(&membership, tokens)?,
                ))
            }
            syn::NodeKind::CreateExtensionStmt => {
                let extension = statement_payload(value.as_create_extension_stmt())?;
                Ok(Self::extension(Extension::try_from_with_tokens(
                    &extension, tokens,
                )?))
            }
            syn::NodeKind::VariableSetStmt => {
                let variable_set = statement_payload(value.as_variable_set_stmt())?;
                Ok(Self::variable_set(VariableSet::try_from_with_tokens(
                    &variable_set,
                    tokens,
                )?))
            }
            syn::NodeKind::CreatePlangStmt => {
                let language = statement_payload(value.as_create_plang_stmt())?;
                Ok(Self::create_language(CreateLanguage::try_from(&language)?))
            }
            syn::NodeKind::CreateTransformStmt => {
                let transform = statement_payload(value.as_create_transform_stmt())?;
                Ok(Self::CreateTransform(Box::new(
                    CreateTransform::try_from_with_tokens(&transform, tokens)?,
                )))
            }
            syn::NodeKind::CreateCastStmt => {
                let cast = statement_payload(value.as_create_cast_stmt())?;
                Ok(Self::create_cast(CreateCast::try_from_with_tokens(
                    &cast, tokens,
                )?))
            }
            syn::NodeKind::CreateConversionStmt => {
                let conversion = statement_payload(value.as_create_conversion_stmt())?;
                Ok(Self::create_conversion((&conversion).try_into()?))
            }
            syn::NodeKind::CreateTableSpaceStmt => {
                let create = statement_payload(value.as_create_table_space_stmt())?;
                TablespaceStatement::from_create(&create, tokens).map(Self::tablespace)
            }
            syn::NodeKind::AlterTableSpaceOptionsStmt => {
                let alter = statement_payload(value.as_alter_table_space_options_stmt())?;
                TablespaceStatement::from_options(&alter, tokens).map(Self::tablespace)
            }
            syn::NodeKind::DropTableSpaceStmt => {
                let drop = statement_payload(value.as_drop_table_space_stmt())?;
                Ok(Self::tablespace(TablespaceStatement::from_drop(&drop)))
            }
            syn::NodeKind::CreateAmStmt => {
                let method = statement_payload(value.as_create_am_stmt())?;
                Ok(Self::create_access_method(
                    CreateAccessMethod::try_from_with_tokens(&method, tokens)?,
                ))
            }
            syn::NodeKind::CreateOpFamilyStmt => {
                let family = statement_payload(value.as_create_op_family_stmt())?;
                Ok(Self::create_operator_family(
                    CreateOperatorFamily::try_from(&family)?,
                ))
            }
            syn::NodeKind::AlterTsconfigurationStmt => {
                let stmt = statement_payload(value.as_alter_tsconfiguration_stmt())?;
                let mapping = Mapping::try_from(&stmt)?;
                Ok(Self::alter_text_search_configuration(mapping))
            }
            syn::NodeKind::AlterOperatorStmt => {
                let operator = statement_payload(value.as_alter_operator_stmt())?;
                let operator = AlterOperator::try_from_with_tokens(&operator, tokens)?;
                Ok(Self::alter_operator(operator))
            }
            syn::NodeKind::AlterOpFamilyStmt => {
                let family = statement_payload(value.as_alter_op_family_stmt())?;
                Ok(Self::alter_operator_family(
                    AlterOperatorFamily::try_from_with_tokens(&family, tokens)?,
                ))
            }
            syn::NodeKind::CreateOpClassStmt => {
                let class = statement_payload(value.as_create_op_class_stmt())?;
                let class = CreateOperatorClass::try_from_with_tokens(&class, tokens)?;
                Ok(Self::create_operator_class(class))
            }
            syn::NodeKind::AlterEnumStmt => {
                let alter = statement_payload(value.as_alter_enum_stmt())?;
                Ok(Self::alter_enum(AlterEnum::try_from_with_tokens(
                    &alter, tokens,
                )?))
            }
            syn::NodeKind::AlterTypeStmt => {
                let alter = statement_payload(value.as_alter_type_stmt())?;
                Ok(Self::alter_type_settings(
                    AlterTypeSettings::try_from_with_tokens(&alter, tokens)?,
                ))
            }
            syn::NodeKind::DefineStmt => {
                let define = statement_payload(value.as_define_stmt())?;
                Self::from_define_stmt(&define, tokens)
            }
            syn::NodeKind::CreateEnumStmt => {
                let enum_type = statement_payload(value.as_create_enum_stmt())?;
                Ok(Self::enum_type(EnumType::try_from(&enum_type)?))
            }
            syn::NodeKind::CreateSeqStmt => {
                let sequence = statement_payload(value.as_create_seq_stmt())?;
                Ok(Self::sequence(Sequence::try_from_with_tokens(
                    &sequence, tokens,
                )?))
            }
            syn::NodeKind::AlterFunctionStmt => Self::from_alter_routine(
                &statement_payload(value.as_alter_function_stmt())?,
                tokens,
            ),
            syn::NodeKind::DropStmt => {
                let drop = statement_payload(value.as_drop_stmt())?;
                Self::from_drop_stmt(&drop, tokens)
            }
            syn::NodeKind::AlterObjectDependsStmt => {
                let depends = statement_payload(value.as_alter_object_depends_stmt())?;
                if matches!(
                    depends.get_object_type().as_inner(),
                    Some(syn::ObjectType::ObjectMatview | syn::ObjectType::ObjectIndex)
                ) {
                    let relation =
                        required(depends.get_relation().as_inner(), "dependency relation")?;
                    let extension = required(depends.get_extname().get_sval(), "extension name")?;
                    Ok(Self::alter_relation(AlterRelation {
                        name: Name::try_from(&relation)?,
                        kind: if matches!(
                            depends.get_object_type().as_inner(),
                            Some(syn::ObjectType::ObjectIndex)
                        ) {
                            AlterRelationKind::Index
                        } else {
                            AlterRelationKind::MaterializedView
                        },
                        commands: vec![AlterCommand::ExtensionDependency(
                            extension,
                            depends.get_remove(),
                        )],
                        if_exists: false,
                        only: false,
                    }))
                } else {
                    AlterProcedure::try_from_with_tokens(&depends, tokens)
                        .map(Self::alter_procedure)
                }
            }
            syn::NodeKind::AlterObjectSchemaStmt => Self::from_set_schema_stmt(
                &statement_payload(value.as_alter_object_schema_stmt())?,
                tokens,
            ),
            syn::NodeKind::AlterSeqStmt => {
                let alter_sequence = statement_payload(value.as_alter_seq_stmt())?;
                Ok(Self::alter_sequence(AlterSequence::try_from_with_tokens(
                    &alter_sequence,
                    tokens,
                )?))
            }
            syn::NodeKind::CommentStmt => {
                let comment = statement_payload(value.as_comment_stmt())?;
                Ok(Self::comment(Comment::try_from_with_tokens(
                    &comment, tokens,
                )?))
            }
            syn::NodeKind::AlterOwnerStmt => {
                let alter_owner = statement_payload(value.as_alter_owner_stmt())?;
                Ok(Self::alter_owner(AlterOwner::try_from_with_tokens(
                    &alter_owner,
                    tokens,
                )?))
            }
            syn::NodeKind::CompositeTypeStmt => {
                let composite_type = statement_payload(value.as_composite_type_stmt())?;
                Ok(Self::composite_type(CompositeType::try_from_with_tokens(
                    &composite_type,
                    tokens,
                )?))
            }
            syn::NodeKind::CreateStmt => {
                let create_table = statement_payload(value.as_create_stmt())?;
                Ok(Self::table(Table::try_from_with_tokens(
                    &create_table,
                    tokens,
                )?))
            }
            syn::NodeKind::CreateFunctionStmt => {
                let create_function = statement_payload(value.as_create_function_stmt())?;
                Ok(Self::function(Function::try_from_with_tokens(
                    &create_function,
                    tokens,
                )?))
            }
            syn::NodeKind::CreateSchemaStmt => {
                let create_schema = statement_payload(value.as_create_schema_stmt())?;
                Ok(Self::schema(Schema::try_from_with_tokens(
                    &create_schema,
                    tokens,
                )?))
            }
            syn::NodeKind::CreateDomainStmt => {
                let create_domain = statement_payload(value.as_create_domain_stmt())?;
                Ok(Self::domain(Domain::try_from_with_tokens(
                    &create_domain,
                    tokens,
                )?))
            }
            syn::NodeKind::RenameStmt => {
                let rename = statement_payload(value.as_rename_stmt())?;
                Self::from_rename_stmt(&rename, tokens)
            }
            syn::NodeKind::AlterTableMoveAllStmt => {
                let move_all = statement_payload(value.as_alter_table_move_all_stmt())?;
                let kind = match move_all.get_objtype().as_inner() {
                    Some(syn::ObjectType::ObjectMatview) => AlterRelationKind::MaterializedView,
                    Some(syn::ObjectType::ObjectIndex) => AlterRelationKind::Index,
                    _ => return unexpected_statement(),
                };
                let mut roles = Vec::new();
                for node in move_all.get_roles().as_inner().unwrap_or_default() {
                    roles.push(Role::try_from(&required(
                        node.as_role_spec().as_inner(),
                        "tablespace owner",
                    )?)?);
                }
                Ok(Self::alter_relation(AlterRelation {
                    name: Name::local(&move_all.get_orig_tablespacename()),
                    kind,
                    commands: vec![AlterCommand::MoveAllTablespace(
                        roles,
                        move_all.get_new_tablespacename(),
                        move_all.get_nowait(),
                    )],
                    if_exists: false,
                    only: false,
                }))
            }
            syn::NodeKind::AlterTableStmt => {
                let alter_table = statement_payload(value.as_alter_table_stmt())?;
                Ok(Self::alter_relation(AlterRelation::try_from_with_tokens(
                    &alter_table,
                    tokens,
                )?))
            }
            syn::NodeKind::CreateTableAsStmt => {
                let create_table_as = statement_payload(value.as_create_table_as_stmt())?;
                Ok(Self::table_as(TableAs::try_from_with_tokens(
                    &create_table_as,
                    tokens,
                )?))
            }
            syn::NodeKind::IndexStmt => {
                let create_index = statement_payload(value.as_index_stmt())?;
                Ok(Self::index(DdlIndex::try_from_with_tokens(
                    &create_index,
                    tokens,
                )?))
            }
            _ => unexpected_statement(),
        }
    }
}

#[cfg(test)]
mod test_index_extension_dependency_dispatch {
    use crate::test_helpers::assert_postgres_structure;

    #[rstest::rstest]
    #[case(r#"ALTER INDEX "App"."Index" DEPENDS ON EXTENSION "Ext""#)]
    #[case(r#"ALTER INDEX "App"."Index" NO DEPENDS ON EXTENSION "Ext""#)]
    fn preserves_index_extension_forms(#[case] sql: &str) {
        assert_postgres_structure(sql);
    }
}

fn unexpected_statement<T>() -> Result<T, AnalysisError> {
    AnalysisError::raise_unexpected_input("top-level PostgreSQL statement")
}

fn statement_payload<T>(payload: impl syn::Opt<T>) -> Result<T, AnalysisError> {
    match payload.as_inner() {
        Some(value) => Ok(value),
        None => unexpected_statement(),
    }
}

impl StatementNode {
    fn from_define_stmt(
        define: &syn::DefineStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        match define.get_kind().as_inner() {
            Some(syn::ObjectType::ObjectAggregate) => {
                let aggregate = CreateAggregate::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_aggregate(aggregate))
            }
            Some(syn::ObjectType::ObjectOperator) => {
                let operator = CreateOperator::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_operator(operator))
            }
            Some(syn::ObjectType::ObjectCollation) => Ok(Self::create_collation(
                OptionDeclaration::try_from_with_tokens(define, tokens)?,
                define.get_if_not_exists(),
            )),
            Some(syn::ObjectType::ObjectTstemplate) => {
                let template = OptionDeclaration::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_text_search_template(template))
            }
            Some(syn::ObjectType::ObjectTsparser) => {
                let parser = OptionDeclaration::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_text_search_parser(parser))
            }
            Some(syn::ObjectType::ObjectTsconfiguration) => {
                let configuration = OptionDeclaration::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_text_search_configuration(configuration))
            }
            Some(syn::ObjectType::ObjectTsdictionary) => {
                let dictionary = OptionDeclaration::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_text_search_dictionary(dictionary))
            }
            Some(syn::ObjectType::ObjectType) => {
                let create_type = CreateType::try_from_with_tokens(define, tokens)?;
                Ok(Self::create_type(create_type))
            }
            _ => unexpected_statement(),
        }
    }

    fn from_drop_stmt(
        drop: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        match drop.get_remove_type().as_inner() {
            Some(syn::ObjectType::ObjectEventTrigger) => Ok(Self::drop_event_trigger(
                EventTriggerChange::try_from(drop)?,
            )),
            Some(syn::ObjectType::ObjectCast) => {
                let cast = DropCast::try_from_with_tokens(drop, tokens)?;
                Ok(Self::drop_cast(cast))
            }
            Some(syn::ObjectType::ObjectProcedure) => {
                DropProcedure::try_from_with_tokens(drop, tokens).map(Self::drop_procedure)
            }
            Some(syn::ObjectType::ObjectFunction) => Ok(Self::drop_function(
                DropFunction::try_from_with_tokens(drop, tokens)?,
            )),
            Some(syn::ObjectType::ObjectOperator) => {
                let operator = DropOperator::try_from_with_tokens(drop, tokens)?;
                Ok(Self::drop_operator(operator))
            }
            Some(syn::ObjectType::ObjectTrigger) => {
                Ok(Self::drop_trigger(DropTrigger::try_from(drop)?))
            }
            Some(syn::ObjectType::ObjectRule) => Ok(Self::drop_rule(DropRule::try_from(drop)?)),
            Some(syn::ObjectType::ObjectType | syn::ObjectType::ObjectDomain) => Ok(
                Self::drop_type(DropType::try_from_with_tokens(drop, tokens)?),
            ),
            Some(syn::ObjectType::ObjectOpclass) => {
                DropAccessMethodObject::try_from(drop).map(Self::drop_operator_class)
            }
            Some(syn::ObjectType::ObjectOpfamily) => {
                DropAccessMethodObject::try_from(drop).map(Self::drop_operator_family)
            }
            Some(syn::ObjectType::ObjectFdw) => {
                DropForeignDataWrapper::try_from(drop).map(Self::drop_foreign_data_wrapper)
            }
            Some(syn::ObjectType::ObjectExtension) => {
                Ok(Self::drop_extension(DropExtension::try_from(drop)?))
            }
            Some(syn::ObjectType::ObjectIndex) => Ok(Self::drop_index(DropIndex::try_from(drop)?)),
            Some(syn::ObjectType::ObjectSchema) => {
                Ok(Self::drop_schema(DropSchema::try_from(drop)?))
            }
            Some(syn::ObjectType::ObjectConversion) => {
                DropConversion::try_from(drop).map(Self::DropConversion)
            }
            Some(syn::ObjectType::ObjectCollation) => {
                Ok(Self::drop_collation(DropCollation::try_from(drop)?))
            }
            Some(syn::ObjectType::ObjectSequence) => {
                Ok(Self::drop_sequence(DropSequence::try_from(drop)?))
            }
            Some(syn::ObjectType::ObjectView) => Ok(Self::drop_view(DropView::try_from(drop)?)),
            Some(syn::ObjectType::ObjectMatview) => Ok(Self::drop_materialized_view(
                DropMaterializedView::try_from(drop)?,
            )),
            _ => Ok(Self::drop_table(DropTable::try_from(drop)?)),
        }
    }

    fn from_alter_routine(
        alter: &syn::AlterFunctionStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        match alter.get_objtype().as_inner() {
            Some(syn::ObjectType::ObjectProcedure) => {
                AlterProcedure::try_from_with_tokens(alter, tokens).map(Self::alter_procedure)
            }
            _ => AlterFunction::try_from_with_tokens(alter, tokens).map(Self::alter_function),
        }
    }

    fn from_set_schema_stmt(
        set_schema: &syn::AlterObjectSchemaStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        match set_schema.get_object_type().as_inner() {
            Some(
                kind @ (syn::ObjectType::ObjectView
                | syn::ObjectType::ObjectMatview
                | syn::ObjectType::ObjectForeignTable
                | syn::ObjectType::ObjectTable),
            ) => {
                let relation =
                    required(set_schema.get_relation().as_inner(), "set_schema.relation")?;
                Ok(Self::alter_relation(AlterRelation {
                    name: Name::try_from(&relation)?,
                    kind: AlterRelationKind::try_from(kind)?,
                    commands: vec![AlterCommand::SetSchema(Name::local(
                        &set_schema.get_newschema(),
                    ))],
                    if_exists: set_schema.get_missing_ok(),
                    only: false,
                }))
            }
            Some(syn::ObjectType::ObjectFunction) => {
                AlterFunction::try_from_with_tokens(set_schema, tokens).map(Self::alter_function)
            }
            Some(syn::ObjectType::ObjectType) => {
                AlterRelation::from_type_set_schema(set_schema).map(Self::alter_relation)
            }
            Some(syn::ObjectType::ObjectProcedure) => {
                AlterProcedure::try_from_with_tokens(set_schema, tokens).map(Self::alter_procedure)
            }
            Some(syn::ObjectType::ObjectSequence) => {
                Ok(Self::alter_sequence(AlterSequence::try_from(set_schema)?))
            }
            _ => unexpected_statement(),
        }
    }

    fn tablespace(value: TablespaceStatement) -> Self {
        Self::Tablespace(Box::new(value))
    }

    fn from_rename_stmt(
        rename: &syn::RenameStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        match rename.get_rename_type().as_inner() {
            Some(syn::ObjectType::ObjectFunction) => {
                AlterFunction::try_from_with_tokens(rename, tokens).map(Self::alter_function)
            }
            Some(syn::ObjectType::ObjectTablespace) => {
                Ok(Self::tablespace(TablespaceStatement::from_rename(rename)))
            }
            Some(syn::ObjectType::ObjectSchema) => {
                Ok(Self::rename_schema(RenameSchema::from(rename)))
            }
            Some(syn::ObjectType::ObjectProcedure) => {
                AlterProcedure::try_from_with_tokens(rename, tokens).map(Self::alter_procedure)
            }
            Some(syn::ObjectType::ObjectEventTrigger) => Ok(Self::alter_event_trigger(
                EventTriggerChange::try_from(rename)?,
            )),
            Some(
                syn::ObjectType::ObjectTable
                | syn::ObjectType::ObjectForeignTable
                | syn::ObjectType::ObjectView
                | syn::ObjectType::ObjectMatview
                | syn::ObjectType::ObjectIndex
                | syn::ObjectType::ObjectSequence
                | syn::ObjectType::ObjectType
                | syn::ObjectType::ObjectDomain,
            ) => Ok(Self::alter_relation(AlterRelation::try_from_with_tokens(
                rename, tokens,
            )?)),
            Some(syn::ObjectType::ObjectTabconstraint) => Ok(Self::alter_relation(
                AlterRelation::try_from_with_tokens(rename, tokens)?,
            )),
            Some(syn::ObjectType::ObjectColumn)
                if matches!(
                    rename.get_relation_type().as_inner(),
                    Some(
                        syn::ObjectType::ObjectTable
                            | syn::ObjectType::ObjectForeignTable
                            | syn::ObjectType::ObjectView
                            | syn::ObjectType::ObjectMatview
                    )
                ) =>
            {
                Ok(Self::alter_relation(AlterRelation::try_from_with_tokens(
                    rename, tokens,
                )?))
            }
            _ => unexpected_statement(),
        }
    }
}

#[cfg(test)]
mod test_extension_membership_dispatch {
    use crate::{ast::Dialect, parse_statements};

    #[rstest::rstest]
    #[case::update("ALTER EXTENSION ext UPDATE TO '2';")]
    #[case::set_schema("ALTER EXTENSION ext SET SCHEMA app;")]
    #[should_panic(expected = "unexpected input top-level PostgreSQL statement")]
    fn excludes_other_alter_extension_forms(#[case] sql: &str) {
        assert!(
            parse_statements(sql, Dialect::postgres())
                .next()
                .unwrap()
                .is_err()
        );
    }
}

#[cfg(test)]
mod test_notify_dispatch {
    use crate::{
        ast::{Dialect, StatementKind, StatementNode},
        parse_statements,
    };

    // Verifies frontend dispatch through the public statement classification.
    #[test]
    fn classifies_and_retains_standalone_notify() {
        let statement = parse_statements(r#"NOTIFY "Mixed.Channel", ''"#, Dialect::postgres())
            .next()
            .expect("statement")
            .expect("common conversion");
        assert_eq!(statement.kind(), StatementKind::notify());
        assert_eq!(statement.kind().to_string(), "NOTIFY");
        let StatementNode::Notify(notify) = statement.into_test_node() else {
            panic!("NOTIFY payload");
        };
        assert_eq!(notify.channel(), "Mixed.Channel");
        assert_eq!(notify.payload().as_deref(), Some(""));
    }
}

impl TryFromWithTokens<&syn::CreateDomainStmt> for Domain {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::CreateDomainStmt,
        tokens: &IVec<syn::ScanToken>,
    ) -> Result<Self, Self::Error> {
        let base = required(value.get_type_name().as_inner(), "create_domain.type_name")?;
        let mut constraints = Vec::new();
        for constraint in value
            .get_constraints()
            .map(|constraints| constraints.as_constraint())
            .unwrap_or_default()
        {
            constraints.push(TableConstraint::from_postgres_inline(&constraint, tokens)?);
        }
        Ok(Self::new(
            Name::try_from(value.get_domainname())?,
            TypeName::try_from_with_tokens(&base, tokens)?,
            source_span(base.get_location(), tokens).unwrap_or_else(|| StringSpan::new(0, 0)),
            constraints,
            Name::try_from(value.get_coll_clause().get_collname())?,
        ))
    }
}

impl TryFromWithTokens<&syn::AlterOwnerStmt> for AlterOwner {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AlterOwnerStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let relation = value
            .get_relation()
            .as_inner()
            .as_ref()
            .map(Name::try_from)
            .transpose()?;
        let object = value
            .get_object()
            .as_inner()
            .map(|object| ObjectTarget::try_from_node(&object, tokens))
            .transpose()?;
        let owner = required(value.get_newowner().as_inner(), "alter_owner.newowner")?;
        Ok(Self::new(
            value
                .get_object_type()
                .as_inner()
                .map(|object_kind| ObjectKind::from(object_kind as u32)),
            relation,
            object,
            Role::new(
                owner
                    .get_roletype()
                    .as_inner()
                    .map_or(0, |kind| kind as u32),
                &owner.get_rolename(),
            ),
        ))
    }
}

impl TryFromWithTokens<&syn::CommentStmt> for Comment {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::CommentStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let object_kind = required(value.get_objtype().as_inner(), "comment_stmt.objtype")?;
        let object = required(value.get_object().as_inner(), "comment_stmt.object")?;
        let target = if matches!(object_kind, crate::syn::ObjectType::ObjectCast) {
            ObjectTarget::try_from_cast_node(&object, tokens)?
        } else if matches!(object_kind, crate::syn::ObjectType::ObjectDomconstraint) {
            ObjectTarget::try_from_domain_constraint_node(&object, tokens)?
        } else if matches!(object_kind, crate::syn::ObjectType::ObjectTransform) {
            ObjectTarget::try_from_transform_node(&object, tokens)?
        } else {
            ObjectTarget::try_from_node(&object, tokens)?
        };
        Ok(Self::new(
            target,
            ObjectKind::from(object_kind as u32),
            &value.get_comment(),
        ))
    }
}

#[cfg(test)]
mod test_comment_target_conversion {
    use crate::{
        ast::{Comment, TryFromWithTokens},
        syn::Opt,
        test_helpers::postgres_node,
    };
    use ::sql_fun_core::IVec;

    #[test]
    fn preserves_cast_source_and_target_types() {
        let node = postgres_node("COMMENT ON CAST (app.source AS app.target) IS 'conversion'")
            .as_comment_stmt()
            .as_inner()
            .unwrap();
        let comment = Comment::try_from_with_tokens(&node, &IVec::default()).unwrap();
        let cast = comment.target.cast.unwrap();
        assert_eq!(cast.source.name.0, ["app", "source"]);
        assert_eq!(cast.target.name.0, ["app", "target"]);
    }

    #[test]
    fn preserves_domain_constraint_identity() {
        let node =
            postgres_node("COMMENT ON CONSTRAINT positive ON DOMAIN app.amount IS 'constraint'")
                .as_comment_stmt()
                .as_inner()
                .unwrap();
        let comment = Comment::try_from_with_tokens(&node, &IVec::default()).unwrap();
        let target = comment.target.domain_constraint.unwrap();
        assert_eq!(target.domain.name.0, ["app", "amount"]);
        assert_eq!(target.constraint, "positive");
    }

    #[test]
    fn preserves_transform_type_and_language() {
        let node = postgres_node("COMMENT ON TRANSFORM FOR app.amount LANGUAGE sql IS 'transform'")
            .as_comment_stmt()
            .as_inner()
            .unwrap();
        let comment = Comment::try_from_with_tokens(&node, &IVec::default()).unwrap();
        let target = comment.target.transform.unwrap();
        assert_eq!(target.type_name.name.0, ["app", "amount"]);
        assert_eq!(target.language, "sql");
    }
}

impl TryFrom<&syn::AlterObjectSchemaStmt> for AlterSequence {
    type Error = AnalysisError;

    fn try_from(value: &syn::AlterObjectSchemaStmt) -> Result<Self, Self::Error> {
        let sequence = required(value.get_relation().as_inner(), "alter_sequence.relation")?;
        Ok(Self::set_schema(
            Name::try_from(&sequence)?,
            Name::local(&value.get_newschema()),
            value.get_missing_ok(),
        ))
    }
}

impl TryFromWithTokens<&syn::AlterSeqStmt> for AlterSequence {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AlterSeqStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let sequence = required(value.get_sequence().as_inner(), "alter_seq.sequence")?;
        Ok(Self::new(
            Name::try_from(&sequence)?,
            SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?,
            value.get_for_identity(),
            value.get_missing_ok(),
        ))
    }
}

impl AlterProcedure {
    fn from_object(
        object: syn::NodeOpt,
        change: ProcedureChange,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let signature = required(object.as_object_with_args().as_inner(), "procedure target")?;
        let target = ObjectTarget::try_from_object_with_args(&signature, tokens)?;
        Ok(Self::new(target, change))
    }
}

impl TryFromWithTokens<&syn::AlterFunctionStmt> for AlterProcedure {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        alter: &syn::AlterFunctionStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let signature = required(alter.get_func().as_inner(), "procedure target")?;
        let target = ObjectTarget::try_from_object_with_args(&signature, tokens)?;
        let options = FunctionOption::try_collect_from_with_tokens(alter.get_actions(), tokens)?;
        Ok(Self::new(target, ProcedureChange::attributes(options)))
    }
}

impl TryFromWithTokens<&syn::RenameStmt> for AlterProcedure {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        rename: &syn::RenameStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        Self::from_object(
            rename.get_object(),
            ProcedureChange::rename(&rename.get_newname()),
            tokens,
        )
    }
}

impl TryFromWithTokens<&syn::AlterObjectSchemaStmt> for AlterProcedure {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        schema: &syn::AlterObjectSchemaStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        Self::from_object(
            schema.get_object(),
            ProcedureChange::set_schema(&schema.get_newschema()),
            tokens,
        )
    }
}

impl TryFromWithTokens<&syn::AlterObjectDependsStmt> for AlterProcedure {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        depends: &syn::AlterObjectDependsStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        if !matches!(
            depends.get_object_type().as_inner(),
            Some(syn::ObjectType::ObjectProcedure)
        ) {
            return unexpected_statement();
        }
        let extension = required(depends.get_extname().get_sval(), "extension name")?;
        let change = if depends.get_remove() {
            ProcedureChange::remove_dependency(&extension)
        } else {
            ProcedureChange::add_dependency(&extension)
        };
        Self::from_object(depends.get_object(), change, tokens)
    }
}

impl TryFromWithTokens<&syn::RenameStmt> for AlterFunction {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        rename: &syn::RenameStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let signature = required(
            rename.get_object().as_object_with_args().as_inner(),
            "function target",
        )?;
        Ok(Self {
            target: ObjectTarget::try_from_object_with_args(&signature, tokens)?,
            rename: Some(rename.get_newname()),
            schema: None,
            options: Vec::new(),
        })
    }
}

impl TryFromWithTokens<&syn::AlterObjectSchemaStmt> for AlterFunction {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        schema: &syn::AlterObjectSchemaStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let signature = required(
            schema.get_object().as_object_with_args().as_inner(),
            "function target",
        )?;
        Ok(Self {
            target: ObjectTarget::try_from_object_with_args(&signature, tokens)?,
            rename: None,
            schema: Some(schema.get_newschema()),
            options: Vec::new(),
        })
    }
}

impl TryFromWithTokens<&syn::AlterFunctionStmt> for AlterFunction {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AlterFunctionStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let unsupported =
            || AnalysisError::unexpected_input_error("unsupported ALTER FUNCTION conversion");
        if !matches!(
            value.get_objtype().as_inner(),
            Some(syn::ObjectType::ObjectFunction)
        ) {
            return Err(unsupported());
        }
        let actions = value.get_actions().as_inner().unwrap_or_default();
        if actions.is_empty() {
            return Err(unsupported());
        }
        let mut options = Vec::with_capacity(actions.len());
        for action in actions {
            let action = required(action.as_def_elem().as_inner(), "alter function action")?;
            if !matches!(action.get_defname().as_str(), "parallel" | "volatility") {
                return Err(unsupported());
            }
            options.push(FunctionOption::try_from_with_tokens(&action, tokens)?);
        }
        let target = required(value.get_func().as_inner(), "alter function target")?;
        Ok(Self {
            target: ObjectTarget::try_from_object_with_args(&target, tokens)?,
            rename: None,
            schema: None,
            options,
        })
    }
}

#[cfg(test)]
mod test_alter_function {
    use crate::{ast::Dialect, parse_statements};

    #[rstest::rstest]
    #[case("ALTER FUNCTION f(int) PARALLEL SAFE STRICT")]
    #[case("ALTER FUNCTION f(int) STRICT")]
    #[case("ALTER ROUTINE f(int) PARALLEL SAFE")]
    fn refuses_unsupported_forms(#[case] sql: &str) {
        let error = parse_statements(sql, Dialect::postgres())
            .next()
            .expect("one statement")
            .expect_err("unsupported conversion");
        assert!(!error.is_syntax());
        assert!(error.is_recoverable());
        assert!(
            error
                .to_string()
                .contains("unsupported ALTER FUNCTION conversion"),
            "{error}"
        );
    }
}

impl TryFromWithTokens<&syn::DropStmt> for DropProcedure {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let targets = ObjectTarget::drop_routine_targets(value, tokens)?;
        Ok(Self::new(
            targets,
            value.get_missing_ok(),
            DropBehavior::try_from(value.get_behavior().as_inner())?,
        ))
    }
}

impl TryFromWithTokens<&syn::DropStmt> for DropFunction {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let targets = ObjectTarget::drop_routine_targets(value, tokens)?;
        Ok(Self {
            targets,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

#[cfg(test)]
mod test_drop_function {
    use crate::{
        ast::{Dialect, DropBehavior, StatementKind, StatementNode},
        parse_statements,
    };

    #[rstest::rstest]
    #[case::walinspect("pg_get_wal_records_info_till_end_of_wal(pg_lsn)", "pg_get_wal_records_info_till_end_of_wal", &["pg_lsn"])]
    #[case::buffercache("pg_buffercache_evict(integer)", "pg_buffercache_evict", &["int4"])]
    #[case::pageinspect_modes("brin_page_items(IN page bytea, IN index_oid regclass)", "brin_page_items", &["bytea", "regclass"])]
    #[case::pageinspect_short("get_raw_page(text, int4)", "get_raw_page", &["text", "int4"])]
    #[case::pageinspect_long("get_raw_page(text, text, int4)", "get_raw_page", &["text", "text", "int4"])]
    fn retains_bundled_targets(
        #[case] signature: &str,
        #[case] name: &str,
        #[case] types: &[&str],
    ) -> testresult::TestResult {
        let sql = format!("DROP FUNCTION {signature}");
        let statement = parse_statements(&sql, Dialect::postgres())
            .next()
            .expect("DROP FUNCTION")?;
        assert_eq!(statement.kind(), StatementKind::DropFunction);
        let StatementNode::DropFunction(drop) = statement.into_test_node() else {
            panic!("DROP FUNCTION");
        };
        let [target] = drop.targets.as_slice() else {
            panic!("one function target");
        };
        assert_eq!(target.name, [name]);
        let argument_types = target.argument_types.as_ref().expect("explicit signature");
        assert_eq!(argument_types.len(), types.len());
        for (argument, expected) in argument_types.iter().zip(types) {
            let ty = argument.type_name.as_ref().expect("argument type");
            assert_eq!(ty.name.0.last().map(String::as_str), Some(*expected));
        }
        assert!(!drop.if_exists);
        assert_eq!(drop.behavior, DropBehavior::Restrict);
        Ok(())
    }

    #[rstest::rstest]
    #[case::cascade(" CASCADE", DropBehavior::Cascade)]
    #[case::restrict(" RESTRICT", DropBehavior::Restrict)]
    fn retains_mixed_signatures(
        #[case] suffix: &str,
        #[case] behavior: DropBehavior,
    ) -> testresult::TestResult {
        let sql = format!(
            r#"DROP FUNCTION IF EXISTS "My.Schema".f, "My.Schema".f(), "My.Schema".f(IN "Arg" app.amount, OUT flag bool, INOUT n int, VARIADIC rest app.amount[]){suffix}"#
        );
        let statement = parse_statements(&sql, Dialect::postgres())
            .next()
            .expect("DROP FUNCTION")?;
        let StatementNode::DropFunction(drop) = statement.into_test_node() else {
            panic!("DROP FUNCTION");
        };
        assert!(drop.if_exists);
        assert_eq!(drop.behavior, behavior);
        let [bare, empty, typed] = drop.targets.as_slice() else {
            panic!("three function targets");
        };
        for target in [bare, empty, typed] {
            assert_eq!(target.name, ["My.Schema", "f"]);
        }
        assert!(bare.argument_types.is_none());
        assert_eq!(empty.argument_types.as_deref().map(<[_]>::len), Some(0));
        let args = typed.argument_types.as_deref().expect("explicit signature");
        assert_eq!(args.len(), 4);
        for (argument, (mode, name)) in args.iter().zip([
            ("IN", "Arg"),
            ("OUT", "flag"),
            ("INOUT", "n"),
            ("VARIADIC", "rest"),
        ]) {
            assert_eq!(argument.mode.as_deref(), Some(mode));
            assert_eq!(argument.name.as_deref(), Some(name));
        }
        let variadic_type = args[3].type_name.as_ref().expect("array type");
        assert_eq!(variadic_type.name.0, ["app", "amount"]);
        assert_eq!(variadic_type.array_bounds, [None]);
        Ok(())
    }
}

fn drop_relation_names(value: &syn::DropStmt) -> Result<Vec<Name>, AnalysisError> {
    let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
    objects
        .iter()
        .map(|object| Name::try_from(object.as_list().get_items()))
        .collect()
}

impl TryFromWithTokens<&syn::DropStmt> for DropType {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        let targets = objects
            .iter()
            .map(|object| {
                let target = required(object.as_type_name().as_inner(), "drop type target")?;
                TypeName::try_from_with_tokens(&target, tokens)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            targets,
            domain: matches!(
                value.get_remove_type().as_inner(),
                Some(syn::ObjectType::ObjectDomain)
            ),
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropIndex {
    type Error = AnalysisError;
    fn try_from(value: &syn::DropStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            names: drop_relation_names(value)?,
            if_exists: value.get_missing_ok(),
            concurrent: value.get_concurrent(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}
impl TryFrom<&syn::DropStmt> for DropConversion {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        let [object] = objects.as_slice() else {
            return AnalysisError::raise_unexpected_input("DROP CONVERSION target count");
        };
        Ok(Self {
            name: Name::try_from(object.as_list().get_items())?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropForeignDataWrapper {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        Ok(Self {
            names: objects
                .iter()
                .map(|object| required(object.as_string().get_sval(), "foreign-data wrapper name"))
                .collect::<Result<_, _>>()?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropExtension {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        Ok(Self {
            names: objects
                .iter()
                .map(|object| required(object.as_string().get_sval(), "extension name"))
                .collect::<Result<_, _>>()?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl From<&syn::RenameStmt> for RenameSchema {
    fn from(rename: &syn::RenameStmt) -> Self {
        Self {
            original: rename.get_subname(),
            destination: rename.get_newname(),
        }
    }
}

impl TryFrom<&syn::DropStmt> for DropSchema {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        Ok(Self {
            names: objects
                .iter()
                .map(|object| required(object.as_string().get_sval(), "schema name"))
                .collect::<Result<_, _>>()?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropCollation {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        Ok(Self {
            targets: drop_relation_names(value)?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropSequence {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, AnalysisError> {
        Ok(Self {
            targets: drop_relation_names(value)?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

impl TryFrom<&syn::DropStmt> for DropView {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            targets: drop_relation_names(value)?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

#[cfg(test)]
mod test_drop_view {
    use crate::{
        ast::{Dialect, DropBehavior, StatementKind, StatementNode},
        parse_statements,
    };

    #[rstest::rstest]
    #[case::bundled("DROP VIEW pg_stat_statements;", &[["pg_stat_statements"].as_slice()], false, DropBehavior::Restrict)]
    #[case::restrict(r#"DROP VIEW IF EXISTS "My.Schema".First, public."Second" RESTRICT"#, &[["My.Schema", "first"].as_slice(), ["public", "Second"].as_slice()], true, DropBehavior::Restrict)]
    #[case::cascade("DROP VIEW public.v CASCADE", &[["public", "v"].as_slice()], false, DropBehavior::Cascade)]
    fn retains_drop_view(
        #[case] sql: &str,
        #[case] targets: &[&[&str]],
        #[case] if_exists: bool,
        #[case] behavior: DropBehavior,
    ) -> testresult::TestResult {
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .expect("DROP VIEW")?;
        assert_eq!(statement.kind(), StatementKind::drop_view());
        let StatementNode::DropView(drop) = statement.into_test_node() else {
            panic!("DROP VIEW");
        };
        assert_eq!(drop.targets.len(), targets.len());
        for (name, expected) in drop.targets.iter().zip(targets) {
            assert_eq!(name.0.as_slice(), *expected);
        }
        assert_eq!(drop.if_exists, if_exists);
        assert_eq!(drop.behavior, behavior);
        Ok(())
    }
}

impl TryFrom<&syn::DropStmt> for DropMaterializedView {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, Self::Error> {
        Ok(Self {
            targets: drop_relation_names(value)?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}

#[cfg(test)]
mod test_drop_materialized_view {
    use crate::{
        ast::{Dialect, DropBehavior, StatementKind, StatementNode},
        parse_statements,
    };

    #[rstest::rstest]
    #[case::default_behavior("DROP MATERIALIZED VIEW mv;", &[["mv"].as_slice()], false, DropBehavior::Restrict)]
    #[case::restrict(r#"DROP MATERIALIZED VIEW IF EXISTS "My.Schema".First, public."Second" RESTRICT"#, &[["My.Schema", "first"].as_slice(), ["public", "Second"].as_slice()], true, DropBehavior::Restrict)]
    #[case::cascade("DROP MATERIALIZED VIEW app.public.v CASCADE", &[["app", "public", "v"].as_slice()], false, DropBehavior::Cascade)]
    fn retains_drop_materialized_view(
        #[case] sql: &str,
        #[case] targets: &[&[&str]],
        #[case] if_exists: bool,
        #[case] behavior: DropBehavior,
    ) -> testresult::TestResult {
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .expect("DROP MATERIALIZED VIEW")?;
        assert_eq!(statement.kind(), StatementKind::drop_materialized_view());
        let StatementNode::DropMaterializedView(drop) = statement.into_test_node() else {
            panic!("DROP MATERIALIZED VIEW");
        };
        assert_eq!(drop.targets.len(), targets.len());
        for (name, expected) in drop.targets.iter().zip(targets) {
            assert_eq!(name.0.as_slice(), *expected);
        }
        assert_eq!(drop.if_exists, if_exists);
        assert_eq!(drop.behavior, behavior);
        Ok(())
    }
}

impl TryFrom<&syn::DropStmt> for DropTable {
    type Error = AnalysisError;

    fn try_from(value: &syn::DropStmt) -> Result<Self, Self::Error> {
        if !matches!(
            value.get_remove_type().as_inner(),
            Some(syn::ObjectType::ObjectTable)
        ) {
            return AnalysisError::raise_unexpected_input("drop statement object type");
        }
        let names = drop_relation_names(value)?;
        Ok(Self::new(
            names,
            value.get_missing_ok(),
            matches!(
                value.get_behavior().as_inner(),
                Some(syn::DropBehavior::DropCascade)
            ),
            value.get_concurrent(),
        ))
    }
}

impl TryFromWithTokens<&syn::CreateSeqStmt> for Sequence {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::CreateSeqStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let sequence = required(value.get_sequence().as_inner(), "create_seq.sequence")?;
        Ok(Self::new(
            Name::try_from(&sequence)?,
            SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?,
            value.get_owner_id(),
            value.get_for_identity(),
            value.get_if_not_exists(),
        )
        .with_temporary(sequence.get_relpersistence() == "t"))
    }
}

impl TryFrom<&syn::CreateEnumStmt> for EnumType {
    type Error = AnalysisError;

    fn try_from(value: &syn::CreateEnumStmt) -> Result<Self, Self::Error> {
        let Some(values) = value.get_vals().map(|values| values.as_string()) else {
            return AnalysisError::raise_unexpected_none("create_enum_stmt.vals");
        };
        Ok(Self::new(
            Name::try_from(value.get_type_name())?,
            values.iter().map(|value| value.get_sval()).collect(),
        ))
    }
}

impl TryFromWithTokens<&syn::VariableSetStmt> for VariableSet {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::VariableSetStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = value.get_name();
        let kind =
            AstVariableSetKind::try_from(required(value.get_kind().as_inner(), "SET kind")?)?;
        let transaction_modes = matches!(kind, super::VariableSetKind::Multi)
            && (name.eq_ignore_ascii_case("transaction")
                || name.eq_ignore_ascii_case("session characteristics"));
        let arguments = if transaction_modes {
            Vec::new()
        } else {
            Expr::try_collect_from_with_tokens(value.get_args(), tokens)?
        };
        let mut statement = Self::new(&name, arguments);
        statement.kind = kind;
        statement.is_local = value.get_is_local();
        if transaction_modes {
            statement.transaction_options = Some(SyntaxOption::try_collect_from_with_tokens(
                value.get_args(),
                tokens,
            )?);
        }
        Ok(statement)
    }
}

impl TryFromWithTokens<&syn::CreateExtensionStmt> for Extension {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        value: &syn::CreateExtensionStmt,
        tokens: &IVec<syn::ScanToken>,
    ) -> Result<Self, Self::Error> {
        let mut statement = Self::new(&value.get_extname());
        statement.if_not_exists = value.get_if_not_exists();
        statement.options =
            SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?;
        Ok(statement)
    }
}
impl TryFrom<syn::VariableSetKind> for AstVariableSetKind {
    type Error = AnalysisError;
    fn try_from(value: syn::VariableSetKind) -> Result<Self, Self::Error> {
        Ok(match value {
            syn::VariableSetKind::VarSetValue => Self::Value,
            syn::VariableSetKind::VarSetDefault => Self::Default,
            syn::VariableSetKind::VarSetCurrent => Self::Current,
            syn::VariableSetKind::VarSetMulti => Self::Multi,
            syn::VariableSetKind::VarReset => Self::Reset,
            syn::VariableSetKind::VarResetAll => Self::ResetAll,
            _ => return AnalysisError::raise_unexpected_input("SET kind"),
        })
    }
}

impl TryFromWithTokens<&syn::ViewStmt> for View {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::ViewStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let view = required(value.get_view().as_inner(), "view_stmt.view")?;
        let query = required(
            value.get_query().as_select_stmt().as_inner(),
            "view_stmt.query",
        )?;
        let mut aliases = Vec::new();
        for alias in value.get_aliases().as_inner().unwrap_or_default() {
            aliases.push(required(alias.as_string().get_sval(), "view alias")?);
        }
        Ok(Self::new(
            Name::try_from(&view)?,
            aliases,
            Query::try_from_with_tokens(&query, tokens)?,
            value.get_replace(),
            SyntaxOption::try_collect_from_with_tokens(value.get_options(), tokens)?,
            ViewCheckOption::from(value.get_with_check_option().as_inner()),
            view.get_relpersistence() == "t",
            false,
            false,
        ))
    }
}

impl From<Option<syn::ViewCheckOption>> for ViewCheckOption {
    fn from(value: Option<syn::ViewCheckOption>) -> Self {
        match value {
            Some(syn::ViewCheckOption::LocalCheckOption) => Self::Local,
            Some(syn::ViewCheckOption::CascadedCheckOption) => Self::Cascaded,
            Some(syn::ViewCheckOption::Undefined)
            | Some(syn::ViewCheckOption::NoCheckOption)
            | Some(syn::ViewCheckOption::OptionNone)
            | None => Self::None,
        }
    }
}

impl TryFromWithTokens<&syn::ColumnRef> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        column: &syn::ColumnRef,
        _tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let mut parts = Vec::new();
        let mut star = false;
        for field in column.get_fields().as_inner().unwrap_or_default() {
            if field.is_a_star() {
                star = true;
            } else {
                parts.push(required(field.as_string().get_sval(), "column name")?);
            }
        }
        let name = Name::from_parts(&parts);
        Ok(if star {
            Self::Star(name)
        } else {
            Self::Column(name)
        })
    }
}

impl TryFromWithTokens<&syn::AExpr> for OperatorExpr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            name: Name::try_from(value.get_name())?,
            kind: OperatorKind::try_from(required(value.get_kind().as_inner(), "operator kind")?)?,
            left: Expr::try_from_with_tokens_opt(value.get_lexpr(), tokens)?,
            right: Expr::try_from_with_tokens_opt(value.get_rexpr(), tokens)?,
            escape: None,
        })
    }
}

impl TryFromWithTokens<&syn::AExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Operator(Box::new(
            OperatorExpr::try_from_with_tokens(value, tokens)?,
        )))
    }
}

impl TryFromWithTokens<&syn::BoolExpr> for BooleanExpr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::BoolExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            operator: BooleanOperator::try_from(required(
                value.get_boolop().as_inner(),
                "boolean operator",
            )?)?,
            arguments: Expr::try_collect_from_with_tokens(value.get_args(), tokens)?,
        })
    }
}

impl TryFromWithTokens<&syn::BoolExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::BoolExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Boolean(Box::new(BooleanExpr::try_from_with_tokens(
            value, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::NullTest> for NullTest {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        test: &syn::NullTest,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            argument: Expr::try_from_with_tokens(&test.get_arg(), tokens)?,
            negated: matches!(
                test.get_nulltesttype().as_inner(),
                Some(syn::NullTestType::IsNotNull)
            ),
            row: test.get_argisrow(),
        })
    }
}

impl TryFromWithTokens<&syn::NullTest> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        test: &syn::NullTest,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::NullTest(Box::new(NullTest::try_from_with_tokens(
            test, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::BooleanTest> for TruthTest {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        test: &syn::BooleanTest,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let (value, negated) = match required(test.get_booltesttype().as_inner(), "truth test")? {
            syn::BoolTestType::IsTrue => (Some(true), false),
            syn::BoolTestType::IsNotTrue => (Some(true), true),
            syn::BoolTestType::IsFalse => (Some(false), false),
            syn::BoolTestType::IsNotFalse => (Some(false), true),
            syn::BoolTestType::IsUnknown => (None, false),
            syn::BoolTestType::IsNotUnknown => (None, true),
            _ => return AnalysisError::raise_unexpected_input("truth test"),
        };
        Ok(Self {
            argument: Expr::try_from_with_tokens(&test.get_arg(), tokens)?,
            value,
            negated,
        })
    }
}

impl TryFromWithTokens<&syn::BooleanTest> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        test: &syn::BooleanTest,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::TruthTest(Box::new(TruthTest::try_from_with_tokens(
            test, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::TypeCast> for Cast {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        cast: &syn::TypeCast,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            argument: Expr::try_from_with_tokens(&cast.get_arg(), tokens)?,
            target: TypeName::try_from_with_tokens(
                &required(cast.get_type_name().as_inner(), "cast type")?,
                tokens,
            )?,
        })
    }
}

impl TryFromWithTokens<&syn::TypeCast> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        cast: &syn::TypeCast,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Cast(Box::new(Cast::try_from_with_tokens(
            cast, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::CollateClause> for Collate {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        collate: &syn::CollateClause,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            argument: Expr::try_from_with_tokens(&collate.get_arg(), tokens)?,
            name: Name::try_from(collate.get_collname())?,
            location: if collate.get_location() < 0 {
                None
            } else {
                source_span(collate.get_location() + "COLLATE".len() as i32, tokens)
            },
        })
    }
}

impl TryFromWithTokens<&syn::CollateClause> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        collate: &syn::CollateClause,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Collate(Box::new(Collate::try_from_with_tokens(
            collate, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::SubLink> for Subquery {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        link: &syn::SubLink,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            query: Query::try_from_with_tokens(
                &required(link.get_subselect().as_select_stmt().as_inner(), "subquery")?,
                tokens,
            )?,
            kind: SubqueryKind::try_from(required(
                link.get_sub_link_type().as_inner(),
                "subquery kind",
            )?)?,
            test: Expr::try_from_with_tokens_opt(link.get_testexpr(), tokens)?,
            operator: Name::try_from(link.get_oper_name())?,
        })
    }
}

impl TryFromWithTokens<&syn::SubLink> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        link: &syn::SubLink,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Subquery(Box::new(Subquery::try_from_with_tokens(
            link, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::AArrayExpr> for Vec<Expr> {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::AArrayExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Expr::try_collect_from_with_tokens(value.get_elements(), tokens)
    }
}

impl TryFromWithTokens<&syn::AArrayExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        array: &syn::AArrayExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Array(Vec::<Self>::try_from_with_tokens(
            array, tokens,
        )?))
    }
}

impl TryFromWithTokens<&syn::AIndirection> for Indirection {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        indirection: &syn::AIndirection,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            argument: Expr::try_from_with_tokens(&indirection.get_arg(), tokens)?,
            items: Access::try_collect_from_with_tokens(indirection.get_indirection(), tokens)?,
        })
    }
}

impl TryFromWithTokens<&syn::AIndirection> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        indirection: &syn::AIndirection,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Indirection(Box::new(
            Indirection::try_from_with_tokens(indirection, tokens)?,
        )))
    }
}

impl TryFromWithTokens<&syn::NamedArgExpr> for NamedArgument {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        argument: &syn::NamedArgExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            name: argument.get_name(),
            argument: Expr::try_from_with_tokens(&argument.get_arg(), tokens)?,
            location: source_span(argument.get_location(), tokens),
        })
    }
}

impl TryFromWithTokens<&syn::NamedArgExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        argument: &syn::NamedArgExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::NamedArgument(Box::new(
            NamedArgument::try_from_with_tokens(argument, tokens)?,
        )))
    }
}

impl TryFromWithTokens<&syn::ParamRef> for Parameter {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::ParamRef,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            position: value.get_number() as u32,
            location: anchored_token_span(value.get_location(), tokens),
            name: None,
            type_name: None,
        })
    }
}

impl TryFromWithTokens<&syn::ParamRef> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::ParamRef,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Parameter(Parameter::try_from_with_tokens(
            value, tokens,
        )?))
    }
}

impl TryFromWithTokens<&syn::SqlValueFunction> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::SqlValueFunction,
        _tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::SqlValue(SqlValue::try_from(value)?))
    }
}

impl TryFromWithTokens<&syn::MinMaxExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        minmax: &syn::MinMaxExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let name = match minmax.get_op().as_inner() {
            Some(syn::MinMaxOp::IsGreatest) => "greatest",
            Some(syn::MinMaxOp::IsLeast) => "least",
            _ => return AnalysisError::raise_unexpected_input("min/max operation"),
        };
        Ok(Self::Call(Box::new(Call::special(
            name,
            Self::try_collect_from_with_tokens(minmax.get_args(), tokens)?,
        ))))
    }
}

impl TryFromWithTokens<&syn::GroupingFunc> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        grouping: &syn::GroupingFunc,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Grouping(Self::try_collect_from_with_tokens(
            grouping.get_args(),
            tokens,
        )?))
    }
}

impl TryFromWithTokens<&syn::FuncCall> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::FuncCall,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Call(Box::new(Call::try_from_with_tokens(
            value, tokens,
        )?)))
    }
}

impl TryFromWithTokens<&syn::Node> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        node: &syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        with_stack(|| Self::convert_postgres(node, tokens))
    }
}

impl Expr {
    #[inline(never)]
    fn convert_postgres(node: &syn::Node, tokens: &IVec<ScanToken>) -> Result<Self, AnalysisError> {
        if node.is_a_const() {
            return Ok(Self::Literal(Literal::from(&node.as_a_const())));
        }
        if let Some(column) = node.as_column_ref().as_inner() {
            return Self::try_from_with_tokens(&column, tokens);
        }
        if let Some(call) = node.as_func_call().as_inner() {
            return Ok(Self::Call(Box::new(Call::try_from_with_tokens(
                &call, tokens,
            )?)));
        }
        if let Some(operator) = node.as_a_expr().as_inner() {
            return Self::try_from_with_tokens(&operator, tokens);
        }
        if let Some(boolean) = node.as_bool_expr().as_inner() {
            return Self::try_from_with_tokens(&boolean, tokens);
        }
        if let Some(test) = node.as_null_test().as_inner() {
            return Self::try_from_with_tokens(&test, tokens);
        }
        if let Some(test) = node.as_boolean_test().as_inner() {
            return Self::try_from_with_tokens(&test, tokens);
        }
        if let Some(cast) = node.as_type_cast().as_inner() {
            return Self::try_from_with_tokens(&cast, tokens);
        }
        if let Some(collate) = node.as_collate_clause().as_inner() {
            return Self::try_from_with_tokens(&collate, tokens);
        }
        if let Some(case) = node.as_case_expr().as_inner() {
            return Self::try_from_with_tokens(&case, tokens);
        }
        if let Some(link) = node.as_sub_link().as_inner() {
            return Self::try_from_with_tokens(&link, tokens);
        }
        if let Some(array) = node.as_a_array_expr().as_inner() {
            return Self::try_from_with_tokens(&array, tokens);
        }
        if let Some(row) = node.as_row_expr().as_inner() {
            return Ok(Self::Row(Self::try_collect_from_with_tokens(
                row.get_args(),
                tokens,
            )?));
        }
        if let Some(list) = node.as_list().as_inner() {
            return Ok(Self::List(Self::try_collect_from_with_tokens(
                list.get_items(),
                tokens,
            )?));
        }
        if let Some(indirection) = node.as_a_indirection().as_inner() {
            return Self::try_from_with_tokens(&indirection, tokens);
        }
        if let Some(argument) = node.as_named_arg_expr().as_inner() {
            return Self::try_from_with_tokens(&argument, tokens);
        }
        if let Some(parameter) = node.as_param_ref().as_inner() {
            return Self::try_from_with_tokens(&parameter, tokens);
        }
        if let Some(value) = node.as_sqlvalue_function().as_inner() {
            return Self::try_from_with_tokens(&value, tokens);
        }
        if let Some(coalesce) = node.as_coalesce_expr().as_inner() {
            return Self::try_from_with_tokens(&coalesce, tokens);
        }
        if let Some(minmax) = node.as_min_max_expr().as_inner() {
            return Self::try_from_with_tokens(&minmax, tokens);
        }
        if node.is_set_to_default() {
            return Ok(Self::Default);
        }
        if let Some(cursor) = node.as_current_of_expr().as_inner() {
            return Ok(Self::CurrentOf(CurrentOf {
                name: cursor.get_cursor_name(),
                parameter: cursor.get_cursor_param(),
            }));
        }
        if node.is_merge_support_func() {
            return Ok(Self::MergeAction);
        }
        if let Some(document) = DocumentExpr::try_from_with_tokens_opt(node, tokens)? {
            return Ok(Self::Document(document));
        }
        if let Some(grouping) = node.as_grouping_func().as_inner() {
            return Self::try_from_with_tokens(&grouping, tokens);
        }
        if let Some(value) = Option::<Literal>::from(node) {
            return Ok(Self::Literal(value));
        }
        AnalysisError::raise_unexpected_input("unsupported PostgreSQL expression syntax")
    }
}

impl TryCollectFromWithTokens<syn::NodeListOpt> for Expr {
    type Error = AnalysisError;

    fn try_collect_from_with_tokens(
        nodes: syn::NodeListOpt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Vec<Self>, Self::Error> {
        nodes
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|node| Self::try_from_with_tokens(&node, tokens))
            .collect()
    }
}

impl TryFromWithTokensOpt<syn::Node> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens_opt(
        node: syn::Node,
        tokens: &IVec<ScanToken>,
    ) -> Result<Option<Self>, Self::Error> {
        node.as_inner()
            .map(|node| Self::try_from_with_tokens(&node, tokens))
            .transpose()
    }
}

impl From<&syn::AConst> for Literal {
    fn from(value: &syn::AConst) -> Self {
        if let Some(value) = value.as_ival().get_ival() {
            Self::Integer(value)
        } else if let Some(value) = value.as_fval().get_fval() {
            Self::Numeric(value)
        } else if let Some(value) = value.as_boolval().get_boolval() {
            Self::Boolean(value)
        } else if let Some(value) = value.as_sval().get_sval() {
            Self::String(value)
        } else if let Some(value) = value.as_bsval().get_bsval() {
            Self::BitString(value)
        } else {
            Self::Null
        }
    }
}

impl TryFrom<syn::AExprKind> for OperatorKind {
    type Error = AnalysisError;

    fn try_from(kind: syn::AExprKind) -> Result<Self, Self::Error> {
        Ok(match kind {
            syn::AExprKind::AexprOp => Self::Ordinary,
            syn::AExprKind::AexprOpAny => Self::Any,
            syn::AExprKind::AexprOpAll => Self::All,
            syn::AExprKind::AexprDistinct => Self::Distinct,
            syn::AExprKind::AexprNotDistinct => Self::NotDistinct,
            syn::AExprKind::AexprNullif => Self::NullIf,
            syn::AExprKind::AexprIn => Self::In,
            syn::AExprKind::AexprLike => Self::Like,
            syn::AExprKind::AexprIlike => Self::ILike,
            syn::AExprKind::AexprSimilar => Self::Similar,
            syn::AExprKind::AexprBetween => Self::Between,
            syn::AExprKind::AexprNotBetween => Self::NotBetween,
            syn::AExprKind::AexprBetweenSym => Self::BetweenSymmetric,
            syn::AExprKind::AexprNotBetweenSym => Self::NotBetweenSymmetric,
            _ => return AnalysisError::raise_unexpected_input("operator kind"),
        })
    }
}

impl TryFrom<syn::BoolExprType> for BooleanOperator {
    type Error = AnalysisError;

    fn try_from(kind: syn::BoolExprType) -> Result<Self, Self::Error> {
        match kind {
            syn::BoolExprType::AndExpr => Ok(Self::And),
            syn::BoolExprType::OrExpr => Ok(Self::Or),
            syn::BoolExprType::NotExpr => Ok(Self::Not),
            _ => AnalysisError::raise_unexpected_input("boolean operator"),
        }
    }
}

impl TryFrom<syn::SubLinkType> for SubqueryKind {
    type Error = AnalysisError;

    fn try_from(value: syn::SubLinkType) -> Result<Self, Self::Error> {
        match value {
            syn::SubLinkType::ExistsSublink => Ok(Self::Exists),
            syn::SubLinkType::AllSublink => Ok(Self::All),
            syn::SubLinkType::AnySublink => Ok(Self::Any),
            syn::SubLinkType::RowcompareSublink => Ok(Self::Row),
            syn::SubLinkType::ExprSublink => Ok(Self::Scalar),
            syn::SubLinkType::MultiexprSublink => Ok(Self::MultiExpression),
            syn::SubLinkType::ArraySublink => Ok(Self::Array),
            _ => AnalysisError::raise_unexpected_input("subquery kind"),
        }
    }
}

impl TryFromWithTokens<&syn::TypeName> for TypeName {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::TypeName,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let mut bounds = Vec::new();
        for bound in value.get_array_bounds().as_inner().unwrap_or_default() {
            let bound = required(bound.as_integer().get_ival(), "array bound")?;
            bounds.push(if bound < 0 { None } else { Some(bound) });
        }
        Ok(Self {
            name: Name::try_from(value.get_names())?,
            modifiers: Expr::try_collect_from_with_tokens(value.get_typmods(), tokens)?,
            array_bounds: bounds,
            set_of: value.get_setof(),
            percent_type: value.get_pct_type(),
            sqlite_name_snapshot: None,
            sqlite_parts: Vec::new(),
            sqlite_modifiers: None,
            location: source_span(value.get_location(), tokens),
        })
    }
}

#[cfg(test)]
mod test_type_name_conversion {
    use crate::{
        ast::{TryFromWithTokens, TypeName},
        syn::Opt,
        test_helpers::postgres_expression,
    };
    use ::sql_fun_core::IVec;

    #[test]
    fn preserves_modifiers_and_array_dimensions() {
        let node = postgres_expression("NULL::numeric(8, 2)[3][]")
            .as_type_cast()
            .get_type_name()
            .as_inner()
            .unwrap();
        let name = TypeName::try_from_with_tokens(&node, &IVec::default()).unwrap();
        assert_eq!(name.name.0, ["pg_catalog", "numeric"]);
        assert_eq!(name.array_bounds, [Some(3), None]);
        assert_eq!(name.modifiers.len(), 2);
        assert!(!name.set_of);
        assert!(!name.percent_type);
    }
}

fn source_span(location: i32, tokens: &IVec<syn::ScanToken>) -> Option<StringSpan> {
    if location < 0 {
        return None;
    }
    let mut span = None;
    let mut expect_name = true;
    for token in tokens {
        if token.get_start() < location
            || matches!(
                token.get_token().as_inner(),
                Some(syn::Token::SqlComment | syn::Token::CComment)
            )
        {
            continue;
        }
        if expect_name && token.is_ident() || !expect_name && token.is_dot() {
            let next = StringSpan::new(
                token.get_start() as usize,
                (token.get_end() - token.get_start()) as usize,
            );
            if let Some(span) = &mut span {
                StringSpan::extend(span, &next);
            } else {
                span = Some(next);
            }
            expect_name = !expect_name;
        } else {
            break;
        }
    }
    span
}

#[cfg(test)]
mod test_source_span {
    use crate::{PostgresDialect, ast::postgres::source_span};

    #[test]
    fn preserves_quoted_qualified_name_and_intervening_comment() -> testresult::TestResult {
        let sql = "select \"schema name\" /* source */ . \"function name\"(1)";
        let tokens = PostgresDialect::scan(sql)?;
        let span = source_span(7, &tokens).expect("function name span");
        assert_eq!(
            span.get_from(sql),
            Some("\"schema name\" /* source */ . \"function name\""),
        );
        assert!(source_span(-1, &tokens).is_none());
        Ok(())
    }
}

pub(super) fn anchored_token_span(
    location: i32,
    tokens: &IVec<syn::ScanToken>,
) -> Option<StringSpan> {
    if location < 0 {
        return None;
    }
    for token in tokens {
        if token.get_start() == location {
            return Some(StringSpan::new(
                location as usize,
                (token.get_end() - token.get_start()) as usize,
            ));
        }
    }
    None
}

// Keep absent parser anchors absent rather than guessing an expression location.
fn call_argument_span(node: &syn::Node, tokens: &IVec<syn::ScanToken>) -> Option<StringSpan> {
    if let Some(value) = node.as_column_ref().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_param_ref().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_func_call().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_a_expr().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_type_cast().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_a_array_expr().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_row_expr().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_case_expr().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    if let Some(value) = node.as_named_arg_expr().as_inner() {
        return anchored_token_span(value.get_location(), tokens);
    }
    None
}

#[cfg(test)]
mod test_call_argument_span {
    use crate::{
        PostgresDialect, ast::postgres::call_argument_span, test_helpers::postgres_expression,
    };

    #[rstest::rstest]
    #[case::column("column_name", Some("column_name"))]
    #[case::parameter("$1", Some("$1"))]
    #[case::call("f(1)", Some("f"))]
    #[case::operator("1 + 2", Some("+"))]
    #[case::cast("1::int", Some("::"))]
    #[case::array("ARRAY[1]", Some("ARRAY"))]
    #[case::row("ROW(1)", Some("ROW"))]
    #[case::case("CASE WHEN true THEN 1 END", Some("CASE"))]
    #[case::literal("42", None)]
    fn uses_parser_anchor(#[case] expression: &str, #[case] expected: Option<&str>) {
        let sql = format!("SELECT {expression}");
        let tokens = PostgresDialect::scan(&sql).unwrap();
        let node = postgres_expression(expression);
        let span = call_argument_span(&node, &tokens);
        let text = if let Some(span) = span {
            span.get_from(&sql)
        } else {
            None
        };
        assert_eq!(text, expected);
        assert!(super::anchored_token_span(-1, &tokens).is_none());
        assert!(super::anchored_token_span(sql.len() as i32, &tokens).is_none());
    }
}

impl TryFromWithTokens<&syn::FuncCall> for Call {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::FuncCall,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            sql_syntax: matches!(
                value.get_funcformat().as_inner(),
                Some(syn::CoercionForm::CoerceSqlSyntax)
            ),
            name: Name::try_from(value.get_funcname())?,
            kind: CallKind::ordinary(),
            within_order: Vec::new(),
            arguments: Expr::try_collect_from_with_tokens(value.get_args(), tokens)?,
            argument_locations: value
                .get_args()
                .as_inner()
                .unwrap_or_default()
                .into_iter()
                .map(|node| call_argument_span(&node, tokens))
                .collect(),
            star: value.get_agg_star(),
            distinct: value.get_agg_distinct(),
            variadic: value.get_func_variadic(),
            within_group: value.get_agg_within_group(),
            order: Order::try_collect_from_with_tokens(value.get_agg_order(), tokens)?,
            filter: Expr::try_from_with_tokens_opt(value.get_agg_filter(), tokens)?,
            over: value
                .get_over()
                .as_inner()
                .map(|window| Window::try_from_with_tokens(&window, tokens))
                .transpose()?,
            location: source_span(value.get_location(), tokens),
        })
    }
}

impl Call {
    fn special(name: &str, arguments: Vec<Expr>) -> Self {
        Self {
            sql_syntax: false,
            kind: CallKind::special(name),
            name: Name::local(name),
            arguments,
            argument_locations: Vec::new(),
            star: false,
            distinct: false,
            variadic: false,
            within_group: false,
            order: Vec::new(),
            filter: None,
            over: None,
            location: None,
            within_order: Vec::new(),
        }
    }
}

impl TryCollectFromWithTokens<syn::NodeListOpt> for Access {
    type Error = AnalysisError;
    fn try_collect_from_with_tokens(
        nodes: syn::NodeListOpt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Vec<Self>, Self::Error> {
        nodes
            .as_inner()
            .unwrap_or_default()
            .into_iter()
            .map(|node| Self::try_from_with_tokens(&node, tokens))
            .collect()
    }
}

impl TryFromWithTokens<&syn::AIndices> for Slice {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        indices: &syn::AIndices,
        tokens: &IVec<syn::ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            lower: Expr::try_from_with_tokens_opt(indices.get_lidx(), tokens)?,
            upper: Expr::try_from_with_tokens_opt(indices.get_uidx(), tokens)?,
        })
    }
}

impl TryFromWithTokens<&syn::Node> for Access {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        node: &syn::Node,
        tokens: &IVec<syn::ScanToken>,
    ) -> Result<Self, Self::Error> {
        if let Some(indices) = node.as_a_indices().as_inner() {
            if indices.get_is_slice() {
                Ok(Self::Slice(Slice::try_from_with_tokens(&indices, tokens)?))
            } else {
                Ok(Self::Index(Expr::try_from_with_tokens(
                    &indices.get_uidx(),
                    tokens,
                )?))
            }
        } else if node.is_a_star() {
            Ok(Self::Star)
        } else {
            Ok(Self::Field(required(
                node.as_string().get_sval(),
                "field name",
            )?))
        }
    }
}

#[cfg(test)]
mod test_access_conversion {
    use crate::{
        ast::{Access, TryFromWithTokens},
        syn::{ListOpt, Node},
        test_helpers::postgres_expression,
    };
    use ::sql_fun_core::IVec;

    #[rstest::rstest]
    #[case::closed("(items)[1:3]", true, true)]
    #[case::open_lower("(items)[:3]", false, true)]
    #[case::open_upper("(items)[1:]", true, false)]
    #[case::open_both("(items)[:]", false, false)]
    fn preserves_slice_bounds(#[case] sql: &str, #[case] lower: bool, #[case] upper: bool) {
        let node = postgres_expression(sql)
            .as_a_indirection()
            .get_indirection()
            .get(0);
        let Access::Slice(slice) = Access::try_from_with_tokens(&node, &IVec::default()).unwrap()
        else {
            panic!("slice")
        };
        assert_eq!(slice.lower.is_some(), lower);
        assert_eq!(slice.upper.is_some(), upper);
    }

    #[test]
    fn preserves_index_expression() {
        let node = postgres_expression("(items)[2]")
            .as_a_indirection()
            .get_indirection()
            .get(0);
        let access = Access::try_from_with_tokens(&node, &IVec::default()).unwrap();
        assert!(matches!(
            access,
            Access::Index(crate::ast::Expr::Literal(crate::ast::Literal::Integer(2)))
        ));
    }

    #[test]
    fn preserves_field_name() {
        let node = postgres_expression("(item).field")
            .as_a_indirection()
            .get_indirection()
            .get(0);
        let Access::Field(name) = Access::try_from_with_tokens(&node, &IVec::default()).unwrap()
        else {
            panic!("field access")
        };
        assert_eq!(name, "field");
    }

    #[test]
    fn preserves_star() {
        let node = postgres_expression("(item).*")
            .as_a_indirection()
            .get_indirection()
            .get(0);
        assert!(matches!(
            Access::try_from_with_tokens(&node, &IVec::default()).unwrap(),
            Access::Star
        ));
    }

    #[test]
    fn rejects_invalid_field() {
        assert!(Access::try_from_with_tokens(&Node::none(), &IVec::default()).is_err());
    }
}

impl TryFrom<&syn::SqlValueFunction> for SqlValue {
    type Error = AnalysisError;

    fn try_from(value: &syn::SqlValueFunction) -> Result<Self, Self::Error> {
        let (name, precision) = match required(value.get_op().as_inner(), "SQL value")? {
            syn::SqlValueFunctionOp::SvfopCurrentDate => ("current_date", false),
            syn::SqlValueFunctionOp::SvfopCurrentTime => ("current_time", false),
            syn::SqlValueFunctionOp::SvfopCurrentTimeN => ("current_time", true),
            syn::SqlValueFunctionOp::SvfopCurrentTimestamp => ("current_timestamp", false),
            syn::SqlValueFunctionOp::SvfopCurrentTimestampN => ("current_timestamp", true),
            syn::SqlValueFunctionOp::SvfopLocaltime => ("localtime", false),
            syn::SqlValueFunctionOp::SvfopLocaltimeN => ("localtime", true),
            syn::SqlValueFunctionOp::SvfopLocaltimestamp => ("localtimestamp", false),
            syn::SqlValueFunctionOp::SvfopLocaltimestampN => ("localtimestamp", true),
            syn::SqlValueFunctionOp::SvfopCurrentRole => ("current_role", false),
            syn::SqlValueFunctionOp::SvfopCurrentUser => ("current_user", false),
            syn::SqlValueFunctionOp::SvfopUser => ("user", false),
            syn::SqlValueFunctionOp::SvfopSessionUser => ("session_user", false),
            syn::SqlValueFunctionOp::SvfopCurrentCatalog => ("current_catalog", false),
            syn::SqlValueFunctionOp::SvfopCurrentSchema => ("current_schema", false),
            _ => return AnalysisError::raise_unexpected_input("SQL value"),
        };
        Ok(Self {
            name: name.to_owned(),
            precision: if precision {
                Some(value.get_typmod())
            } else {
                None
            },
        })
    }
}

#[cfg(test)]
mod test_sql_value_conversion {
    use crate::{ast::SqlValue, syn::Opt, test_helpers::postgres_expression};

    #[rstest::rstest]
    #[case("current_date", "current_date", None)]
    #[case("current_time", "current_time", None)]
    #[case("current_time(2)", "current_time", Some(2))]
    #[case("current_timestamp", "current_timestamp", None)]
    #[case("current_timestamp(3)", "current_timestamp", Some(3))]
    #[case("localtime", "localtime", None)]
    #[case("localtime(0)", "localtime", Some(0))]
    #[case("localtimestamp", "localtimestamp", None)]
    #[case("localtimestamp(6)", "localtimestamp", Some(6))]
    #[case("current_role", "current_role", None)]
    #[case("current_user", "current_user", None)]
    #[case("user", "user", None)]
    #[case("session_user", "session_user", None)]
    #[case("current_catalog", "current_catalog", None)]
    #[case("current_schema", "current_schema", None)]
    fn preserves_name_and_explicit_precision(
        #[case] sql: &str,
        #[case] name: &str,
        #[case] precision: Option<i32>,
    ) {
        let node = postgres_expression(sql)
            .as_sqlvalue_function()
            .as_inner()
            .unwrap();
        let value = SqlValue::try_from(&node).unwrap();
        assert_eq!(value.name, name);
        assert_eq!(value.precision, precision);
    }
}

impl From<&syn::Node> for Option<Literal> {
    fn from(node: &syn::Node) -> Self {
        if let Some(value) = node.as_string().get_sval() {
            Some(Literal::String(value))
        } else if let Some(value) = node.as_integer().get_ival() {
            Some(Literal::Integer(value))
        } else if let Some(value) = node.as_float().get_fval() {
            Some(Literal::Numeric(value))
        } else {
            node.as_boolean().get_boolval().map(Literal::Boolean)
        }
    }
}

impl TryFromWithTokens<&syn::CaseExpr> for Expr {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        case: &syn::CaseExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let mut arms = Vec::new();
        for arm in case.get_args().as_inner().unwrap_or_default() {
            let arm = required(arm.as_case_when().as_inner(), "case arm")?;
            arms.push(CaseArm {
                condition: Self::try_from_with_tokens(&arm.get_expr(), tokens)?,
                result: Self::try_from_with_tokens(&arm.get_result(), tokens)?,
            });
        }
        Ok(Self::Case(Box::new(Case {
            argument: Self::try_from_with_tokens_opt(case.get_arg(), tokens)?,
            arms,
            otherwise: Self::try_from_with_tokens_opt(case.get_defresult(), tokens)?,
        })))
    }
}

impl TryFromWithTokens<&syn::CoalesceExpr> for Expr {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::CoalesceExpr,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        Ok(Self::Call(Box::new(Call::special(
            "coalesce",
            Self::try_collect_from_with_tokens(value.get_args(), tokens)?,
        ))))
    }
}

impl From<&syn::AExprKind> for ::sql_fun_core::analysis_problem::AExprKind {
    fn from(value: &syn::AExprKind) -> Self {
        use crate::syn::AExprKind as Kind;
        let description = match value {
            Kind::AexprOp => "operator",
            Kind::AexprOpAny => "ANY comparison",
            Kind::AexprOpAll => "ALL comparison",
            Kind::AexprDistinct => "IS DISTINCT FROM",
            Kind::AexprNotDistinct => "IS NOT DISTINCT FROM",
            Kind::AexprNullif => "NULLIF",
            Kind::AexprIn => "IN",
            Kind::AexprLike => "LIKE",
            Kind::AexprIlike => "ILIKE",
            Kind::AexprSimilar => "SIMILAR TO",
            Kind::AexprBetween => "BETWEEN",
            Kind::AexprNotBetween => "NOT BETWEEN",
            Kind::AexprBetweenSym => "BETWEEN SYMMETRIC",
            Kind::AexprNotBetweenSym => "NOT BETWEEN SYMMETRIC",
            Kind::Undefined => "unrecognized operator expression",
            Kind::OptionNone => "unspecified operator expression",
        };
        Self::new(description)
    }
}
impl From<syn::AExprKind> for ::sql_fun_core::analysis_problem::AExprKind {
    fn from(value: syn::AExprKind) -> Self {
        Self::from(&value)
    }
}
impl From<&syn::TypeName> for ::sql_fun_core::analysis_problem::TypeName {
    fn from(value: &syn::TypeName) -> Self {
        Self::new(&value.full_name().to_string())
    }
}
