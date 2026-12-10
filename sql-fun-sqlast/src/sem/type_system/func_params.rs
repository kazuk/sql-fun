mod bind_result;
mod in_out_param;
mod in_param;
mod out_param;
mod table_param;
mod variadic_param;

pub use self::bind_result::ParameterBindResult;
use self::{
    in_out_param::FunctionParamInOut, in_param::FunctionParamIn, out_param::FunctionParamOut,
    table_param::FunctionParamTable, variadic_param::FunctionParamVariadic,
};
use crate::{
    ast::ddl::{FunctionParameter as AstFunctionParameter, ParameterMode as AstParameterMode},
    context::BaseParseContext,
    names::{FullName, LocalName, TableName},
    sem::{
        AnalysisError, ColumnCollection, ParseContext, ScalarAnalysisContext, SemScalarExpr,
        TypeReference,
        create_comp_type::CompositeFieldDefinition,
        traversal::SemanticVisitor,
        type_system::{
            ArgumentBindingCollection, CommonInferContext, SimpleInferContext, SimpleInferResult,
            TypeError,
        },
    },
};
use ::sql_fun_core::IVec;

// Output declarations share the named, resolved field contract used by OUT.
fn output_field_definition(
    name: Option<&String>,
    param_type: Option<&TypeReference>,
) -> Option<CompositeFieldDefinition> {
    let name = name?;
    let param_type = param_type?;
    Some(CompositeFieldDefinition::new(
        name,
        &Some(param_type.clone()),
        &Some(false),
    ))
}

pub trait FunctionParameterTrait: std::fmt::Display
where
    Self: Sized,
{
    fn name(&self) -> Option<&String>;
    fn param_type(&self) -> Option<&TypeReference>;
    fn default_expr(&self) -> Option<&SemScalarExpr>;
    fn is_input_param(&self) -> bool;

    fn bind_arg(
        &self,
        arg_types: &mut ArgumentBindingCollection,
    ) -> Result<ParameterBindResult, TypeError>;

    fn apply_simple_infer_result(&mut self, simple_infer_result: &SimpleInferResult);
    fn apply_common_infer_result(&mut self, common_infer_result: &TypeReference);
}

/// function parameter type
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FunctionParam {
    /// Input parameter
    In(FunctionParamIn),
    /// output parameter
    Out(FunctionParamOut),
    /// input output parameter
    InOut(FunctionParamInOut),
    /// variadic parameter
    Variadic(FunctionParamVariadic),
    /// table parameter
    Table(FunctionParamTable),
}

impl std::fmt::Display for FunctionParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::In(function_param_in) => write!(f, "{function_param_in}"),
            Self::Out(function_param_out) => write!(f, "{function_param_out}"),
            Self::InOut(function_param_in_out) => write!(f, "{function_param_in_out}"),
            Self::Variadic(function_param_variadic) => {
                write!(f, "{function_param_variadic}")
            }
            Self::Table(function_param_table) => write!(f, "{function_param_table}"),
        }
    }
}

#[cfg(test)]
mod test_function_param_display {
    use crate::sem::FunctionParam;

    #[rstest::rstest]
    fn test_function_param_display() {
        assert_eq!(
            format!(
                "{}",
                FunctionParam::new_input_param(&Some("para".to_string()), &None, &None)
            ),
            "input parameter para:(no-type)"
        )
    }
}

impl FunctionParam {
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(reference) = self.get_type() {
            visitor.schema_type(reference)?;
        }
        if let Some(expression) = self.default_expression() {
            expression.visit(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        match self {
            Self::In(value) => value.rename_relation(old, new),
            Self::Out(value) => value.rename_relation(old, new),
            Self::InOut(value) => value.rename_relation(old, new),
            Self::Variadic(value) => value.rename_relation(old, new),
            Self::Table(value) => value.rename_relation(old, new),
        }
    }

    pub(super) fn replace_type(&mut self, ty: Option<TypeReference>) {
        match self {
            Self::In(value) => value.replace_type(ty),
            Self::Out(value) => value.replace_type(ty),
            Self::InOut(value) => value.replace_type(ty),
            Self::Variadic(value) => value.replace_type(ty),
            Self::Table(value) => value.replace_type(ty),
        }
    }

    pub(crate) fn name(&self) -> Option<&String> {
        match self {
            Self::In(p) => p.name(),
            Self::Out(p) => p.name(),
            Self::InOut(p) => p.name(),
            Self::Variadic(p) => p.name(),
            Self::Table(p) => p.name(),
        }
    }
    /// Retained default expression for this declared parameter.
    pub fn default_expression(&self) -> Option<&SemScalarExpr> {
        match self {
            Self::In(p) => p.default_expr(),
            Self::Out(p) => p.default_expr(),
            Self::InOut(p) => p.default_expr(),
            Self::Variadic(p) => p.default_expr(),
            Self::Table(p) => p.default_expr(),
        }
    }

    pub(crate) const fn is_variadic(&self) -> bool {
        matches!(self, Self::Variadic(_))
    }

    // PostgreSQL's variadic "any" accepts each argument independently. It is
    // neither a real cast target nor an array-polymorphic placeholder.
    pub(crate) fn accepts_any_type(&self) -> bool {
        self.is_variadic() && self.get_type() == Some(&TypeReference::from_master_type_name("any"))
    }

    pub(crate) fn call_argument_type(&self) -> Option<TypeReference> {
        let ty = self.get_type()?;
        if self.is_variadic() && ty.is_array() == Some(true) {
            Some(ty.element_type())
        } else {
            Some(ty.clone())
        }
    }

    pub(crate) fn identity_argument(&self) -> Option<Option<TypeReference>> {
        if self.participates_in_identity() {
            Some(self.get_type().cloned())
        } else {
            None
        }
    }

    pub(super) const fn participates_in_identity(&self) -> bool {
        matches!(self, Self::In(_) | Self::InOut(_) | Self::Variadic(_))
    }

    pub(crate) fn is_input(&self) -> bool {
        match self {
            Self::In(parameter) => parameter.is_input_param(),
            Self::InOut(parameter) => parameter.is_input_param(),
            Self::Variadic(parameter) => parameter.is_input_param(),
            Self::Out(parameter) => parameter.is_input_param(),
            Self::Table(parameter) => parameter.is_input_param(),
        }
    }

    pub(crate) const fn is_output(&self) -> bool {
        matches!(self, Self::Out(_) | Self::InOut(_) | Self::Table(_))
    }

    pub(crate) fn new_in_out_param(
        name: &Option<String>,
        param_type: &Option<TypeReference>,
        default: &Option<SemScalarExpr>,
    ) -> Self {
        Self::InOut(FunctionParamInOut::new(
            name.as_ref(),
            param_type.as_ref(),
            default.as_ref(),
        ))
    }

    pub(crate) fn new_table_param(
        name: &Option<String>,
        param_type: &Option<TypeReference>,
    ) -> Self {
        Self::Table(FunctionParamTable::new(name.as_ref(), param_type.as_ref()))
    }
    /// get a type
    #[must_use]
    pub fn get_type(&self) -> Option<&TypeReference> {
        match self {
            Self::In(v) => v.param_type(),
            Self::Out(v) => v.param_type(),
            Self::InOut(v) => v.param_type(),
            Self::Variadic(v) => v.param_type(),
            Self::Table(v) => v.param_type(),
        }
    }

    /// append returning column to column collecttion
    pub fn append_returning_column(&self, column_collection: &mut ColumnCollection) {
        match self {
            Self::Out(p) => p.append_returning_column(column_collection),
            Self::InOut(p) => p.append_returning_column(column_collection),
            Self::Table(p) => p.append_returning_column(column_collection),
            _ => {}
        }
    }

    /// bind argument to function parameter
    ///
    /// # Errors
    ///
    /// Propagates [`TypeError`] when binding fails.
    #[expect(rustdoc::private_intra_doc_links)]
    pub fn bind_arg(
        &self,
        arg_types: &mut ArgumentBindingCollection,
    ) -> Result<ParameterBindResult, TypeError> {
        match self {
            Self::In(function_param_in) => function_param_in.bind_arg(arg_types),
            Self::Out(function_param_out) => function_param_out.bind_arg(arg_types),
            Self::InOut(function_param_in_out) => function_param_in_out.bind_arg(arg_types),
            Self::Variadic(function_param_variadic) => function_param_variadic.bind_arg(arg_types),
            Self::Table(function_param_table) => function_param_table.bind_arg(arg_types),
        }
    }

    /// collect simple infer parameters
    ///
    /// # Errors
    ///
    /// Returns [`TypeError`] if inferring argument types fails.
    #[expect(rustdoc::private_intra_doc_links)]
    pub fn collect_simple(
        &self,
        context: &mut SimpleInferContext,
        catalog: &impl BaseParseContext,
        bind: &ParameterBindResult,
    ) -> Result<(), TypeError> {
        match self {
            Self::In(p) => context.collect(p, bind, catalog),
            Self::Out(p) => context.collect(p, bind, catalog),
            Self::InOut(p) => context.collect(p, bind, catalog),
            Self::Variadic(p) => context.collect(p, bind, catalog),
            Self::Table(p) => context.collect(p, bind, catalog),
        }
    }

    /// collect common infer parameters
    ///
    /// # Errors
    ///
    /// Returns [`TypeError`] if type inference fails.
    #[expect(rustdoc::private_intra_doc_links)]
    pub fn collect_common(
        &self,
        context: &mut CommonInferContext,
        catalog: &impl BaseParseContext,
        bind: &ParameterBindResult,
    ) -> Result<(), TypeError> {
        match self {
            Self::In(p) => context.collect(p, bind, catalog),
            Self::Out(p) => context.collect(p, bind, catalog),
            Self::InOut(p) => context.collect(p, bind, catalog),
            Self::Variadic(p) => context.collect(p, bind, catalog),
            Self::Table(p) => context.collect(p, bind, catalog),
        }
    }

    /// apply simple infer result
    pub fn apply_simple_infer_result(&mut self, simple_infer_result: &SimpleInferResult) {
        match self {
            Self::In(p) => p.apply_simple_infer_result(simple_infer_result),
            Self::Out(p) => p.apply_simple_infer_result(simple_infer_result),
            Self::InOut(p) => p.apply_simple_infer_result(simple_infer_result),
            Self::Variadic(p) => p.apply_simple_infer_result(simple_infer_result),
            Self::Table(p) => p.apply_simple_infer_result(simple_infer_result),
        }
    }

    /// apply common infer result
    pub fn apply_common_infer_result(&mut self, common_infer_result: &TypeReference) {
        match self {
            Self::In(p) => p.apply_common_infer_result(common_infer_result),
            Self::Out(p) => p.apply_common_infer_result(common_infer_result),
            Self::InOut(p) => p.apply_common_infer_result(common_infer_result),
            Self::Variadic(p) => p.apply_common_infer_result(common_infer_result),
            Self::Table(p) => p.apply_common_infer_result(common_infer_result),
        }
    }

    /// get composite type field definition for this parameter
    #[must_use]
    pub fn field_definition(&self) -> Option<CompositeFieldDefinition> {
        match self {
            Self::Out(p) => p.composite_field_definition(),
            Self::InOut(p) => p.composite_field_definition(),
            Self::Table(p) => p.composite_field_definition(),
            _ => None,
        }
    }

    /// tests implicit cast is available
    ///
    /// # Errors
    ///
    /// Returns [`TypeError`] when an implicit cast cannot be resolved.
    #[expect(rustdoc::private_intra_doc_links)]
    pub fn test_castability_one<TParseContext>(
        &self,
        context: &TParseContext,
        source_type: &Option<TypeReference>,
    ) -> Result<i32, TypeError>
    where
        TParseContext: ParseContext,
    {
        self.castability_one_from_catalog(context, source_type)
    }

    pub(crate) fn castability_one_from_catalog<TCatalog: ParseContext>(
        &self,
        context: &TCatalog,
        source_type: &Option<TypeReference>,
    ) -> Result<i32, TypeError> {
        if let Some(source_type) = source_type
            && let Some(target_type) = self.get_type()
        {
            if let Some(cast) = source_type.implicit_match_context(target_type, context) {
                Ok(cast.overload_priority_score())
            } else {
                TypeError::implicit_cast_not_found(
                    &source_type.to_string(),
                    &target_type.to_string(),
                )?;
                #[allow(
                    unreachable_code,
                    reason = "Rust 1.100 recognizes the preceding Infallible result"
                )]
                TypeError::never()
            }
        } else {
            Ok(0)
        }
    }

    /// tests implicit cast is available for variadic arguments
    ///
    /// # Errors
    ///
    /// Returns [`TypeError`] when any argument cannot be implicitly cast.
    #[expect(rustdoc::private_intra_doc_links)]
    pub fn test_castability_variadic<TParseContext>(
        &self,
        context: &TParseContext,
        source_types: &IVec<Option<TypeReference>>,
    ) -> Result<i32, TypeError>
    where
        TParseContext: ParseContext,
    {
        self.castability_variadic_from_catalog(context, source_types)
    }

    pub(crate) fn castability_variadic_from_catalog<TCatalog: ParseContext>(
        &self,
        context: &TCatalog,
        source_types: &IVec<Option<TypeReference>>,
    ) -> Result<i32, TypeError> {
        if self.accepts_any_type() {
            return Ok(0);
        }
        if let Some(target_type) = self.get_type() {
            let mut scores: Vec<i32> = Vec::new();
            #[expect(clippy::manual_flatten)]
            for source_type in source_types {
                if let Some(st) = source_type {
                    if let Some(cast) = st.implicit_match_context(target_type, context) {
                        scores.push(cast.overload_priority_score());
                    } else {
                        TypeError::implicit_cast_not_found(
                            &format!("{st}"),
                            &format!("{target_type}"),
                        )?;
                        #[allow(
                            unreachable_code,
                            reason = "Rust 1.100 recognizes the preceding Infallible result"
                        )]
                        TypeError::never()
                    }
                }
            }
            Ok(scores.into_iter().min().unwrap_or(0))
        } else {
            Ok(0)
        }
    }
}

#[cfg(test)]
mod test_variadic_any_castability {
    use crate::{
        sem::{FunctionParam, PgBuiltInType, TypeReference},
        test_helpers::TestParseContext,
    };

    #[test]
    fn heterogeneous_arguments_need_no_catalog_cast_or_exact_credit() {
        let parameter = FunctionParam::new_variadig_param(
            &None,
            &Some(TypeReference::from_master_type_name("any")),
        );
        let arguments = vec![
            Some(PgBuiltInType::int4()),
            Some(PgBuiltInType::bool()),
            Some(PgBuiltInType::int4().array_type()),
            None,
        ]
        .into();
        assert_eq!(
            parameter
                .test_castability_variadic(&TestParseContext::default(), &arguments)
                .unwrap(),
            0
        );
    }
}

// Analysis owned by the semantic definitions in this module.

impl FunctionParam {
    #[cfg(test)]
    pub(crate) fn from_ast_and_report<TContext: ParseContext>(
        ast: &AstFunctionParameter,
        mut context: TContext,
    ) -> Result<(Self, TContext), AnalysisError> {
        context.begin_parameter_type_analysis();
        let result = Self::from_ast(ast, &mut context);
        let parameter = context.finish_analysis(result)?;
        Ok((parameter, context))
    }
}

#[cfg(test)]
mod test_function_parameter_modes {
    use testresult::TestResult;

    use crate::{
        ast::ddl::ParameterMode,
        names::{FullName, LocalName, SchemaName},
        sem::{FunctionParam, TypeDefinition},
        test_helpers::{TestParseContext, function_syntax::parameter, test_context},
    };

    #[rstest::rstest]
    #[case(ParameterMode::In)]
    #[case(ParameterMode::Out)]
    #[case(ParameterMode::InOut)]
    #[case(ParameterMode::Variadic)]
    #[case(ParameterMode::Table)]
    fn test_analyze(mut test_context: TestParseContext, #[case] mode: ParameterMode) -> TestResult {
        test_context.set_get_search_path_result(&[
            SchemaName::from("public"),
            SchemaName::from("pg_catalog"),
        ]);
        let int4_name = FullName::new(
            &None,
            &Some(SchemaName::from("pg_catalog")),
            &LocalName::from("int4"),
        );
        let int4_type = TypeDefinition::builtin(&int4_name, None);
        test_context.set_get_type_impl_result(&int4_name, &int4_type);
        let func_param = parameter("param", mode);
        FunctionParam::from_ast_and_report(&func_param, test_context)?;
        Ok(())
    }
}

#[cfg(test)]
mod test_function_param_analyze_as_column_definition {
    use testresult::TestResult;

    use crate::{
        ast::ddl::ParameterMode,
        names::ColumnName,
        names::{FullName, LocalName, SchemaName},
        sem::{ColumnCollection, FunctionParam, TypeDefinition},
        test_helpers::{TestParseContext, function_syntax::parameter, test_context},
    };

    #[rstest::rstest]
    fn test_analyze_as_column_definition(mut test_context: TestParseContext) -> TestResult {
        test_context.set_get_search_path_result(&[
            SchemaName::from("public"),
            SchemaName::from("pg_catalog"),
        ]);
        let int4_name = FullName::new(
            &None,
            &Some(SchemaName::from("pg_catalog")),
            &LocalName::from("int4"),
        );
        let int4_type = TypeDefinition::builtin(&int4_name, None);
        test_context.set_get_type_impl_result(&int4_name, &int4_type);
        let func_param = parameter("param", ParameterMode::Out);
        let (func_param, _) = FunctionParam::from_ast_and_report(&func_param, test_context)?;
        let mut columns = ColumnCollection::new(Vec::new());
        func_param.append_returning_column(&mut columns);
        let _column_def = columns
            .get_column_def(&ColumnName::from("param"))
            .expect("output column");
        assert!(matches!(func_param, FunctionParam::Out(_)));
        Ok(())
    }
}

impl FunctionParam {
    pub(crate) fn from_ast(
        ast: &AstFunctionParameter,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        LocalName::from(ast.name()).lint_identifier_length(context)?;
        let name = Some(ast.name().clone());
        let type_name = ast.type_name();
        let param_type = if type_name.percent_type() {
            TypeReference::from_percent_type(type_name, context)?
        } else {
            let name = FullName::from_ast_name(type_name.name())?;
            let array = !type_name.array_bounds().is_empty();
            context.resolve_signature_type(&name, array, true)
        };
        let default = ast
            .default()
            .as_ref()
            .map(|expr| {
                SemScalarExpr::from_ast_in(expr, context, &ScalarAnalysisContext::default())
            })
            .transpose()?;
        Ok(Self::from_ast_mode(
            &ast.mode(),
            &name,
            &param_type,
            &default,
        ))
    }
}

impl FunctionParam {
    pub(crate) fn from_ast_mode(
        ast: &AstParameterMode,
        name: &Option<String>,
        param_type: &Option<TypeReference>,
        default: &Option<SemScalarExpr>,
    ) -> Self {
        match ast {
            AstParameterMode::In => Self::new_input_param(name, param_type, default),
            AstParameterMode::Out => Self::new_output_param(name, param_type),
            AstParameterMode::InOut => Self::new_in_out_param(name, param_type, default),
            AstParameterMode::Variadic => Self::new_variadig_param(name, param_type),
            AstParameterMode::Table => Self::new_table_param(name, param_type),
        }
    }
}
