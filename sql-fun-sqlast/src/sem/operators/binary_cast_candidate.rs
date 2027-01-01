use crate::{
    ast::Dialect,
    names::OperatorName,
    sem::{
        AnalysisError, AnalysisProblem, BinaryOperatorDefinition, CastContext, CommonType,
        OperatorDefinition, OperatorIdentity, ParseContext, SemScalarExpr, TypeReference,
        overload_rank::{OverloadRank, UnknownArgumentPreference},
        type_system::SimpleInferContext,
    },
};

pub(crate) struct BinaryCastCandidate {
    left: CastContext,
    right: CastContext,
    priority: OverloadRank,
    operator: BinaryOperatorDefinition,
    unknown_targets: [Option<TypeReference>; 2],
}

impl BinaryCastCandidate {
    const fn new(
        left: CastContext,
        right: CastContext,
        priority: OverloadRank,
        operator: BinaryOperatorDefinition,
    ) -> Self {
        Self {
            left,
            right,
            priority,
            operator,
            unknown_targets: [None, None],
        }
    }

    fn enumerate_from_context_resolved<TParseContext>(
        context: &TParseContext,
        overloads: &[BinaryOperatorDefinition],
        left_type: &TypeReference,
        right_type: &TypeReference,
    ) -> Vec<Self>
    where
        TParseContext: ParseContext,
    {
        let mut candidates = Vec::new();
        for overload in overloads {
            let Some(instantiated) =
                Self::instantiate_simple_overload(context, overload, left_type, right_type)
            else {
                continue;
            };
            if let Some(left_cast) =
                Self::argument_cast(context, left_type, instantiated.left_arg_type())
                && let Some(right_cast) =
                    Self::argument_cast(context, right_type, instantiated.right_arg_type())
            {
                let priority = Self::argument_rank(
                    context,
                    left_type,
                    overload.left_arg_type(),
                    instantiated.left_arg_type(),
                ) + Self::argument_rank(
                    context,
                    right_type,
                    overload.right_arg_type(),
                    instantiated.right_arg_type(),
                );

                let mut candidate = Self::new(left_cast, right_cast, priority, instantiated);
                for (index, (source, declared)) in [
                    (left_type, overload.left_arg_type()),
                    (right_type, overload.right_arg_type()),
                ]
                .into_iter()
                .enumerate()
                {
                    if source == &CommonType::unknown() {
                        candidate.unknown_targets[index] = Some(declared.clone());
                    }
                }
                candidates.push(candidate);
            }
        }
        candidates
    }

    fn argument_cast(
        context: &impl ParseContext,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<CastContext> {
        if source == &CommonType::unknown() {
            Some(CastContext::Implicit)
        } else {
            source.implicit_match_context(target, context)
        }
    }

    // Instantiate the shared simple-family types for this call.
    fn instantiate_simple_overload(
        context: &impl ParseContext,
        overload: &BinaryOperatorDefinition,
        left: &TypeReference,
        right: &TypeReference,
    ) -> Option<BinaryOperatorDefinition> {
        let inputs = [
            (overload.left_arg_type(), left),
            (overload.right_arg_type(), right),
        ];
        if !inputs.into_iter().any(|(declared, _)| {
            !declared.is_dynamic()
                && declared.is_simple_infer_arg()
                && !declared.is_any_range()
                && !declared.is_any_multi_range()
        }) {
            return Some(overload.clone());
        }
        let mut inference = SimpleInferContext::default();
        for (declared, actual) in inputs {
            if !declared.is_dynamic() {
                // Only array placeholders unwrap a domain container. An
                // anyelement input must retain a domain element's identity.
                let actual = if actual != &CommonType::unknown() && declared.is_any_array() {
                    actual.domain_base_type(context)?
                } else {
                    actual.clone()
                };
                let actual = if actual == CommonType::unknown() {
                    actual
                } else {
                    context.resolve_bound_type(&actual).unwrap_or(actual)
                };
                inference
                    .push_input_param(declared, &actual, context)
                    .ok()?;
            }
        }
        let substitution = inference.get_inference_result(context).ok()?;
        let mut left = overload.left_arg_type().clone();
        let mut right = overload.right_arg_type().clone();
        let mut result = overload.get_return_type().clone();
        for ty in [&mut left, &mut right, &mut result] {
            if !ty.is_dynamic() && ty.is_simple_infer_arg() {
                substitution.apply(ty);
            }
        }
        Some(overload.instantiate(left, right, result))
    }

    fn argument_rank(
        context: &impl ParseContext,
        source: &TypeReference,
        declared: &TypeReference,
        instantiated: &TypeReference,
    ) -> OverloadRank {
        // Unknown inputs and substituted targets do not match a declared type.
        if source != &CommonType::unknown() && declared == instantiated {
            OverloadRank::operator_argument(context, source, instantiated)
                .expect("applicable operator argument")
        } else {
            OverloadRank::substituted_operator_argument()
        }
    }

    fn best_candidates(
        context: &impl ParseContext,
        overloads: &[BinaryOperatorDefinition],
        left: &TypeReference,
        right: &TypeReference,
    ) -> Vec<Self> {
        let candidates = Self::enumerate_from_context_resolved(context, overloads, left, right);
        if candidates.is_empty() {
            return candidates;
        }
        let candidates = Self::filter_best_candidate(candidates);
        Self::select_unknown_candidates(context, candidates, left, right)
    }

    fn select_unknown_candidates(
        context: &impl ParseContext,
        mut candidates: Vec<Self>,
        left: &TypeReference,
        right: &TypeReference,
    ) -> Vec<Self> {
        if candidates.len() < 2 {
            return candidates;
        }
        let unknown = CommonType::unknown();
        let mut filters = Vec::new();
        for (index, source) in [left, right].into_iter().enumerate() {
            if source != &unknown {
                continue;
            }
            let facts: Vec<_> = candidates
                .iter()
                .map(|entry| {
                    if let Some(target) = &entry.unknown_targets[index] {
                        target.declared_category(context)
                    } else {
                        None
                    }
                })
                .collect();
            let Some(preference) = UnknownArgumentPreference::select(&facts) else {
                // PostgreSQL skips category filtering when a category cannot be
                // determined. The same-known-type step still gets a chance.
                filters.clear();
                break;
            };
            filters.push((index, preference));
        }
        let accepts = |candidate: &Self| {
            filters.iter().all(|(index, preference)| {
                let fact = if let Some(target) = &candidate.unknown_targets[*index] {
                    target.declared_category(context)
                } else {
                    None
                };
                preference.accepts(fact)
            })
        };
        // Preferences come from the original tied set. If their intersection
        // is empty, PostgreSQL keeps that set for the final tie-break.
        if !filters.is_empty() && candidates.iter().any(&accepts) {
            candidates.retain(accepts);
        }
        if candidates.len() > 1
            && let Some(index) = Self::same_known_type_candidate(context, &candidates, left, right)
        {
            return vec![candidates.swap_remove(index)];
        }
        candidates
    }

    fn same_known_type_candidate(
        context: &impl ParseContext,
        candidates: &[Self],
        left: &TypeReference,
        right: &TypeReference,
    ) -> Option<usize> {
        let unknown = CommonType::unknown();
        let known = match (left == &unknown, right == &unknown) {
            (true, false) => right,
            (false, true) => left,
            _ => return None,
        };
        let known = known.domain_base_type(context)?;
        let mut compatible = candidates.iter().enumerate().filter(|(_, candidate)| {
            [
                candidate.operator.left_arg_type(),
                candidate.operator.right_arg_type(),
            ]
            .into_iter()
            .all(|target| known.implicit_match_context(target, context).is_some())
        });
        let (index, _) = compatible.next()?;
        if compatible.next().is_none() {
            Some(index)
        } else {
            None
        }
    }

    /// An exclusion key must be usable on both sides without a conversion function.
    /// Test binary compatibility on the declaration, including polymorphic range types.
    pub(crate) fn compatible_pair(
        context: &impl ParseContext,
        overloads: &[BinaryOperatorDefinition],
        key: &TypeReference,
    ) -> Option<OperatorIdentity> {
        if let Some(exact) = Self::exact_pair(context, overloads, key) {
            return exact.declaration().cloned();
        }
        let compatible: Vec<_> = overloads
            .iter()
            .filter(|entry| {
                key.is_binary_coercible_to(entry.left_arg_type(), context)
                    && key.is_binary_coercible_to(entry.right_arg_type(), context)
            })
            .cloned()
            .collect();
        match compatible.as_slice() {
            [only] => only.declaration().cloned(),
            many => Self::selected_declaration(context, many, key, key),
        }
    }

    pub(crate) fn selected_declaration(
        context: &impl ParseContext,
        overloads: &[BinaryOperatorDefinition],
        left: &TypeReference,
        right: &TypeReference,
    ) -> Option<OperatorIdentity> {
        match Self::best_candidates(context, overloads, left, right).as_slice() {
            [selected] => selected.operator().declaration().cloned(),
            _ => None,
        }
    }

    pub(crate) fn exact_pair<'a>(
        context: &impl ParseContext,
        overloads: &'a [BinaryOperatorDefinition],
        ty: &TypeReference,
    ) -> Option<&'a BinaryOperatorDefinition> {
        overloads.iter().find(|op| {
            ty.same_catalog_type(op.left_arg_type(), context)
                && ty.same_catalog_type(op.right_arg_type(), context)
        })
    }

    /// Try the visible (known, known) declaration before reducing a domain.
    fn exact_with_unknown(
        context: &impl ParseContext,
        operator: &OperatorDefinition,
        left: &TypeReference,
        right: &TypeReference,
    ) -> Option<Self> {
        if context.dialect() != Dialect::postgres() {
            return None;
        }
        let unknown = CommonType::unknown();
        let known = match (left == &unknown, right == &unknown) {
            (true, false) => right,
            (false, true) => left,
            _ => return None,
        };
        let overloads = operator.binary_overloads()?;
        let selected = if let Some(exact) = Self::exact_pair(context, overloads, known) {
            exact
        } else {
            let base = known
                .domain_base_type(context)
                .filter(|base| base != known)?;
            Self::exact_pair(context, overloads, &base)?
        };
        let conversion = |source: &TypeReference| {
            if source.same_catalog_type(selected.left_arg_type(), context) {
                CastContext::NoConversion
            } else {
                CastContext::Implicit
            }
        };
        Some(Self::new(
            conversion(left),
            conversion(right),
            OverloadRank::default(),
            selected.clone(),
        ))
    }

    pub(crate) fn resolve(
        context: &mut impl ParseContext,
        name: &OperatorName,
        operator: &OperatorDefinition,
        left: &TypeReference,
        right: &TypeReference,
    ) -> Result<Vec<Self>, AnalysisError> {
        let Some(overloads) = operator.binary_overloads() else {
            return AnalysisError::raise_unexpected_input("binary operator expected");
        };
        if let Some(exact) = Self::exact_with_unknown(context, operator, left, right) {
            return Ok(vec![exact]);
        }
        let candidates = Self::best_candidates(context, overloads, left, right);
        if candidates.is_empty() {
            context.report_analysis_problem(
                AnalysisProblem::binary_operator_overload_resolution_failed(
                    operator.diagnostic_definition(name),
                    left,
                    right,
                ),
            )?;
            return Ok(candidates);
        }
        if candidates.len() > 1 {
            context.report_analysis_problem(
                AnalysisProblem::binary_operator_overload_ambiguous(
                    operator.diagnostic_definition(name),
                    left,
                    right,
                ),
            )?;
        }
        Ok(candidates)
    }

    // ANY/ALL compare scalar elements, but retain the whole array operand.
    pub(crate) fn wrap_array_implicit_cast(
        &self,
        context: &mut impl ParseContext,
        left: SemScalarExpr,
        right: SemScalarExpr,
    ) -> Result<(SemScalarExpr, SemScalarExpr), AnalysisError> {
        let left = if self.left.is_implicit() {
            SemScalarExpr::wrap_resolved_implicit_cast(
                context,
                self.operator.left_arg_type(),
                &left,
            )?
        } else {
            left
        };
        let right = if self.right.is_implicit() {
            SemScalarExpr::wrap_resolved_implicit_cast(
                context,
                &self.operator.right_arg_type().array_type(),
                &right,
            )?
        } else {
            right
        };
        Ok((left, right))
    }

    pub fn wrap_implicit_cast(
        &self,
        context: &mut impl ParseContext,
        lexpr: SemScalarExpr,
        rexpr: SemScalarExpr,
    ) -> Result<(SemScalarExpr, SemScalarExpr), AnalysisError> {
        let lexpr = if self.left.is_implicit() {
            SemScalarExpr::wrap_resolved_implicit_cast(
                context,
                self.operator.left_arg_type(),
                &lexpr,
            )?
        } else {
            lexpr
        };
        let rexpr = if self.right.is_implicit() {
            SemScalarExpr::wrap_resolved_implicit_cast(
                context,
                self.operator.right_arg_type(),
                &rexpr,
            )?
        } else {
            rexpr
        };
        Ok((lexpr, rexpr))
    }

    fn filter_best_candidate(candidates: Vec<Self>) -> Vec<Self> {
        let priority = candidates
            .iter()
            .map(|v| v.priority)
            .max()
            .expect("get max priority");

        candidates
            .into_iter()
            .filter(|v| v.priority == priority)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::{catalog_objects::Cast, names::OperatorName};

    use crate::{
        sem::{
            BinaryOperatorDefinition, CastContext, OperatorDefinition, PgBuiltInType,
            TypeReference, operators::BinaryCastCandidate,
        },
        test_helpers,
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    #[case::same_array("_oid", "_oid", true)]
    #[case::different_array("_oid", "_text", false)]
    #[case::numeric_array("_int4", "_int8", false)]
    #[case::scalar_left("oid", "_oid", false)]
    #[case::scalar_right("_oid", "oid", false)]
    fn array_inputs_share_one_element_type(
        #[case] left: &str,
        #[case] right: &str,
        #[case] applicable: bool,
    ) {
        let placeholder = TypeReference::from_master_type_name("anyarray");
        let element = TypeReference::from_master_type_name("anyelement");
        let declaration = BinaryOperatorDefinition::new(&placeholder, &placeholder, &element, true);
        let left = TypeReference::from_master_type_name(left);
        let right = TypeReference::from_master_type_name(right);
        let instantiated = BinaryCastCandidate::instantiate_simple_overload(
            &TestParseContext::default(),
            &declaration,
            &left,
            &right,
        );
        assert_eq!(instantiated.is_some(), applicable);
        if let Some(instantiated) = instantiated {
            assert_eq!(instantiated.left_arg_type(), &left);
            assert_eq!(instantiated.right_arg_type(), &right);
            assert_eq!(instantiated.get_return_type(), &left.element_type());
            assert!(instantiated.is_strict());
        }
        assert_eq!(declaration.left_arg_type(), &placeholder);
        assert_eq!(declaration.right_arg_type(), &placeholder);
        assert_eq!(declaration.get_return_type(), &element);
    }

    #[rstest::rstest]
    fn concrete_array_overload_beats_polymorphic(#[values(false, true)] reversed: bool) {
        let mut context = TestParseContext::default();
        let array = PgBuiltInType::int4().array_type();
        context.set_get_implicit_cast_result(
            &array,
            &array,
            Some(Cast::new(CastContext::no_conversion())),
        );
        let placeholder = TypeReference::from_master_type_name("anyarray");
        let generic =
            BinaryOperatorDefinition::new(&placeholder, &placeholder, &PgBuiltInType::text(), true);
        let concrete = BinaryOperatorDefinition::new(&array, &array, &PgBuiltInType::bool(), true);
        let overloads = if reversed {
            [concrete.clone(), generic]
        } else {
            [generic, concrete.clone()]
        };
        let candidates = BinaryCastCandidate::enumerate_from_context_resolved(
            &context, &overloads, &array, &array,
        );
        assert_eq!(candidates.len(), 2);
        let best = BinaryCastCandidate::filter_best_candidate(candidates);
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].operator(), &concrete);
    }

    #[test]
    fn tied_array_candidates_report_ambiguity() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        let array = PgBuiltInType::int4().array_type();
        context.set_get_implicit_cast_result(
            &array,
            &array,
            Some(Cast::new(CastContext::no_conversion())),
        );
        let placeholder = TypeReference::from_master_type_name("anyarray");
        let first =
            BinaryOperatorDefinition::new(&placeholder, &placeholder, &PgBuiltInType::bool(), true);
        let second =
            BinaryOperatorDefinition::new(&placeholder, &placeholder, &PgBuiltInType::text(), true);
        let operator = OperatorDefinition::binary(&[first, second]);
        let best = BinaryCastCandidate::resolve(
            &mut context,
            &OperatorName::new("="),
            &operator,
            &array,
            &array,
        )?;
        assert_eq!(best.len(), 2);
        assert!(context.has_reported_problem("binary_operator_overload_ambiguous"));
        let problem = &context.reported_problems()[0];
        let encoded = ::serde_json::to_value(problem)?;
        let reported_operator =
            &encoded["OverloadResolution"]["BinaryOperatorOverloadAmbiguous"][0];
        assert_eq!(reported_operator["name"], "=");
        assert_eq!(
            reported_operator["signatures"],
            ::serde_json::json!([
                {
                    "operands": ["pg_catalog.anyarray", "pg_catalog.anyarray"],
                    "result": "pg_catalog.bool",
                    "strict": true
                },
                {
                    "operands": ["pg_catalog.anyarray", "pg_catalog.anyarray"],
                    "result": "pg_catalog.text",
                    "strict": true
                }
            ])
        );
        Ok(())
    }

    #[test]
    fn polymorphic_array_element_keeps_domain_identity() {
        let mut context = test_helpers::domain_casts_context();
        let domain = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let array = domain.array_type();
        let anyarray = TypeReference::from_master_type_name("anyarray");
        let element = TypeReference::from_master_type_name("anyelement");
        let overload = BinaryOperatorDefinition::new(&anyarray, &element, &element, true);
        let instantiated =
            BinaryCastCandidate::instantiate_simple_overload(&context, &overload, &array, &domain)
                .unwrap();
        assert!(
            instantiated
                .left_arg_type()
                .same_catalog_type(&array, &context)
        );
        assert!(
            instantiated
                .right_arg_type()
                .same_catalog_type(&domain, &context)
        );
        assert!(
            instantiated
                .get_return_type()
                .same_catalog_type(&domain, &context)
        );
    }

    #[test]
    fn partial_domain_identity_does_not_earn_base_match_credit() -> testresult::TestResult {
        let mut context = test_helpers::domain_casts_context();
        let domain = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let overloads = [
            BinaryOperatorDefinition::new(
                &domain,
                &PgBuiltInType::int8(),
                &PgBuiltInType::text(),
                true,
            ),
            BinaryOperatorDefinition::new(
                &PgBuiltInType::int8(),
                &PgBuiltInType::int4(),
                &PgBuiltInType::bool(),
                true,
            ),
        ];
        let best = BinaryCastCandidate::resolve(
            &mut context,
            &OperatorName::new("="),
            &OperatorDefinition::binary(&overloads),
            &domain,
            &PgBuiltInType::int4(),
        )?;
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].operator().get_return_type(), &PgBuiltInType::bool());
        Ok(())
    }

    #[rstest::rstest]
    #[case::domain_exact(true, "text")]
    #[case::base_best_match(false, "bool")]
    fn domain_matching_preserves_exact_signatures_before_base_ranking(
        #[case] domain_right: bool,
        #[case] expected: &str,
        #[values(false, true)] reversed: bool,
    ) -> testresult::TestResult {
        let mut context = test_helpers::domain_casts_context();
        let domain = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let mut overloads = test_helpers::operators(&domain);
        if reversed {
            overloads.reverse();
        }
        let right = if domain_right {
            domain.clone()
        } else {
            PgBuiltInType::int4()
        };
        let best = BinaryCastCandidate::resolve(
            &mut context,
            &OperatorName::new("="),
            &OperatorDefinition::binary(&overloads),
            &domain,
            &right,
        )?;
        assert_eq!(best.len(), 1);
        assert_eq!(
            best[0].operator().get_return_type(),
            &crate::sem::TypeReference::from_master_type_name(expected)
        );
        if domain_right {
            assert!(best[0].left.is_no_conversion());
            assert!(best[0].right.is_no_conversion());
        } else {
            assert!(best[0].left.is_implicit());
            assert!(best[0].right.is_no_conversion());
        }
        Ok(())
    }
}

impl BinaryCastCandidate {
    pub const fn operator(&self) -> &BinaryOperatorDefinition {
        &self.operator
    }
}
