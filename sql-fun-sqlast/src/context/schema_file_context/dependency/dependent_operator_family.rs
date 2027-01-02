use std::sync::Arc;

use crate::{
    ast::ObjectKind,
    context::{
        BaseParseContext, ExtensionInfoRead, OperatorFamilyInfoRead, SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource, OperatorFamilySortIdentity,
        },
    },
    sem::{
        AnalysisError, ExtensionMembershipChange, OperatorFamilyId, OperatorFamilyKey,
        OwnershipIdentity, OwnershipIdentityLegacy,
    },
};

#[derive(Debug)]
pub struct DependentOperatorFamily(OperatorFamilyId);

impl DependentOperatorFamily {
    pub fn drop_registration(id: OperatorFamilyId) -> DependencyRegistration {
        Self::registration(id, DependencyKind::Normal)
    }

    pub fn extension_registration(
        member: &OwnershipIdentityLegacy,
        context: &impl BaseParseContext,
    ) -> Option<DependencyRegistration> {
        let key = OperatorFamilyKey::new(member.name().clone(), member.access_method()?);
        Some(Self::registration(
            context.operator_family_id(&key)?,
            DependencyKind::ExtensionMember,
        ))
    }

    pub fn registration(id: OperatorFamilyId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::OperatorFamily(id),
            kind,
            Arc::new(Self(id)),
        )
    }
}

impl CatalogDependent for DependentOperatorFamily {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(key) = context
            .operator_family_by_id(self.0)
            .map(|family| family.key().clone())
        else {
            return Ok(());
        };
        let member = OwnershipIdentity::with_access_method(
            ObjectKind::OPERATOR_FAMILY,
            key.name(),
            key.method(),
        );
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        let catalog = &mut context.inner.catalog;
        catalog.clear_operator_family_registrations(&key);
        catalog.operator_families.remove(&key, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod test_operator_family_removal {
    use crate::{
        StringSpan,
        ast::ObjectKind,
        context::{
            ConflictInfoRead, ExtensionInfoRead, IndexInfoRead, MutSourcePathWithSpan,
            OperatorFamilyInfoRead, OperatorInfoRead, ParseContext, SearchPathWrite,
            dependency::{
                DependencyIdentity, DependencyInfoRead, DependencyKind, OperatorFamilySortIdentity,
            },
        },
        names::{FullName, SchemaName},
        sem::{OperatorFamilyKey, OwnershipIdentity, PgBuiltInType, SourcePathWithSpan},
        test_helpers,
        test_helpers::Masters,
    };
    use std::sync::Arc;

    #[rstest::rstest]
    #[case::restrict("DROP OPERATOR FAMILY moved.probe USING btree RESTRICT;")]
    #[case::cascade("DROP OPERATOR FAMILY moved.probe USING btree CASCADE;")]
    fn moved_family_keeps_class_dependency_after_name_reuse(
        #[case] sql: &str,
    ) -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let parent = test_helpers::apply(test_helpers::schema_creation_child(builtin.freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE SCHEMA original;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG=integer, RIGHTARG=integer, FUNCTION=matches);
             CREATE OPERATOR FAMILY original.probe USING btree;
             CREATE OPERATOR CLASS public.cls FOR TYPE integer USING btree FAMILY original.probe
               AS OPERATOR 3 public.=== (integer, integer);")?.freeze();
        let old = OperatorFamilyKey::new(FullName::with_schema("original", "probe"), "btree");
        let new = OperatorFamilyKey::new(FullName::with_schema("moved", "probe"), "btree");
        let original = parent.operator_family_id(&old).unwrap();
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE OPERATOR FAMILY original.probe USING btree;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(moved.operator_family_id(&new), Some(original));
        assert_ne!(moved.operator_family_id(&old), Some(original));
        let moved = test_helpers::apply(
            moved,
            "DROP OPERATOR FAMILY original.probe USING btree RESTRICT;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let class = FullName::with_schema("public", "cls");
        assert!(moved.operator_class_definition(&class, "btree").is_some());
        let removed = test_helpers::apply(moved, sql)?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.operator_class_definition(&class, "btree").is_none());
        assert_eq!(parent.operator_family_id(&old), Some(original));
        Ok(())
    }

    #[test]
    fn family_mutations_keep_moved_operator_binding_after_name_reuse() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let parent = test_helpers::apply(test_helpers::schema_creation_child(builtin.freeze()),
            "CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA original;
             CREATE FUNCTION public.matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR original.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.matches);
             CREATE OPERATOR public.@@@ (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.matches);
             CREATE OPERATOR FAMILY public.probe USING gist;
             ALTER OPERATOR FAMILY public.probe USING gist ADD OPERATOR 1 original.=== (integer, integer);")?.freeze();
        let key = OperatorFamilyKey::new(FullName::with_schema("public", "probe"), "gist");
        let original = parent
            .operator_family(&key)
            .unwrap()
            .removal_registrations(&parent)[0]
            .operator();
        let moved = test_helpers::apply(test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE OPERATOR original.=== (LEFTARG=integer, RIGHTARG=integer, FUNCTION=public.matches);
             ALTER OPERATOR FAMILY public.probe USING gist ADD OPERATOR 2 public.@@@ (integer, integer);
             ALTER OPERATOR FAMILY public.probe USING gist DROP OPERATOR 2 (integer, integer);")?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        let family = moved.operator_family(&key).unwrap();
        assert_eq!(family.member_count(), 1);
        assert_eq!(family.removal_registrations(&moved)[0].operator(), original);
        let replaced = test_helpers::apply(
            moved,
            "DROP OPERATOR original.=== (integer, integer) CASCADE;",
        )?;
        assert_eq!(replaced.operator_family(&key).unwrap().member_count(), 1);
        let removed = test_helpers::apply(
            replaced,
            "DROP OPERATOR moved.=== (integer, integer) CASCADE;",
        )?;
        assert_eq!(removed.operator_family(&key).unwrap().member_count(), 0);
        assert_eq!(parent.operator_family(&key).unwrap().member_count(), 1);
        Ok(())
    }

    #[test]
    fn moved_sort_family_removes_only_its_own_members() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let parent = test_helpers::apply(test_helpers::schema_creation_child(builtin.freeze()),
            "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA original;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG=integer, RIGHTARG=integer, FUNCTION=matches);
             CREATE OPERATOR FAMILY original.sorter USING btree;
             CREATE OPERATOR FAMILY public.consumer USING gist;
             ALTER OPERATOR FAMILY public.consumer USING gist
               ADD OPERATOR 1 public.=== (integer, integer) FOR ORDER BY original.sorter;")?.freeze();
        let consumer = OperatorFamilyKey::new(FullName::with_schema("public", "consumer"), "gist");
        let moved = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA original RENAME TO moved;
             CREATE SCHEMA original;
             CREATE OPERATOR FAMILY original.sorter USING btree;
             DROP OPERATOR FAMILY original.sorter USING btree;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        assert_eq!(moved.operator_family(&consumer).unwrap().member_count(), 1);
        let removed = test_helpers::apply(moved, "DROP OPERATOR FAMILY moved.sorter USING btree;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert_eq!(
            removed.operator_family(&consumer).unwrap().member_count(),
            0
        );
        assert_eq!(parent.operator_family(&consumer).unwrap().member_count(), 1);
        Ok(())
    }

    #[test]
    fn drop_operator_family_follows_registered_class_dependencies() -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let context = test_helpers::apply(context,
        "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA other;
             CREATE OPERATOR FAMILY other.family USING btree;
             CREATE OPERATOR FAMILY public.family USING gist;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE FUNCTION matches(boolean, boolean) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = boolean, RIGHTARG = boolean, FUNCTION = matches);
             CREATE OPERATOR FAMILY public.family USING btree;
             ALTER OPERATOR FAMILY public.family USING btree ADD OPERATOR 3 === (boolean, boolean);
             CREATE OPERATOR CLASS public.cls FOR TYPE integer USING btree
                FAMILY public.family AS OPERATOR 3 === (integer, integer);
             CREATE TABLE public.t (id integer);
             CREATE INDEX ix ON public.t (id public.cls);")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let name = FullName::with_schema("public", "family");
        let key = OperatorFamilyKey::new(name.clone(), "btree");
        let class = FullName::with_schema("public", "cls");
        let index = FullName::with_schema("public", "ix");
        let parent = context.freeze();
        let rejected = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "DROP OPERATOR FAMILY public.family USING btree RESTRICT;",
        )?;
        assert_eq!(rejected.problems().len(), 1);
        assert!(rejected.operator_family(&key).is_some());
        assert!(
            rejected
                .operator_class_definition(&class, "btree")
                .is_some()
        );
        assert!(rejected.get_index_impl(&index).is_some());
        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_search_path(&[SchemaName::from("public")]);
        let original = parent.operator_family(&key).unwrap();
        assert_eq!(original.member_count(), 2);
        let id = parent.operator_family_id(&key).unwrap();
        let operator = parent
            .operator_by_id(original.removal_registrations(&parent)[0].operator())
            .unwrap();
        let source = SourcePathWithSpan::new("explicit.sql", &StringSpan::new(11, 67));
        child.set_source_path_with_span(&source);
        let removed =
            test_helpers::apply(child, "DROP OPERATOR FAMILY family USING btree CASCADE;")?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.operator_family(&key).is_none());
        assert!(removed.operator_class_definition(&class, "btree").is_none());
        assert!(removed.get_index_impl(&index).is_none());
        assert!(
            removed
                .operator_family(&OperatorFamilyKey::new(name, "gist"))
                .is_some()
        );
        assert!(
            removed
                .operator_family(&OperatorFamilyKey::new(
                    FullName::with_schema("other", "family"),
                    "btree"
                ))
                .is_some()
        );
        assert!(parent.operator_family(&key).is_some());
        removed
            .catalog()
            .operator_families
            .assert_deleted(&key, original, &source);
        let removed = test_helpers::schema_creation_child(removed.freeze());
        assert!(removed.operator_family(&key).is_none());
        assert!(removed.operator_family_by_id(id).is_none());
        let recreated =
            test_helpers::apply(removed, "CREATE OPERATOR FAMILY public.family USING btree;")?;
        assert_eq!(recreated.operator_family(&key).unwrap().member_count(), 0);
        assert_ne!(recreated.catalog().operator_families.checked_id(&key), id);
        assert!(!recreated.catalog().operator_families.has_id(id));
        assert!(recreated.operator_registrations(&operator).is_empty());
        assert_eq!(parent.operator_registrations(&operator).len(), 1);
        assert_eq!(parent.operator_family_id(&key).unwrap(), id);
        Ok(())
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION family_probe RESTRICT")]
    #[case::cascade("DROP EXTENSION family_probe CASCADE")]
    fn extension_family_removal_masks_inherited_state(
        #[case] drop: &str,
    ) -> testresult::TestResult {
        let mut builtin = Masters::new().context();
        builtin.setup_type(PgBuiltInType::bool());
        builtin.setup_type(PgBuiltInType::int4());
        let mut context = test_helpers::schema_creation_child(builtin.freeze());
        context.set_search_path(&[SchemaName::from("public")]);
        let mut context = test_helpers::apply(
        context,
        "CREATE ACCESS METHOD btree TYPE INDEX HANDLER handler;
             CREATE ACCESS METHOD gist TYPE INDEX HANDLER handler;
             CREATE SCHEMA other;
             CREATE OPERATOR FAMILY other.family USING btree;
             CREATE OPERATOR FAMILY public.family USING gist;
             CREATE FUNCTION matches(integer, integer) RETURNS boolean LANGUAGE SQL AS 'SELECT true';
             CREATE OPERATOR === (LEFTARG = integer, RIGHTARG = integer, FUNCTION = matches);
             CREATE OPERATOR FAMILY public.consumer USING gist;",
    )?;
        context.enter_extension_script("family_probe", Some("public"));
        let install = test_helpers::apply(
            context,
            "CREATE OPERATOR CLASS public.family FOR TYPE integer USING btree
                 AS OPERATOR 3 === (integer, integer);",
        )?;
        assert!(install.problems().is_empty(), "{:?}", install.problems());
        let install = install.freeze();

        let name = FullName::with_schema("public", "family");
        let key = OperatorFamilyKey::new(name.clone(), "btree");
        let other_method = OperatorFamilyKey::new(name.clone(), "gist");
        let other_schema =
            OperatorFamilyKey::new(FullName::with_schema("other", "family"), "btree");
        let loose_consumer =
            OperatorFamilyKey::new(FullName::with_schema("public", "consumer"), "gist");
        let class_name = FullName::with_schema("public", "ordering_class");
        let class_consumer = OperatorFamilyKey::new(class_name.clone(), "gist");
        let member =
            OwnershipIdentity::with_access_method(ObjectKind::OPERATOR_FAMILY, &name, "btree");
        let family = DependencyIdentity::OperatorFamily(install.operator_family_id(&key).unwrap());
        let extension = test_helpers::extension_identity(&install, "family_probe");
        assert_eq!(install.extension_membership(&member), Some("family_probe"));
        let detached = test_helpers::apply(
            test_helpers::schema_creation_child(install),
            "ALTER EXTENSION family_probe DROP OPERATOR FAMILY public.family USING btree;",
        )?;
        assert!(detached.problems().is_empty(), "{:?}", detached.problems());
        assert_eq!(detached.extension_membership(&member), None);
        assert!(detached.operator_family(&key).is_some());
        let parent = test_helpers::apply(
            detached,
            "ALTER EXTENSION family_probe ADD OPERATOR FAMILY family USING btree;
             ALTER OPERATOR FAMILY public.consumer USING gist
                ADD OPERATOR 1 === (integer, integer) FOR ORDER BY public.family;
             CREATE OPERATOR CLASS public.ordering_class FOR TYPE integer USING gist AS
                OPERATOR 1 === (integer, integer) FOR ORDER BY public.family,
                OPERATOR 2 === (integer, integer);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        assert_eq!(parent.extension_membership(&member), Some("family_probe"));
        let parent = parent.freeze();
        let sort_members = [&loose_consumer, &class_consumer].map(|consumer| {
            DependencyIdentity::OperatorFamilySortMembers(Arc::new(
                OperatorFamilySortIdentity::new(
                    parent.operator_family_id(consumer).unwrap(),
                    parent.operator_family_id(&key).unwrap(),
                ),
            ))
        });
        let removed_class = DependencyIdentity::operator_class(&parent, &name, "btree");
        let preserved_class = DependencyIdentity::operator_class(&parent, &class_name, "gist");
        let removed_identities = [&family, &extension, &removed_class]
            .into_iter()
            .chain(&sort_members);
        let parent_edges: Vec<_> = removed_identities
            .clone()
            .map(|identity| {
                (
                    parent.direct_dependents(identity),
                    parent.direct_dependencies(identity),
                )
            })
            .collect();
        for sort_member in &sort_members {
            let edges = parent.direct_dependencies(sort_member);
            assert_eq!(edges.len(), 1);
            assert_eq!(edges[0].target(), &family);
            assert_eq!(edges[0].kind(), DependencyKind::Owned);
        }
        assert!(parent.dependency_targets(&removed_class).contains(&family));
        assert!(parent.dependency_targets(&family).contains(&extension));
        assert!(parent.dependency_targets(&extension).contains(&family));

        let source = SourcePathWithSpan::new("extension.sql", &StringSpan::new(13, 70));
        let mut child = test_helpers::schema_creation_child(parent.clone());
        child.set_source_path_with_span(&source);
        let child = test_helpers::apply(child, drop)?;
        assert!(child.problems().is_empty(), "{:?}", child.problems());

        child.catalog().operator_families.assert_deleted(
            &key,
            parent.operator_family(&key).unwrap(),
            &source,
        );
        child.catalog().operator_classes.assert_deleted(
            parent.operator_class_definition(&name, "btree").unwrap(),
            &source,
        );
        let child = child.freeze();
        let descendant = test_helpers::schema_creation_child(child.clone());
        assert!(descendant.operator_family(&key).is_none());
        assert!(
            descendant
                .operator_class_definition(&name, "btree")
                .is_none()
        );
        assert!(child.operator_family(&other_method).is_some());
        assert!(child.operator_family(&other_schema).is_some());
        assert_eq!(
            child
                .operator_family(&loose_consumer)
                .unwrap()
                .member_count(),
            0
        );
        let class_family = child.operator_family(&class_consumer).unwrap();
        assert_eq!(class_family.member_count(), 1);
        assert!(class_family.sort_families().next().is_none());
        assert!(
            child
                .operator_class_definition(&class_name, "gist")
                .is_some()
        );
        let preserved_family =
            DependencyIdentity::OperatorFamily(parent.operator_family_id(&class_consumer).unwrap());
        assert!(
            child
                .dependency_targets(&preserved_class)
                .contains(&preserved_family)
        );
        assert_eq!(child.extension_membership(&member), None);
        for removed in removed_identities.clone() {
            assert!(
                child.registered_dependents(removed).is_empty(),
                "{removed:?}"
            );
            assert!(child.dependency_targets(removed).is_empty(), "{removed:?}");
        }

        let recreated = test_helpers::apply(
            test_helpers::schema_creation_child(child),
            "CREATE OPERATOR FAMILY public.family USING btree;",
        )?;
        assert!(
            recreated.problems().is_empty(),
            "{:?}",
            recreated.problems()
        );
        assert_eq!(recreated.operator_family(&key).unwrap().member_count(), 0);
        assert_eq!(recreated.extension_membership(&member), None);
        for (identity, (dependents, dependencies)) in removed_identities.zip(parent_edges) {
            assert!(
                recreated.registered_dependents(identity).is_empty(),
                "{identity:?}"
            );
            assert!(
                recreated.dependency_targets(identity).is_empty(),
                "{identity:?}"
            );
            assert_eq!(
                parent.direct_dependents(identity),
                dependents,
                "{identity:?}"
            );
            assert_eq!(
                parent.direct_dependencies(identity),
                dependencies,
                "{identity:?}"
            );
        }
        let replacement =
            DependencyIdentity::OperatorFamily(recreated.operator_family_id(&key).unwrap());
        assert_ne!(replacement, family);
        assert_eq!(
            recreated.dependency_targets(&replacement),
            &[
                DependencyIdentity::AccessMethod("btree".into()),
                DependencyIdentity::Schema("public".into()),
            ]
        );
        assert_eq!(parent.extension_membership(&member), Some("family_probe"));
        assert!(parent.operator_class_definition(&name, "btree").is_some());
        assert_eq!(
            parent
                .operator_family(&loose_consumer)
                .unwrap()
                .member_count(),
            1
        );
        assert_eq!(
            parent
                .operator_family(&class_consumer)
                .unwrap()
                .member_count(),
            2
        );
        Ok(())
    }
}

#[derive(Debug)]
pub struct DependentOperatorFamilySortMembers(Arc<OperatorFamilySortIdentity>);

impl DependentOperatorFamilySortMembers {
    pub fn registration(identity: OperatorFamilySortIdentity) -> DependencyRegistration {
        let identity = Arc::new(identity);
        // GiST and SP-GiST make the sort-family dependency automatic for both
        // ALTER OPERATOR FAMILY and CREATE OPERATOR CLASS members.
        DependencyRegistration::new(
            DependencyIdentity::OperatorFamilySortMembers(Arc::clone(&identity)),
            DependencyKind::Owned,
            Arc::new(Self(identity)),
        )
    }
}

impl CatalogDependent for DependentOperatorFamilySortMembers {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let Some(mut definition) = context
            .operator_family_by_id(self.0.referencing_family())
            .cloned()
        else {
            return Ok(());
        };
        let Some(sort_key) = context
            .operator_family_by_id(self.0.sort_family())
            .map(|family| family.key().clone())
        else {
            return Ok(());
        };
        let key = definition.key().clone();
        if !source.removes_operator_family(&key, context) {
            definition.remove_sort_members(&sort_key);
            context.inner.catalog.store_operator_family(&definition);
        }
        Ok(())
    }
}
