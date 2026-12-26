use std::collections::HashMap;

use crate::{
    context::{BaseParseContext, OperatorRegistration, ParseContext, SearchRegistration},
    names::{FullName, OperatorName, SchemaName},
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

    fn search_members(
        &self,
        declaration: &OperatorIdentity,
    ) -> impl Iterator<Item = SearchRegistration<'a>> {
        self.0
            .operator_registrations(declaration)
            .into_iter()
            .filter_map(|entry| match entry {
                OperatorRegistration::Search(search) => Some(search),
                OperatorRegistration::Ordering(_) => None,
            })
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
            .search_members(declaration)
            .filter(|entry| entry.family() == family)
            .map(|entry| entry.strategy())
            .collect::<Vec<_>>();
        strategies.sort_unstable();
        Some(strategies)
    }

    /// Search strategies for an already selected qualified operator class.
    #[must_use]
    pub fn class_search_strategies(
        &self,
        declaration: &OperatorIdentity,
        class: &FullName,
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
    ) -> Vec<SearchRegistration<'a>> {
        let mut registrations = self
            .search_members(declaration)
            .filter(|entry| entry.family().method() == method)
            .collect::<Vec<_>>();
        registrations.sort_by(|left, right| {
            let a = left.family();
            let b = right.family();
            a.name()
                .schema()
                .map(SchemaName::as_str)
                .cmp(&b.name().schema().map(SchemaName::as_str))
                .then(a.name().name().as_str().cmp(b.name().name().as_str()))
                .then(left.strategy().cmp(&right.strategy()))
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
                let operator = self
                    .0
                    .get_operator_op(&key, OperatorKind::from_operands(left.is_some(), true)?)?;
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

#[cfg(test)]
mod test_search_registrations {
    use crate::{
        names::{FullName, OperatorName},
        sem::{
            OperatorFamilyKey, OperatorIdentity, OperatorLookupService, PgBuiltInType,
            TypeReference,
        },
        test_helpers::{self, heavy},
    };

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
        let named = OperatorIdentity::bound(&equals, Some(&integer), &integer);
        assert_ne!(named, same_type);
        assert_eq!(
            service.search_registrations(&same_type, "btree"),
            service.search_registrations(&named, "btree")
        );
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
                .any(|entry| entry.strategy() == 3)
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
    fn selected_custom_family_binds_project_type_by_name_and_id() -> testresult::TestResult {
        // PostgreSQL 18 extraction output shared with the CLI writer contract.
        let base = heavy::selected_families(include_str!(
            "../../tests/operator-registration/families.json"
        ))?;
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(base),
            include_str!("../../tests/operator-registration/schema.sql"),
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let context = test_helpers::apply(context,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             CREATE OPERATOR FAMILY z.local_grades USING btree;
             ALTER OPERATOR FAMILY z.local_grades USING btree ADD OPERATOR 3 z.=== (z.grade,z.grade);")?;
        let (query, context) = test_helpers::query_in_context(
            "SELECT 'a'::z.grade OPERATOR(z.===) 'b'::z.grade",
            context,
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let expression = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap();
        let resolved = expression.operator_declaration().unwrap();
        assert!(matches!(
            resolved.operands().right(),
            TypeReference::Bound(_)
        ));
        let grade = TypeReference::from_full_name(FullName::with_schema("z", "grade"));
        let named = OperatorIdentity::bound(resolved.name(), Some(&grade), &grade);
        let family = OperatorFamilyKey::new(FullName::with_schema("z", "grades"), "btree");
        let service = OperatorLookupService::new(&context);
        let local = OperatorFamilyKey::new(FullName::with_schema("z", "local_grades"), "btree");
        for identity in [resolved, &named] {
            assert_eq!(service.search_strategies(identity, &family), Some(vec![3]));
            assert_eq!(service.search_strategies(identity, &local), Some(vec![3]));
        }
        Ok(())
    }

    #[test]
    fn copied_family_survives_late_type_binding_and_replacement() -> testresult::TestResult {
        use crate::context::{OperatorFamilyInfoRead, OperatorFamilyInfoWrite};
        // Copy a loaded snapshot into the mutable layer before its project
        // type exists. Later publication must remove the original name key.
        let base = heavy::selected_families(include_str!(
            "../../tests/operator-registration/families.json"
        ))?;
        let key = OperatorFamilyKey::new(FullName::with_schema("z", "grades"), "btree");
        let original = base.operator_family(&key).unwrap().clone();
        let grade = TypeReference::from_full_name(FullName::with_schema("z", "grade"));
        let name = OperatorName::from_parts(Some("z"), "===");
        let named = OperatorIdentity::bound(&name, Some(&grade), &grade);
        let layer =
            test_helpers::schema_creation_child(base.clone()).publish_operator_family(&original);
        assert_eq!(
            OperatorLookupService::new(&layer).search_strategies(&named, &key),
            Some(vec![3])
        );
        let layer = test_helpers::apply(
            layer,
            include_str!("../../tests/operator-registration/schema.sql"),
        )?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        let service = OperatorLookupService::new(&layer);
        let (resolved, _) = service.exact(&name, Some(&grade), &grade).unwrap();
        assert_ne!(resolved, named);
        assert_eq!(service.search_strategies(&resolved, &key), Some(vec![3]));
        let layer = test_helpers::apply(layer,
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             ALTER OPERATOR FAMILY z.grades USING btree ADD OPERATOR 1 pg_catalog.< (integer,integer);")?;
        assert!(layer.problems().is_empty(), "{:?}", layer.problems());
        assert_eq!(
            OperatorLookupService::new(&layer).search_strategies(&resolved, &key),
            Some(vec![3])
        );
        let dropped = test_helpers::apply(layer, "DROP OPERATOR FAMILY z.grades USING btree;")?;
        assert!(dropped.problems().is_empty(), "{:?}", dropped.problems());
        for identity in [&named, &resolved] {
            assert!(dropped.operator_registrations(identity).is_empty());
        }
        assert_eq!(base.operator_registrations(&named).len(), 1);
        Ok(())
    }

    #[test]
    fn finalized_comparison_positions_retain_search_keys() -> testresult::TestResult {
        use crate::sem::SemScalarExpr;
        // Keep the candidate set small while exercising the real cast and
        // parameter graph for two different declarations of the same token.
        let context = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             CREATE OPERATOR public.=== (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4eq);
             CREATE OPERATOR public.=== (LEFTARG=bigint, RIGHTARG=bigint, FUNCTION=pg_catalog.int8eq);
             CREATE OPERATOR FAMILY public.eq_ops USING btree;
             ALTER OPERATOR FAMILY public.eq_ops USING btree ADD
                OPERATOR 3 public.=== (int,int), OPERATOR 3 public.=== (bigint,bigint);",
        )?;
        let (query, context) = test_helpers::query_in_context(
            "SELECT $1::integer, $2::bigint, $1 OPERATOR(public.===) 1, $2 OPERATOR(public.===) 3::bigint",
            context,
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let service = OperatorLookupService::new(&context);
        let family = OperatorFamilyKey::new(FullName::with_schema("public", "eq_ops"), "btree");
        for (position, ty) in [PgBuiltInType::int4(), PgBuiltInType::int8()]
            .iter()
            .enumerate()
        {
            let expression = query
                .result_columns()
                .get_column_at(position + 2)
                .unwrap()
                .expression()
                .unwrap();
            assert!(matches!(expression, SemScalarExpr::Constrained(_)));
            let resolved = expression
                .operator_declaration()
                .expect("finalized comparison");
            let named = OperatorIdentity::bound(resolved.name(), Some(ty), ty);
            assert_eq!(resolved.operands().right(), &ty.bind_if_known(&context));
            for identity in [resolved, &named] {
                assert_eq!(service.search_strategies(identity, &family), Some(vec![3]));
            }
        }
        Ok(())
    }

    #[test]
    fn registration_keys_follow_schema_renames_without_mutating_the_parent()
    -> testresult::TestResult {
        use crate::context::ParseContext;
        // The real builtin function and bound integer ID are shared with the child.
        let parent = test_helpers::apply(
            test_helpers::schema_creation_child(heavy::selected_root()?),
            "CREATE SCHEMA ops;
             CREATE SCHEMA families;
             CREATE ACCESS METHOD btree TYPE INDEX HANDLER pg_catalog.bthandler;
             CREATE OPERATOR ops.=== (LEFTARG=int, RIGHTARG=int, FUNCTION=pg_catalog.int4eq);
             CREATE OPERATOR FAMILY families.f USING btree;
             ALTER OPERATOR FAMILY families.f USING btree ADD OPERATOR 3 ops.=== (int,int);
             CREATE OPERATOR FAMILY ops.f USING btree;
             ALTER OPERATOR FAMILY ops.f USING btree ADD OPERATOR 3 ops.=== (int,int);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA families RENAME TO moved;",
        )?
        .freeze();
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(moved.clone()),
            "ALTER SCHEMA ops RENAME TO renamed;",
        )?
        .freeze();
        let integer = PgBuiltInType::int4();
        for (snapshot, schema, other) in [
            (&parent, "ops", "families"),
            (&moved, "ops", "moved"),
            (&renamed, "renamed", "moved"),
        ] {
            let service = OperatorLookupService::new(snapshot);
            let name = OperatorName::from_parts(Some(schema), "===");
            let (operator, _) = service.exact(&name, Some(&integer), &integer).unwrap();
            let entries = service.search_registrations(&operator, "btree");
            assert_eq!(entries.len(), 2);
            for family_schema in [schema, other] {
                let key =
                    OperatorFamilyKey::new(FullName::with_schema(family_schema, "f"), "btree");
                assert_eq!(service.search_strategies(&operator, &key), Some(vec![3]));
            }
        }
        let (old, _) = OperatorLookupService::new(&parent)
            .exact(
                &OperatorName::from_parts(Some("ops"), "==="),
                Some(&integer),
                &integer,
            )
            .unwrap();
        assert!(
            OperatorLookupService::new(&renamed)
                .search_registrations(&old, "btree")
                .is_empty()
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
                    .iter()
                    .any(|entry| entry.family() == &family && entry.strategy() == 3),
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
        let kind = OperatorKind::from_operands(left, right)?;
        let mut visible = match kind {
            OperatorKind::Binary => OperatorDefinition::Binary(Vec::new()),
            OperatorKind::LeftUnary => OperatorDefinition::LeftUnary(Vec::new()),
            OperatorKind::RightUnary => OperatorDefinition::RightUnary(Vec::new()),
        };
        for (position, key) in operator_search_keys(self.0, name).into_iter().enumerate() {
            let Some(operator) = self.0.get_operator_op(&key, kind) else {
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

#[cfg(test)]
mod test_visible {
    use crate::{
        names::OperatorName,
        sem::{BinaryOperatorDefinition, OperatorDefinition, OperatorLookupService, PgBuiltInType},
        test_helpers::lookup_context,
    };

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

    pub(crate) fn partition_equality(
        &self,
        ty: &TypeReference,
        method: &str,
        class: Option<&FullName>,
    ) -> Option<OperatorIdentity> {
        let strategy = if method == "hash" {
            OperatorFamilyStrategy::HASH_EQUALITY
        } else {
            OperatorFamilyStrategy::BTREE_EQUALITY
        };
        if let Some(name) = class {
            let definition = self.0.operator_class_definition(name, method)?;
            let key = OperatorFamilyKey::new(definition.family().qualified_name(), method);
            let input = definition.input_reference();
            let input = self.0.resolve_bound_type(&input).unwrap_or(input);
            return self.0.operator_family(&key)?.operator_at(strategy, &input);
        }
        let base = CommonType::base_type(self.0, ty);
        let classes = OperatorClasses::new(self.0.operator_classes());
        self.family_equality(&classes, &base, method, strategy)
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
            && self.search_members(declaration).any(|entry| {
                let family = entry.family();
                let strategy = entry.strategy();
                family.method() == "btree"
                    && OperatorFamilyStrategy::is_ordering(strategy)
                    && self.0.operator_family(family).is_some_and(|family| {
                        family
                            .operator_at(OperatorFamilyStrategy::BTREE_EQUALITY, input)
                            .is_some()
                    })
            })
    }
}

#[cfg(test)]
mod test_supports_ordering {
    use crate::{
        names::OperatorName,
        sem::{OperatorLookupService, PgBuiltInType},
        test_helpers::{self, heavy},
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
}
