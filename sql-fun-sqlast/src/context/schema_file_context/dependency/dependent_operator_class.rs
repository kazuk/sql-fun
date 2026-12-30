use std::sync::Arc;

use crate::{
    context::{
        BaseParseContext, OperatorFamilyInfoRead, ParseContext, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::view_info::DependentView,
    },
    names::FullName,
    sem::{
        AnalysisError, CascadeTarget, DropOperator, OperatorFamilyKey, OperatorIdentity,
        OwnershipIdentityLegacy,
    },
};

#[derive(Debug)]
pub struct DependentOperatorClass(DependencyIdentity);

impl DependentOperatorClass {
    pub fn drop_registration(
        name: &FullName,
        method: &str,
        context: &impl ParseContext,
    ) -> DependencyRegistration {
        Self::registration(
            DependencyIdentity::operator_class(context, name, method),
            DependencyKind::Normal,
        )
    }

    pub fn extension_registration(
        member: &OwnershipIdentityLegacy,
        context: &impl BaseParseContext,
    ) -> Option<DependencyRegistration> {
        let method = member.access_method()?;
        Some(Self::registration(
            DependencyIdentity::BoundOperatorClass(
                context.operator_class_id(member.name(), method)?,
            ),
            DependencyKind::ExtensionMember,
        ))
    }

    pub fn registration(
        identity: DependencyIdentity,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(identity.clone(), kind, Arc::new(Self(identity)))
    }

    pub const fn new(identity: DependencyIdentity) -> Self {
        Self(identity)
    }
}

impl CatalogDependent for DependentOperatorClass {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(class) = context.inner.catalog.class_dependency_definition(&self.0) else {
            return AnalysisError::raise_unexpected_input("dependent operator class is missing");
        };
        let id = class.id();
        let name = class.qualified_name();
        let method = class.access_method().to_owned();
        let key = OperatorFamilyKey::new(class.family().qualified_name(), &method);
        // A family dropped by this plan must retain its complete pre-drop membership.
        if !source.removes_operator_family(&key, context) {
            let Some(mut family) = context.operator_family(&key).cloned() else {
                return AnalysisError::raise_unexpected_input(
                    "dependent operator family is missing",
                );
            };
            family.remove_class_members(&name, id);
            context.inner.catalog.store_operator_family(&family);
        }
        if let Some(id) = id {
            context.remove_operator_class_binding(id, source.source_span());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ConflictInfoRead, IndexInfoRead, OperatorFamilyInfoRead, ParseContext},
        names::FullName,
        sem::PgBuiltInType,
        test_helpers::{Masters, apply, schema_creation_child},
    };

    #[test]
    fn moved_class_keeps_index_dependency_after_name_reuse() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let parent = apply(schema_creation_child(builtin.freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE SCHEMA original;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG=integer, RIGHTARG=integer, FUNCTION=matches);
             CREATE OPERATOR CLASS original.cls FOR TYPE integer USING btree
               AS OPERATOR 3 public.=== (integer, integer);
             CREATE TABLE public.items (value integer);
             CREATE INDEX items_idx ON public.items (value original.cls);")?.freeze();
        let old = FullName::with_schema("original", "cls");
        let new = FullName::with_schema("moved", "cls");
        let index = FullName::with_schema("public", "items_idx");
        let original = parent.operator_class_id(&old, "btree").unwrap();
        let moved = apply(
            schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE OPERATOR CLASS original.cls FOR TYPE integer USING btree
               AS OPERATOR 3 public.=== (integer, integer);",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(moved.operator_class_id(&new, "btree"), Some(original));
        assert_ne!(moved.operator_class_id(&old, "btree"), Some(original));
        let moved = apply(
            moved,
            "DROP OPERATOR CLASS original.cls USING btree RESTRICT;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert!(moved.get_index_impl(&index).is_some());
        let blocked = apply(moved, "DROP OPERATOR CLASS moved.cls USING btree RESTRICT;")?;
        assert_eq!(blocked.problems().len(), 1);
        let removed = apply(
            blocked,
            "DROP OPERATOR CLASS moved.cls USING btree CASCADE;",
        )?;
        assert!(removed.operator_class_definition(&new, "btree").is_none());
        assert!(removed.get_index_impl(&index).is_none());
        assert_eq!(parent.operator_class_id(&old, "btree"), Some(original));
        Ok(())
    }
}

impl SchemaFileContext {
    pub(crate) fn plan_operator_dependents(
        context: &impl ParseContext,
        identity: &OperatorIdentity,
    ) -> Vec<DependencyRegistration> {
        let mut edges = Vec::new();
        for action in DropOperator::direct_dependent_removals(context, identity) {
            match action.target() {
                CascadeTarget::View(id) => edges.push(DependencyRegistration::new(
                    DependencyIdentity::View(id),
                    DependencyKind::Normal,
                    Arc::new(DependentView::new(id)),
                )),
                CascadeTarget::OperatorFamily(..) => {
                    edges.extend(action.operator_class_dependencies().iter().cloned().map(
                        |class| DependentOperatorClass::registration(class, DependencyKind::Normal),
                    ));
                }
            }
        }
        edges
    }
}
