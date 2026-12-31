use std::sync::Arc;

use crate::{
    context::{
        BaseParseContext, OperatorInfoRead, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::OperatorName,
    sem::{
        AnalysisError, CascadeTarget, DropOperator, OperatorId, OperatorIdentity,
        OwnershipIdentityLegacy,
    },
};

#[derive(Debug)]
pub struct DependentOperator(OperatorId);

impl DependentOperator {
    pub fn drop_registration(id: OperatorId) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Operator(id),
            DependencyKind::Normal,
            Arc::new(Self::new(id)),
        )
    }

    pub fn extension_registration(
        member: &OwnershipIdentityLegacy,
        context: &impl BaseParseContext,
    ) -> Option<DependencyRegistration> {
        let [left, Some(right)] = member.arguments()? else {
            return None;
        };
        let name = member.name();
        let identity = OperatorIdentity::from_signature(
            OperatorName::from_parts(
                name.schema().map(|schema| schema.as_str()),
                name.name().as_str(),
            ),
            left.clone(),
            right.clone(),
        );
        let id = context.operator_id(&identity)?;
        Some(DependencyRegistration::new(
            DependencyIdentity::operator(id),
            DependencyKind::ExtensionMember,
            Arc::new(Self(id)),
        ))
    }

    pub const fn new(id: OperatorId) -> Self {
        Self(id)
    }
}

impl CatalogDependent for DependentOperator {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        // Planned views and classes have already been removed. Replay any
        // remaining family registrations for operators added directly to a family.
        let Some(identity) = context.operator_by_id(self.0) else {
            return Ok(());
        };
        for action in DropOperator::direct_dependent_removals(context, &identity) {
            if matches!(action.target(), CascadeTarget::OperatorFamily(..)) {
                action.remove(context, source.source_span())?;
            }
        }
        context.remove_operator(&identity, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{OperatorInfoRead, ParseContext, ViewInfoRead},
        names::{FullName, OperatorName},
        sem::{OperatorIdentity, PgBuiltInType},
        test_helpers::{apply, heavy::postgres_root, postgres, schema_creation_child},
    };

    #[test]
    fn cycle_view_keeps_negator_dependency() -> testresult::TestResult {
        let context = apply(
            schema_creation_child(postgres_root("18")?),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE TYPE public.cycle_mark AS ENUM ('a', 'b');
             CREATE FUNCTION public.mark_eq(public.cycle_mark, public.cycle_mark) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE FUNCTION public.mark_ne(public.cycle_mark, public.cycle_mark) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR public.=== (LEFTARG=public.cycle_mark, RIGHTARG=public.cycle_mark, FUNCTION=public.mark_eq, NEGATOR=OPERATOR(public.!==));
             CREATE OPERATOR public.!== (LEFTARG=public.cycle_mark, RIGHTARG=public.cycle_mark, FUNCTION=public.mark_ne, NEGATOR=OPERATOR(public.===));
             CREATE OPERATOR CLASS public.cycle_ops DEFAULT FOR TYPE public.cycle_mark USING btree AS OPERATOR 3 public.===;
             CREATE VIEW public.cycle_view AS WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n FROM t WHERE false)
               CYCLE n SET mark TO public.cycle_mark 'a' DEFAULT public.cycle_mark 'b' USING path SELECT n, mark FROM t;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let blocked = apply(
            context,
            "DROP OPERATOR public.!== (public.cycle_mark, public.cycle_mark) RESTRICT;",
        )?;
        assert_eq!(blocked.problems().len(), 1, "{:?}", blocked.problems());
        let removed = apply(
            blocked,
            "DROP OPERATOR public.!== (public.cycle_mark, public.cycle_mark) CASCADE;",
        )?;
        assert!(
            removed
                .get_view_impl(&FullName::with_schema("public", "cycle_view"))
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn moved_operator_keeps_dependents_after_name_reuse() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA original;
             CREATE FUNCTION public.combine(integer, integer) RETURNS integer LANGUAGE SQL AS 'SELECT $1';
             CREATE FUNCTION public.combine(bigint, bigint) RETURNS bigint LANGUAGE SQL AS 'SELECT $1';
             CREATE OPERATOR original.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.combine);
             CREATE OPERATOR original.=== (LEFTARG=bigint, RIGHTARG=bigint, FUNCTION=public.combine);
             CREATE VIEW public.items AS SELECT 1 OPERATOR(original.===) 2 AS value;",
        )?.freeze();
        let old = OperatorName::from_parts(Some("original"), "===");
        let new = OperatorName::from_parts(Some("moved"), "===");
        let integer = PgBuiltInType::int4();
        let bigint = PgBuiltInType::int8();
        let signature = OperatorIdentity::bound(&old, Some(&integer), &integer);
        let original = parent.operator_id(&signature).unwrap();
        let bound = signature.with_id(Some(original));
        let other_overload = parent
            .operator_id(&OperatorIdentity::bound(&old, Some(&bigint), &bigint))
            .unwrap();
        let moved = apply(schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE OPERATOR original.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.combine);")?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(bound.bind_in(&moved).id(), Some(original));
        assert_eq!(
            OperatorIdentity::resolve(&new, Some(&integer), &integer, &moved)
                .unwrap()
                .0
                .id(),
            Some(original)
        );
        assert_ne!(
            OperatorIdentity::resolve(&old, Some(&integer), &integer, &moved)
                .unwrap()
                .0
                .id(),
            Some(original)
        );
        assert_eq!(
            moved.operator_id(&OperatorIdentity::bound(&new, Some(&bigint), &bigint)),
            Some(other_overload)
        );
        let moved = apply(
            moved,
            "DROP OPERATOR original.=== (integer, integer) RESTRICT;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let blocked = apply(
            moved,
            "DROP OPERATOR moved.=== (integer, integer) RESTRICT;",
        )?;
        assert_eq!(blocked.problems().len(), 1);
        let removed = apply(
            blocked,
            "DROP OPERATOR moved.=== (integer, integer) CASCADE;",
        )?;
        assert!(
            removed
                .get_view_impl(&FullName::with_schema("public", "items"))
                .is_none()
        );
        assert!(parent.operator_by_id(original).is_some());
        assert!(removed.operator_by_id(other_overload).is_some());
        Ok(())
    }
}
