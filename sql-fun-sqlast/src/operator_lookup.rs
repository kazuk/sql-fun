use std::collections::HashMap;

use crate::{
    context::{BaseParseContext, ParseContext},
    names::{OperatorName, SchemaName},
    sem::{
        BinaryOperatorDefinition, CommonType, OperatorClasses, OperatorDefinition,
        OperatorFamilyKey, OperatorFamilyStrategy, OperatorIdentity, OperatorKind, TypeReference,
        UnaryOperatorDefinition, operator_search_keys,
    },
};

type VisibleSignatures = HashMap<(TypeReference, Option<TypeReference>), usize>;

/// Resolves visible overloads and reads metadata for the selected declaration.
///
/// Pass the original binding after overload selection, including deferred
/// selection. Its declared operands are the search slot types even when an
/// expression instantiates a polymorphic parameter. Row comparisons interpret
/// strategies across positions. Exclusion checks use the selected class and
/// independently inspect commutation and method capability. An empty result
/// means no matching search entry in the effective catalog.
pub struct OperatorLookupService<'a, C: ?Sized>(&'a C);

impl<'a, C: BaseParseContext + ?Sized> OperatorLookupService<'a, C> {
    /// Use the effective catalog of the supplied analysis context.
    #[must_use]
    pub const fn new(context: &'a C) -> Self {
        Self(context)
    }

    /// Read search strategies for an already resolved declaration in a selected
    /// family. An unavailable family differs from a known empty match set.
    #[must_use]
    pub fn search_strategies(
        &self,
        declaration: &OperatorIdentity,
        family: &OperatorFamilyKey,
    ) -> Option<Vec<i32>> {
        self.0.operator_family(family)?;
        let mut strategies = self
            .0
            .operator_search_members(declaration)
            .into_iter()
            .filter_map(|(key, strategy)| (key == family).then_some(strategy))
            .collect::<Vec<_>>();
        strategies.sort_unstable();
        Some(strategies)
    }

    /// Search strategies for an already selected qualified operator class.
    #[must_use]
    pub fn class_search_strategies(
        &self,
        declaration: &OperatorIdentity,
        class: &crate::names::FullName,
        method: &str,
    ) -> Option<Vec<i32>> {
        let class = self.0.operator_class_definition(class, method)?;
        self.search_strategies(
            declaration,
            &OperatorFamilyKey::new(class.family().qualified_name(), method),
        )
    }

    /// Outer absence means the link is unavailable. Inner absence means no negator.
    #[must_use]
    pub fn negator(&self, declaration: &OperatorIdentity) -> Option<Option<&'a OperatorIdentity>> {
        Some(self.0.operator_links(declaration)?.negator()?.as_ref())
    }

    /// All search registrations in the effective catalog for this method.
    #[must_use]
    pub fn search_registrations(
        &self,
        declaration: &OperatorIdentity,
        method: &str,
    ) -> Vec<(&'a OperatorFamilyKey, i32)> {
        let mut registrations = self.0.operator_search_members(declaration);
        registrations.retain(|(key, _)| key.method() == method);
        registrations.sort_by(|(a, left), (b, right)| {
            a.name()
                .schema()
                .map(SchemaName::as_str)
                .cmp(&b.name().schema().map(SchemaName::as_str))
                .then(a.name().name().as_str().cmp(b.name().name().as_str()))
                .then(left.cmp(right))
        });
        registrations
    }

    /// Read the commutation fact for the resolved declaration.
    /// An unavailable fact, a known absent link, and a comparison of an
    /// existing link to the original declaration are distinct outcomes.
    #[must_use]
    pub fn self_commutation(&self, declaration: &OperatorIdentity) -> Option<Option<bool>> {
        self.0
            .operator_links(declaration)?
            .self_commutation(declaration)
    }

    /// Resolve exact PostgreSQL operand types through the effective search path.
    #[must_use]
    pub fn exact(
        &self,
        name: &OperatorName,
        left: Option<&TypeReference>,
        right: &TypeReference,
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        operator_search_keys(self.0, name)
            .into_iter()
            .find_map(|key| {
                let operator = self.0.get_operator_op(&key, left.is_some(), true)?;
                match operator.kind() {
                    OperatorKind::Binary => {
                        self.exact_binary(&key, operator.as_binary()?, left?, right)
                    }
                    OperatorKind::RightUnary => {
                        self.exact_prefix(&key, operator.as_right_unary()?, right)
                    }
                    OperatorKind::LeftUnary => None,
                }
            })
    }

    fn exact_binary(
        &self,
        key: &OperatorName,
        entries: &'a [BinaryOperatorDefinition],
        left: &TypeReference,
        right: &TypeReference,
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        let entry = entries.iter().find(|entry| {
            self.0.same_catalog_type(left, entry.left_arg_type())
                && self.0.same_catalog_type(right, entry.right_arg_type())
        })?;
        let identity =
            OperatorIdentity::bound(key, Some(entry.left_arg_type()), entry.right_arg_type());
        Some((identity, entry.get_return_type()))
    }

    fn exact_prefix(
        &self,
        key: &OperatorName,
        entries: &'a [UnaryOperatorDefinition],
        right: &TypeReference,
    ) -> Option<(OperatorIdentity, &'a TypeReference)> {
        let entry = entries
            .iter()
            .find(|entry| self.0.same_catalog_type(right, entry.arg_type()))?;
        let identity = OperatorIdentity::bound(key, None, entry.arg_type());
        Some((identity, entry.get_return_type()))
    }

    /// Whether the selected index method can enforce exclusion constraints.
    #[must_use]
    pub fn exclusion_capability(&self, method: &str) -> Option<bool> {
        self.0.access_method_can_exclude(method)
    }
}

impl<'a, C: ParseContext> OperatorLookupService<'a, C> {
    /// Resolve a name without a signature only when one visible overload exists.
    pub(crate) fn unique_named(&self, name: &OperatorName) -> Option<OperatorIdentity> {
        let binary = self.visible(name, true, true);
        let prefix = self.visible(name, false, true);
        match (binary, prefix) {
            (Some(OperatorDefinition::Binary(entries)), None) => {
                let [entry] = entries.as_slice() else {
                    return None;
                };
                Some(OperatorIdentity::bound(
                    entry.declaration_name()?,
                    Some(entry.left_arg_type()),
                    entry.right_arg_type(),
                ))
            }
            (None, Some(OperatorDefinition::RightUnary(entries))) => {
                let [entry] = entries.as_slice() else {
                    return None;
                };
                Some(OperatorIdentity::bound(
                    entry.declaration_name()?,
                    None,
                    entry.arg_type(),
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn visible(
        &self,
        name: &OperatorName,
        left: bool,
        right: bool,
    ) -> Option<OperatorDefinition> {
        let mut first_schema = HashMap::new();
        let mut visible = match (left, right) {
            (true, true) => OperatorDefinition::Binary(Vec::new()),
            (true, false) => OperatorDefinition::LeftUnary(Vec::new()),
            (false, true) => OperatorDefinition::RightUnary(Vec::new()),
            (false, false) => return None,
        };
        for (position, key) in operator_search_keys(self.0, name).into_iter().enumerate() {
            let Some(operator) = self.0.get_operator_op(&key, left, right) else {
                continue;
            };
            match &mut visible {
                OperatorDefinition::Binary(out) => self.append_visible_binary(
                    out,
                    operator.as_binary().unwrap_or_default(),
                    &mut first_schema,
                    position,
                    &key,
                ),
                OperatorDefinition::LeftUnary(out) => self.append_visible_unary(
                    out,
                    operator.as_left_unary().unwrap_or_default(),
                    &mut first_schema,
                    position,
                    &key,
                ),
                OperatorDefinition::RightUnary(out) => self.append_visible_unary(
                    out,
                    operator.as_right_unary().unwrap_or_default(),
                    &mut first_schema,
                    position,
                    &key,
                ),
            }
        }

        if visible.is_empty() {
            None
        } else {
            Some(visible)
        }
    }
    fn append_visible_binary(
        &self,
        out: &mut Vec<BinaryOperatorDefinition>,
        entries: &[BinaryOperatorDefinition],
        first_schema: &mut VisibleSignatures,
        position: usize,
        key: &OperatorName,
    ) {
        for entry in entries {
            let signature = (
                entry.left_arg_type().bind_if_known(self.0),
                Some(entry.right_arg_type().bind_if_known(self.0)),
            );
            if *first_schema.entry(signature).or_insert(position) == position {
                out.push(entry.clone().with_declaration_name(key));
            }
        }
    }

    fn append_visible_unary(
        &self,
        out: &mut Vec<UnaryOperatorDefinition>,
        entries: &[UnaryOperatorDefinition],
        first_schema: &mut VisibleSignatures,
        position: usize,
        key: &OperatorName,
    ) {
        for entry in entries {
            let signature = (entry.arg_type().bind_if_known(self.0), None);
            if *first_schema.entry(signature).or_insert(position) == position {
                out.push(entry.clone().with_declaration_name(key));
            }
        }
    }
}

impl<'a, C: ParseContext> OperatorLookupService<'a, C> {
    /// Negator of the equality operator selected by the default btree or hash
    /// family. Ordinary overload resolution can select a different operator.
    pub(crate) fn type_equality_negator(&self, ty: &TypeReference) -> Option<OperatorIdentity> {
        let base = CommonType::base_type(self.0, ty);
        let classes = OperatorClasses::new(self.0.operator_classes());
        let equality = if let Some(equality) = self.family_equality(
            &classes,
            &base,
            "btree",
            OperatorFamilyStrategy::BTREE_EQUALITY,
        ) {
            equality
        } else {
            self.family_equality(
                &classes,
                &base,
                "hash",
                OperatorFamilyStrategy::HASH_EQUALITY,
            )?
        };
        self.0.operator_links(&equality)?.target(false).cloned()
    }

    fn family_equality(
        &self,
        classes: &OperatorClasses<'_>,
        ty: &TypeReference,
        method: &str,
        strategy: OperatorFamilyStrategy,
    ) -> Option<OperatorIdentity> {
        let (class, input) = classes.default_for(self.0, ty, method)?;
        let key = OperatorFamilyKey::new(class.family().qualified_name(), method);
        self.0.operator_family(&key)?.operator_at(strategy, &input)
    }

    /// Check the selected overload against the effective B-tree families.
    pub(crate) fn supports_ordering(
        &self,
        declaration: &OperatorIdentity,
        key: &TypeReference,
    ) -> bool {
        let operands = declaration.operands();
        let input = operands.right();
        operands
            .left()
            .is_some_and(|left| self.0.same_catalog_type(left, input))
            && key.is_binary_coercible_to(input, self.0)
            && self
                .0
                .operator_search_members(declaration)
                .into_iter()
                .any(|(family, strategy)| {
                    family.method() == "btree"
                        && OperatorFamilyStrategy::is_ordering(strategy)
                        && self
                            .0
                            .operator_family(family)
                            .and_then(|family| {
                                family.operator_at(OperatorFamilyStrategy::BTREE_EQUALITY, input)
                            })
                            .is_some()
                })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        names::{FullName, OperatorName},
        sem::{
            BinaryOperatorDefinition, OperatorDefinition, OperatorFamilyKey, OperatorLookupService,
            PgBuiltInType, TypeReference,
        },
        test_helpers,
        test_helpers::{heavy, lookup_context},
    };

    #[test]
    fn ordering_requires_a_compatible_btree_pair() -> testresult::TestResult {
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             CREATE OPERATOR public.<# (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4lt);
             CREATE OPERATOR FAMILY public.partial USING btree;
             ALTER OPERATOR FAMILY public.partial USING btree ADD
                OPERATOR 1 public.<# (integer,integer),
                OPERATOR 3 pg_catalog.= (bigint,bigint);",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let service = OperatorLookupService::new(&context);
        let integer = PgBuiltInType::int4().bind_if_known(&context);
        for (schema, symbol, eligible) in [
            ("pg_catalog", "<", true),
            ("pg_catalog", ">", true),
            ("pg_catalog", "=", false),
            ("public", "<#", false),
        ] {
            let name = OperatorName::from_parts(Some(schema), symbol);
            let (identity, _) = service.exact(&name, Some(&integer), &integer).unwrap();
            assert_eq!(
                service.supports_ordering(&identity, &integer),
                eligible,
                "{name}"
            );
            assert!(!service.supports_ordering(&identity, &PgBuiltInType::int8()));
        }
        Ok(())
    }

    #[test]
    fn earlier_schema_shadows_only_identical_signatures() {
        let mut context = lookup_context(&["a", "pg_catalog"], true, true);
        let integer = PgBuiltInType::int4();
        let text = PgBuiltInType::text();
        let catalog_name = OperatorName::from_parts(Some("pg_catalog"), "+");
        context.set_get_operator_op_result(
            &catalog_name,
            true,
            true,
            Some(&OperatorDefinition::binary(&[
                BinaryOperatorDefinition::new(&integer, &integer, &integer, true),
                BinaryOperatorDefinition::new(&text, &text, &text, true),
            ])),
        );
        let service = OperatorLookupService::new(&context);
        let requested = OperatorName::from_parts(None, "+");
        let visible = service.visible(&requested, true, true).unwrap();
        let entries = visible.binary_overloads().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0].declaration_name(),
            Some(&OperatorName::from_parts(Some("a"), "+"))
        );
        assert_eq!(entries[1].declaration_name(), Some(&catalog_name));
        let qualified = service.visible(&catalog_name, true, true).unwrap();
        assert_eq!(qualified.single_declaration_name(), Some(&catalog_name));
    }

    #[test]
    fn extracted_catalog_supplies_operator_facts_through_frozen_context() -> testresult::TestResult
    {
        let catalog =
            heavy::selected_root().map_err(|error| std::io::Error::other(error.to_string()))?;
        let service = OperatorLookupService::new(&catalog);
        for (method, family, name, operand) in [
            ("btree", "integer_ops", "=", "int4"),
            ("hash", "integer_ops", "=", "int4"),
            ("brin", "integer_minmax_ops", "=", "int4"),
            ("gist", "range_ops", "&&", "anyrange"),
            ("spgist", "range_ops", "&&", "anyrange"),
            ("gin", "array_ops", "&&", "anyarray"),
        ] {
            let operand = TypeReference::from_master_type_name(operand);
            let name = OperatorName::from_parts(Some("pg_catalog"), name);
            let (operator, _) = service.exact(&name, Some(&operand), &operand).unwrap();
            let family =
                OperatorFamilyKey::new(FullName::with_schema("pg_catalog", family), method);
            assert!(
                !service
                    .search_strategies(&operator, &family)
                    .unwrap()
                    .is_empty()
            );
            if method == "gist" {
                let class = FullName::with_schema("pg_catalog", "range_ops");
                assert_eq!(
                    service.class_search_strategies(&operator, &class, method),
                    Some(vec![3])
                );
                assert_eq!(
                    service.class_search_strategies(&operator, &class, "btree"),
                    Some(vec![])
                );
            }
            assert_eq!(service.self_commutation(&operator), Some(Some(true)));
        }

        let integer = PgBuiltInType::int4();
        let bigint = PgBuiltInType::int8();
        let equals = OperatorName::from_parts(Some("pg_catalog"), "=");
        let (cross_type, _) = service.exact(&equals, Some(&integer), &bigint).unwrap();
        assert_eq!(service.self_commutation(&cross_type), Some(Some(false)));
        assert!(
            !service
                .search_registrations(&cross_type, "btree")
                .is_empty()
        );
        let (same_type, _) = service.exact(&equals, Some(&integer), &integer).unwrap();
        assert!(service.search_registrations(&same_type, "brin").len() > 1);
        let (unequal, _) = service
            .exact(
                &OperatorName::from_parts(Some("pg_catalog"), "<>"),
                Some(&integer),
                &integer,
            )
            .unwrap();
        let negator = service
            .negator(&unequal)
            .flatten()
            .expect("integer equality");
        assert_eq!(negator, &same_type);
        assert!(
            service
                .search_registrations(negator, "btree")
                .iter()
                .any(|(_, strategy)| *strategy == 3)
        );
        let (less, _) = service
            .exact(
                &OperatorName::from_parts(Some("pg_catalog"), "<"),
                Some(&integer),
                &integer,
            )
            .unwrap();
        let range_family =
            OperatorFamilyKey::new(FullName::with_schema("pg_catalog", "range_ops"), "gist");
        assert_eq!(
            service.search_strategies(&less, &range_family),
            Some(vec![])
        );
        assert_eq!(service.self_commutation(&less), Some(Some(false)));
        assert_eq!(service.exclusion_capability("gist"), Some(true));
        assert_eq!(service.exclusion_capability("gin"), Some(false));
        assert_eq!(service.exclusion_capability("unknown_method"), None);

        Ok(())
    }

    #[test]
    fn selected_class_filters_search_members_by_method_and_purpose() -> testresult::TestResult {
        use crate::{context::OperatorFamilyInfoRead, sem::OperatorClasses};
        let context = test_helpers::schema_creation_child(heavy::selected_root()?);
        let service = OperatorLookupService::new(&context);
        let classes = OperatorClasses::new(context.operator_classes());
        let integer = PgBuiltInType::int4().bind_if_known(&context);
        let (class, _) = classes.default_for(&context, &integer, "btree").unwrap();
        let equals = OperatorName::from_parts(Some("pg_catalog"), "=");
        let (operator, _) = service.exact(&equals, Some(&integer), &integer).unwrap();
        assert_eq!(
            service.class_search_strategies(&operator, &class.qualified_name(), "btree"),
            Some(vec![3])
        );

        let point = TypeReference::from_master_type_name("point");
        let distance = OperatorName::from_parts(Some("pg_catalog"), "<->");
        let (operator, _) = service.exact(&distance, Some(&point), &point).unwrap();
        let class = FullName::with_schema("pg_catalog", "point_ops");
        assert_eq!(
            service.class_search_strategies(&operator, &class, "gist"),
            Some(vec![])
        );
        assert_eq!(
            service.class_search_strategies(&operator, &class, "unknown_method"),
            None
        );
        Ok(())
    }

    #[test]
    fn selected_declarations_follow_family_changes_across_layers() -> testresult::TestResult {
        use crate::{
            context::ParseContext,
            names::SchemaName,
            sem::{ArithExpr, ScalarConstExpr, SemScalarExpr},
        };
        let integer = PgBuiltInType::int4();
        let mut context = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
            CREATE OPERATOR public.= (
                LEFTARG = integer, RIGHTARG = integer,
                FUNCTION = pg_catalog.int4eq, COMMUTATOR = OPERATOR(public.=)
            );
            CREATE OPERATOR FAMILY public.local_integer USING btree;
            ALTER OPERATOR FAMILY public.local_integer USING btree
                ADD OPERATOR 3 public.= (integer, integer);",
        )?;
        let family =
            OperatorFamilyKey::new(FullName::with_schema("public", "local_integer"), "btree");
        for (first, second, strategies) in [
            ("public", "pg_catalog", vec![3]),
            ("pg_catalog", "public", vec![]),
        ] {
            context.set_search_path(&[SchemaName::from(first), SchemaName::from(second)]);
            let value = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
            let name = OperatorName::from_parts(None, "=");
            let (expression, _) =
                ArithExpr::build_op(&mut context, &name, Some(value.clone()), Some(value))?;
            let operator = expression
                .operator_declaration()
                .expect("selected declaration");
            assert_eq!(operator.name(), &OperatorName::from_parts(Some(first), "="));
            let service = OperatorLookupService::new(&context);
            assert_eq!(
                service
                    .search_registrations(operator, "btree")
                    .contains(&(&family, 3)),
                first == "public"
            );
            assert_eq!(
                service.search_strategies(operator, &family),
                Some(strategies)
            );
        }

        let name = OperatorName::from_parts(Some("public"), "=");
        let (local, _) = OperatorLookupService::new(&context)
            .exact(&name, Some(&integer), &integer)
            .unwrap();
        let parent = context.freeze();
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER OPERATOR FAMILY public.local_integer USING btree DROP OPERATOR 3 (integer, integer);",
        )?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert_eq!(
            OperatorLookupService::new(&child).search_strategies(&local, &family),
            Some(vec![])
        );
        let dropped = test_helpers::apply(
            child,
            "DROP OPERATOR FAMILY public.local_integer USING btree;",
        )?;
        let service = OperatorLookupService::new(&dropped);
        assert_eq!(service.search_strategies(&local, &family), None);
        assert!(service.search_registrations(&local, "btree").is_empty());
        assert_eq!(
            OperatorLookupService::new(&parent).search_strategies(&local, &family),
            Some(vec![3])
        );
        Ok(())
    }
}
