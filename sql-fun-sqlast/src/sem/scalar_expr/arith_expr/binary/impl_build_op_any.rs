use crate::sem::CommonType;
use crate::sem::OperatorLookupService;
use crate::{
    names::OperatorName,
    sem::{
        AnalysisError, ParseContext, PgBuiltInType, SemScalarExpr,
        scalar_expr::arith_expr::{
            AnyBinaryCallSite, UndefinedOperatorAnyCallSite, binary::BinaryCastCandidate,
        },
    },
};

impl super::ArithExpr {
    /// create a instance
    pub fn build_op_any<TParseContext>(
        mut context: TParseContext,
        name: &OperatorName,
        lexpr: Option<SemScalarExpr>,
        rexpr: Option<SemScalarExpr>,
    ) -> Result<(SemScalarExpr, TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let (value, _) = Self::build_op_any_resolved(&mut context, name, lexpr, rexpr)?;
        Ok((value, context))
    }
}

#[cfg(test)]
mod test_build_op_any {
    use crate::{
        ast::Dialect,
        names::OperatorName,
        parse_statements,
        sem::{
            ArithExpr, BinaryOperatorDefinition, CastContext, CastDefinition, OperatorDefinition,
            PgBuiltInType, SemAst, SemScalarExpr, TypeDefinition, TypeReference,
            scalar_expr::{ArrayExpr, ScalarConstExpr},
        },
        test_helpers::{
            TestParseContext, create_cache_context, quantified, quantified_any as test_helpers,
        },
    };

    #[rstest::rstest]
    #[case::exact(false, false)]
    #[case::implicit(true, false)]
    #[case::ambiguous(false, true)]
    fn element_overloads_and_array_coercions(
        #[case] coercion: bool,
        #[case] ambiguous: bool,
    ) -> testresult::TestResult {
        let mut context = TestParseContext::default();
        let source = PgBuiltInType::int4();
        let target = if coercion || ambiguous {
            PgBuiltInType::int8()
        } else {
            source.clone()
        };
        context.setup_type(source.clone());
        context.set_get_implicit_cast_result(
            &source,
            &target,
            Some(CastDefinition::new(if coercion || ambiguous {
                CastContext::implicit()
            } else {
                CastContext::no_conversion()
            })),
        );
        let name = OperatorName::new("=");
        let operator =
            BinaryOperatorDefinition::new(&source, &target, &PgBuiltInType::bool(), true);
        let definitions = if ambiguous {
            let alternate = PgBuiltInType::numeric();
            context.set_get_implicit_cast_result(
                &source,
                &alternate,
                Some(CastDefinition::new(CastContext::implicit())),
            );
            vec![
                operator,
                BinaryOperatorDefinition::new(&source, &alternate, &PgBuiltInType::bool(), true),
            ]
        } else {
            vec![operator]
        };
        context.set_get_operator_op_result(
            &name,
            true,
            true,
            Some(&OperatorDefinition::binary(&definitions)),
        );
        let left = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let right = ArrayExpr::resolve(
            &mut context,
            std::slice::from_ref(&left),
            Some(&source.array_type()),
        )?;
        let (value, context) =
            ArithExpr::build_op_any(context, &name, Some(left), Some(right.clone()))?;
        if ambiguous {
            assert!(context.has_reported_problem("binary_operator_overload_ambiguous"));
            assert_eq!(value.get_type(), None);
            let encoded = ::serde_json::to_value(value)?;
            assert_eq!(
                encoded["Arith"]["UndefinedOperatorAny"]["rarg"],
                ::serde_json::to_value(right)?
            );
        } else {
            assert!(context.reported_problems().is_empty());
            assert_eq!(value.get_type(), Some(PgBuiltInType::bool()));
            let encoded = ::serde_json::to_value(value)?;
            let encoded_right = &encoded["Arith"]["OpAnyBinary"]["right_arg"];
            if coercion {
                assert_eq!(
                    encoded_right["ImplicitCast"]["cast_target"],
                    ::serde_json::to_value(target.array_type())?
                );
                assert_eq!(
                    encoded_right["ImplicitCast"]["value"],
                    ::serde_json::to_value(&right)?
                );
            } else {
                assert_eq!(encoded_right, &::serde_json::to_value(right)?);
            }
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::direct("amount_array", false)]
    #[case::chain("amount_array_chain", false)]
    #[case::coercion("amount_array_chain", true)]
    #[case::array_of_domains("amount[]", false)]
    fn array_domains_use_element_operator_and_retain_source(
        #[case] domain: &str,
        #[case] coercion: bool,
    ) -> testresult::TestResult {
        let mut context = quantified::domains();
        let target = if domain == "amount[]" {
            "public.amount".parse::<TypeReference>()?
        } else if coercion {
            PgBuiltInType::int8()
        } else {
            PgBuiltInType::int4()
        };
        context.set_get_implicit_cast_result(
            &target,
            &target,
            Some(CastDefinition::new(CastContext::no_conversion())),
        );
        if coercion {
            context.set_get_implicit_cast_result(
                &PgBuiltInType::int4(),
                &target,
                Some(CastDefinition::new(CastContext::implicit())),
            );
        }
        let operator = BinaryOperatorDefinition::new(
            &PgBuiltInType::int4(),
            &target,
            &PgBuiltInType::bool(),
            true,
        );
        let name = OperatorName::new("=");
        context.set_get_operator_op_result(
            &name,
            true,
            true,
            Some(&OperatorDefinition::binary(std::slice::from_ref(&operator))),
        );
        let left = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let right = SemScalarExpr::wrap_implicit_cast(
            &format!("public.{domain}").parse::<TypeReference>()?,
            &ScalarConstExpr::null(),
        );
        let (value, context) =
            ArithExpr::build_op_any(context, &name, Some(left.clone()), Some(right.clone()))?;
        assert!(
            context.reported_problems().is_empty(),
            "{:?}",
            context.reported_problems()
        );
        assert_eq!(value.get_type(), Some(PgBuiltInType::bool()));
        let encoded = ::serde_json::to_value(value)?;
        let call = &encoded["Arith"]["OpAnyBinary"];
        assert_eq!(call["operator_def"], ::serde_json::to_value(operator)?);
        assert_eq!(call["left_arg"], ::serde_json::to_value(left)?);
        if coercion {
            assert_eq!(
                call["right_arg"]["ImplicitCast"]["cast_target"],
                ::serde_json::to_value(target.array_type())?
            );
            assert_eq!(
                call["right_arg"]["ImplicitCast"]["value"],
                ::serde_json::to_value(right)?
            );
        } else {
            assert_eq!(call["right_arg"], ::serde_json::to_value(right)?);
        }
        Ok(())
    }

    #[rstest::rstest]
    #[case::direct("1 = ANY(NULL::amount_array)", "public.amount_array", None)]
    #[case::chain("1 = ANY(NULL::amount_array_chain)", "public.amount_array_chain", None)]
    #[case::nonnull(
        "1 = ANY(ARRAY[1]::amount_array_chain)",
        "public.amount_array_chain",
        None
    )]
    #[case::ordinary("1 = ANY(NULL::integer[])", "pg_catalog.int4[]", None)]
    #[case::non_array("1 = ANY(NULL::amount)", "public.amount", Some("require_array"))]
    #[case::incompatible(
        "true = ANY(NULL::amount_array)",
        "public.amount_array",
        Some("binary_operator_overload_resolution_failed")
    )]
    fn ddl_domains_resolve_through_shared_context(
        #[case] expression: &str,
        #[case] right_type: &str,
        #[case] failure: Option<&str>,
    ) -> testresult::TestResult {
        let mut cache_context = create_cache_context();
        let context = test_helpers::schema()?;
        let analyzed = SemAst::from_ast(
            &parse_statements(&format!("SELECT {expression}"), Dialect::postgres())
                .next()
                .unwrap()?,
            context,
            &mut cache_context,
        )?;
        let select = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let column = select.result_columns().get_column_at(0).unwrap();
        let value = column.expression().unwrap();
        assert!(value.operator_binding().unwrap().resolution().is_resolved());
        let (retained_right, operator) = match value {
            SemScalarExpr::Arith(ArithExpr::UndefinedOperatorAny(call)) => {
                (call.operands().1, None)
            }
            SemScalarExpr::Arith(ArithExpr::OpAnyBinary(call)) => {
                (call.operands().1, Some(call.operator_for_test()))
            }
            _ => panic!("expected a quantified operator with retained operands"),
        };
        let expected_type = right_type.parse::<TypeReference>()?;
        assert!(
            retained_right
                .get_type()
                .is_some_and(|ty| ty.same_catalog_type(&expected_type, analyzed.context()))
        );
        if let Some(code) = failure {
            assert!(
                analyzed
                    .context()
                    .problems()
                    .iter()
                    .any(|problem| problem.code() == code),
                "{:?}",
                analyzed.context().problems()
            );
            assert!(
                analyzed
                    .context()
                    .problems()
                    .iter()
                    .any(|problem| problem.code() == "undefined_operator")
            );
            assert_eq!(column.col_type(), &None);
            assert!(operator.is_none());
        } else {
            assert!(
                analyzed.context().problems().is_empty(),
                "{:?}",
                analyzed.context().problems()
            );
            let context = analyzed.context();
            let operator = operator.expect("selected operator");
            assert!(
                operator
                    .left_arg_type()
                    .same_catalog_type(&PgBuiltInType::int4(), context)
            );
            assert!(
                operator
                    .right_arg_type()
                    .same_catalog_type(&PgBuiltInType::int4(), context)
            );
            assert!(
                operator
                    .get_return_type()
                    .same_catalog_type(&PgBuiltInType::bool(), context)
            );
            assert!(
                column
                    .col_type()
                    .as_ref()
                    .is_some_and(|ty| ty.same_catalog_type(&PgBuiltInType::bool(), context))
            );
            assert!(operator.is_strict());
        }
        Ok(())
    }

    #[test]
    fn dynamic_non_array_is_rejected_without_element_projection() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        let source = PgBuiltInType::int4();
        let name = OperatorName::new("=");
        let operator =
            BinaryOperatorDefinition::new(&source, &source, &PgBuiltInType::bool(), true);
        context.set_get_operator_op_result(
            &name,
            true,
            true,
            Some(&OperatorDefinition::binary(&[operator])),
        );
        let left = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let dynamic = TypeReference::dynamic(&TypeDefinition::builtin(
            source.full_name().expect("nominal type identity"),
            None,
        ));
        let right = SemScalarExpr::wrap_implicit_cast(&dynamic, &left);
        let (value, context) = ArithExpr::build_op_any(context, &name, Some(left), Some(right))?;
        assert_eq!(value.get_type(), None);
        assert!(context.has_reported_problem("undefined_operator"));
        Ok(())
    }
}

impl super::ArithExpr {
    pub(crate) fn build_op_any_resolved<'context, TParseContext>(
        context: &'context mut TParseContext,
        name: &OperatorName,
        lexpr: Option<SemScalarExpr>,
        rexpr: Option<SemScalarExpr>,
    ) -> Result<(SemScalarExpr, &'context mut TParseContext), AnalysisError>
    where
        TParseContext: ParseContext,
    {
        let Some(lexpr) = lexpr else {
            AnalysisError::raise_unexpected_none("a_expr.lexpr")?
        };
        let Some(rexpr) = rexpr else {
            AnalysisError::raise_unexpected_none("a_expr.rexpr")?
        };

        let Some(operator_def) = OperatorLookupService::new(context).visible(name, true, true)
        else {
            return UndefinedOperatorAnyCallSite::undefined_operator_any_resolved(
                context, name, lexpr, rexpr,
            );
        };
        let (Some(left_type), Some(array_type)) = (lexpr.get_type(), rexpr.get_type()) else {
            return Ok((Self::deferred_any_operator(name, lexpr, rexpr), context));
        };
        let array_type = CommonType::base_type(context, &array_type);
        if array_type.is_array() != Some(true) {
            rexpr.require_array_resolved(context)?;
            return UndefinedOperatorAnyCallSite::undefined_operator_any_resolved(
                context, name, lexpr, rexpr,
            );
        }
        let candidates = BinaryCastCandidate::resolve(
            context,
            name,
            &operator_def,
            &left_type,
            &array_type.element_type(),
        )?;
        if candidates.len() != 1 {
            return UndefinedOperatorAnyCallSite::undefined_operator_any_resolved(
                context, name, lexpr, rexpr,
            );
        }
        let candidate = &candidates[0];
        if !candidate
            .operator()
            .get_return_type()
            .same_catalog_type(&PgBuiltInType::bool(), context)
        {
            return UndefinedOperatorAnyCallSite::undefined_operator_any_resolved(
                context, name, lexpr, rexpr,
            );
        }
        let (left, right) = candidate.wrap_array_implicit_cast(context, lexpr, rexpr)?;
        AnyBinaryCallSite::from_operator_definition_resolved(
            context,
            name,
            candidate.operator().clone(),
            left,
            right,
        )
    }
}
