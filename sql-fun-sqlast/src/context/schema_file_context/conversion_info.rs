use std::sync::Arc;

use crate::{
    catalog_objects::Conversion,
    context::{
        ConversionInfoRead, ConversionInfoWrite, ExtensionInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AnalysisError, ConversionDefinition, ConversionId, DefaultConversionKey, DropConversion,
        ExtensionMembershipChange, OwnershipIdentity,
    },
};

impl ConversionInfoRead for SchemaCatalog {
    fn conversion(&self, name: &FullName) -> Option<&Conversion> {
        self.conversions.get(name)
    }

    fn conversion_by_id(&self, id: ConversionId) -> Option<&Conversion> {
        self.conversions.by_id(id)
    }

    fn default_conversion(&self, key: &DefaultConversionKey) -> Option<&FullName> {
        self.conversions.default_name(key)
    }
}

impl ConversionInfoWrite for SchemaFileContext {
    fn apply_drop_conversion(mut self, statement: &DropConversion) -> Result<Self, AnalysisError> {
        if let Some(removals) = statement.removals() {
            removals.apply(
                &mut self,
                DependencyRemovalSource::from_conversion_drop(statement.source()),
            )?;
        }
        Ok(self)
    }

    fn register_conversion(mut self, definition: &ConversionDefinition) -> Self {
        let definition = Conversion::from_definition(definition, &self);
        let name = definition.name();
        self.inner.catalog.conversions.insert(&definition);
        let action = DependentConversion::registration(definition.id(), DependencyKind::Normal);
        self.register_dependency(
            DependencyIdentity::opaque(definition.callback()),
            action.clone(),
        );
        self.inner.catalog.register_namespace(name, action);
        self.record_extension_member(&OwnershipIdentity::Conversion(definition.id()));
        self
    }
}

#[derive(Debug)]
pub(crate) struct DependentConversion(ConversionId);

impl DependentConversion {
    pub(crate) fn drop_registration(id: ConversionId) -> DependencyRegistration {
        Self::registration(id, DependencyKind::Normal)
    }

    pub(super) fn registration(id: ConversionId, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(DependencyIdentity::Conversion(id), kind, Arc::new(Self(id)))
    }
}

impl CatalogDependent for DependentConversion {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if context.conversion_by_id(self.0).is_none() {
            return Ok(());
        }
        let member = OwnershipIdentity::Conversion(self.0);
        if let Some(extension) = context.recorded_extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .conversions
            .remove(self.0, source.source_span());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        catalog_objects::Conversion,
        context::{
            BaseParseContext, ConversionInfoRead, ExtensionInfoRead, FrozenBaseContext,
            ParseContext, SchemaFileContext,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{AnalysisError, AnalysisProblem, OwnershipIdentity},
        test_helpers,
    };

    #[test]
    fn unqualified_drop_masks_only_the_visible_inherited_conversion() -> testresult::TestResult {
        let parent = test_helpers::apply(
            test_helpers::conversion_context(),
            "CREATE SCHEMA other;
             CREATE DEFAULT CONVERSION public.probe FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
             CREATE DEFAULT CONVERSION other.probe FOR 'KOI8R' TO 'WIN1251' FROM public.callback;",
        )?
        .freeze();
        let public = FullName::with_schema("public", "probe");
        let other = FullName::with_schema("other", "probe");
        let visible = parent.conversion(&public).unwrap();
        let id = visible.id();
        let key = visible.default_key().unwrap();
        let mut context = test_helpers::schema_creation_child(parent.clone());
        context.set_search_path(&test_helpers::search_path(&["public", "other"]));
        let context = test_helpers::apply(context, "DROP CONVERSION probe RESTRICT;")?;
        assert!(context.conversion(&public).is_none());
        assert!(context.conversion_by_id(id).is_none());
        assert!(context.conversion(&other).is_some());
        assert!(context.default_conversion(&key).is_none());
        assert!(
            context
                .direct_dependencies(&DependencyIdentity::Conversion(id))
                .is_empty()
        );
        assert_eq!(parent.default_conversion(&key), Some(&public));
        Ok(())
    }

    #[rstest::rstest]
    #[case::extension("DROP EXTENSION conversion_probe")]
    #[case::schema("DROP SCHEMA dst CASCADE")]
    fn renamed_conversion_is_removed_by_id(#[case] drop: &str) -> testresult::TestResult {
        let parent = test_helpers::apply(
            test_helpers::conversion_context(),
            r#"CREATE SCHEMA src;
             CREATE EXTENSION conversion_probe;
             CREATE DEFAULT CONVERSION src."m.em" FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
             ALTER EXTENSION conversion_probe ADD CONVERSION src."m.em";"#,
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let old_name = FullName::with_schema("src", "m.em");
        let new_name = FullName::with_schema("dst", "m.em");
        let original = parent.conversion(&old_name).unwrap();
        let id = original.id();
        let member = OwnershipIdentity::Conversion(id);
        let dependency = DependencyIdentity::Conversion(id);
        let renamed = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "ALTER SCHEMA src RENAME TO dst;",
        )?;
        assert!(renamed.problems().is_empty(), "{:?}", renamed.problems());
        let moved = renamed.conversion_by_id(id).unwrap();
        let new_default = moved.default_key().unwrap();
        assert_eq!(moved.name(), &new_name);
        assert_eq!(moved.encodings(), original.encodings());
        assert_eq!(moved.callback(), original.callback());
        assert!(renamed.conversion(&old_name).is_none());
        assert!(
            renamed
                .default_conversion(&original.default_key().unwrap())
                .is_none()
        );
        assert_eq!(renamed.default_conversion(&new_default), Some(&new_name));
        assert_eq!(
            renamed.extension_membership(&member),
            Some("conversion_probe")
        );
        assert!(
            renamed
                .dependency_targets(&dependency)
                .contains(&DependencyIdentity::Schema("dst".into()))
        );
        assert!(
            !renamed
                .dependency_targets(&dependency)
                .contains(&DependencyIdentity::Schema("src".into()))
        );

        let removed =
            test_helpers::apply(test_helpers::schema_creation_child(renamed.freeze()), drop)?;
        assert!(removed.problems().is_empty(), "{:?}", removed.problems());
        assert!(removed.conversion_by_id(id).is_none());
        assert!(removed.conversion(&new_name).is_none());
        assert!(removed.default_conversion(&new_default).is_none());
        let descendant = test_helpers::schema_creation_child(removed.freeze());
        let tombstone = descendant
            .inner
            .catalog
            .conversions
            .deleted(&new_name)
            .unwrap();
        assert_eq!(tombstone.id(), id);
        assert_eq!(tombstone.callback(), original.callback());
        assert_eq!(descendant.extension_membership(&member), None);
        assert!(descendant.dependency_targets(&dependency).is_empty());
        assert_eq!(parent.conversion_by_id(id).unwrap().name(), &old_name);
        assert_eq!(
            parent.default_conversion(&original.default_key().unwrap()),
            Some(&old_name)
        );
        assert_eq!(
            parent.extension_membership(&member),
            Some("conversion_probe")
        );
        assert!(parent.conversion(&new_name).is_none());
        Ok(())
    }

    #[test]
    fn cascade_masks_inherited_conversion_and_releases_default_slot() -> testresult::TestResult {
        let parent = test_helpers::apply(
            test_helpers::conversion_context(),
            "CREATE SCHEMA other;
             CREATE EXTENSION conversion_probe;
             CREATE TABLE public.owner (id integer);
             CREATE SEQUENCE public.owner_id_seq OWNED BY public.owner.id;
             ALTER EXTENSION conversion_probe ADD SEQUENCE public.owner_id_seq;
             CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
             CREATE DEFAULT CONVERSION other.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;
             ALTER EXTENSION conversion_probe ADD CONVERSION member;",
        )?
        .freeze();
        let member = FullName::with_schema("public", "member");
        let other = FullName::with_schema("other", "member");
        let parent_definition = parent.conversion(&member).expect("conversion in parent");
        let identity = OwnershipIdentity::Conversion(parent_definition.id());
        let default_key = parent_definition.default_key().unwrap();
        let routine = DependencyIdentity::opaque(parent_definition.callback());
        let conversion = DependencyIdentity::Conversion(parent_definition.id());
        let extension = test_helpers::extension_identity(&parent, "conversion_probe");
        let expected_sources = parent.direct_dependencies(&conversion);
        let expected_dependents = parent.direct_dependents(&conversion);
        assert!(
            expected_sources
                .iter()
                .any(|edge| edge.target() == &extension
                    && edge.kind() == DependencyKind::ExtensionMember)
        );
        assert!(
            expected_sources
                .iter()
                .any(|edge| edge.target() == &routine && edge.kind() == DependencyKind::Normal)
        );
        assert!(
            expected_dependents
                .iter()
                .any(|edge| edge.dependent() == &extension
                    && edge.kind() == DependencyKind::ExtensionOwner)
        );

        let child = reject_duplicate(&parent, parent_definition, &routine, &extension)?;
        let child = test_helpers::apply(child, "DROP TABLE public.owner CASCADE;")?;
        assert!(child.conversion(&member).is_none());
        assert!(child.conversion(&other).is_some());
        assert!(child.default_conversion(&default_key).is_none());
        assert_eq!(child.extension_membership(&identity), None);
        assert!(child.dependency_targets(&conversion).is_empty());
        assert!(child.dependency_targets(&extension).is_empty());
        assert!(child.direct_dependents(&conversion).is_empty());
        assert!(child.direct_dependents(&extension).is_empty());
        assert!(
            child
                .direct_dependents(&routine)
                .iter()
                .all(|edge| edge.dependent() != &conversion)
        );

        let child = test_helpers::apply(
            child,
            r#"CREATE DEFAULT CONVERSION public.member
             FOR 'KOI8-R' TO 'windows-1251' FROM public."Mixed.name";"#,
        )?;
        let recreated = child.conversion(&member).expect("recreated conversion");
        assert_eq!(recreated.callback(), &["public", "Mixed.name"]);
        let recreated_identity = DependencyIdentity::Conversion(recreated.id());
        assert_ne!(recreated_identity, conversion);
        assert!(child.conversion_by_id(parent_definition.id()).is_none());
        assert!(child.inner.catalog.conversions.deleted(&member).is_none());
        let replacement = DependencyIdentity::opaque(recreated.callback());
        assert_ne!(replacement, routine);
        assert_eq!(child.default_conversion(&default_key), Some(&member));
        assert_eq!(
            child.dependency_targets(&recreated_identity),
            &[
                replacement.clone(),
                DependencyIdentity::Schema("public".into())
            ]
        );
        assert_eq!(
            child.direct_dependencies(&recreated_identity)[..1],
            child.direct_dependents(&replacement)
        );
        assert!(child.direct_dependents(&recreated_identity).is_empty());
        assert!(
            child
                .direct_dependents(&routine)
                .iter()
                .all(|edge| edge.dependent() != &conversion)
        );
        assert_eq!(
            child.extension_membership(&OwnershipIdentity::Conversion(recreated.id())),
            None
        );

        assert!(parent.conversion(&member).is_some());
        assert_eq!(parent.default_conversion(&default_key), Some(&member));
        assert_eq!(
            parent.extension_membership(&identity),
            Some("conversion_probe")
        );
        assert_eq!(parent.direct_dependencies(&conversion), expected_sources);
        assert_eq!(parent.direct_dependents(&conversion), expected_dependents);
        Ok(())
    }

    fn reject_duplicate(
        parent: &FrozenBaseContext,
        member: &Conversion,
        routine: &DependencyIdentity,
        extension: &DependencyIdentity,
    ) -> Result<SchemaFileContext, AnalysisError> {
        let default_key = member.default_key().unwrap();
        let conversion = DependencyIdentity::Conversion(member.id());
        let reuse = FullName::with_schema("public", "reuse");
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(parent.clone()),
            "CREATE DEFAULT CONVERSION public.reuse
             FOR 'KOI8-R' TO 'windows-1251' FROM public.callback;",
        )?;
        assert!(matches!(
            child.problems().last(),
            Some(AnalysisProblem::InvalidConversionDeclaration(
                ::sql_fun_core::analysis_problem::ConversionProblem::DuplicateDefault(_),
                _
            ))
        ));
        assert!(child.conversion(&reuse).is_none());
        assert_eq!(child.default_conversion(&default_key), Some(member.name()));
        assert_eq!(
            child.direct_dependencies(&conversion),
            parent.direct_dependencies(&conversion)
        );
        assert_eq!(
            child.direct_dependents(&conversion),
            parent.direct_dependents(&conversion)
        );
        assert_eq!(
            child.direct_dependents(routine),
            parent.direct_dependents(routine)
        );
        assert_eq!(
            child.direct_dependents(extension),
            parent.direct_dependents(extension)
        );
        Ok(child)
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION callback_probe RESTRICT")]
    #[case::cascade("DROP EXTENSION callback_probe CASCADE")]
    fn dropping_callback_owner_preserves_conversion(#[case] sql: &str) -> testresult::TestResult {
        let parent = test_helpers::apply(
            test_helpers::conversion_context(),
            "CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean)
                RETURNS integer AS 'callback_fixture' LANGUAGE C;
             CREATE EXTENSION callback_probe;
             ALTER EXTENSION callback_probe ADD FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean);
             CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;",
        )?
        .freeze();
        let name = FullName::with_schema("public", "member");
        assert!(parent.extension_exists("callback_probe"));
        let definition = parent.conversion(&name).unwrap();
        let key = definition.default_key().unwrap();
        let target = DependencyIdentity::opaque(&["public".into(), "callback".into()]);
        let conversion = DependencyIdentity::Conversion(definition.id());
        let child = test_helpers::apply(test_helpers::schema_creation_child(parent.clone()), sql)?;
        assert!(child.problems().is_empty());
        assert!(!child.extension_exists("callback_probe"));
        assert!(child.conversion(&name).is_some());
        assert_eq!(child.default_conversion(&key), Some(&name));
        assert_eq!(
            child.dependency_targets(&conversion),
            &[target.clone(), DependencyIdentity::Schema("public".into())]
        );
        Ok(())
    }

    #[test]
    fn detaching_preserves_the_default_slot() -> testresult::TestResult {
        let mut install = test_helpers::conversion_context();
        install.enter_extension_script("conversion_probe", Some("public"));
        let installed = test_helpers::apply(
            install,
            "CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM callback;",
        )?
        .freeze();
        let name = FullName::with_schema("public", "member");
        let definition = installed.conversion(&name).unwrap();
        let identity = OwnershipIdentity::Conversion(definition.id());
        assert_eq!(
            installed.extension_membership(&identity),
            Some("conversion_probe")
        );
        assert_eq!(definition.callback(), &["callback"]);
        let key = definition.default_key().unwrap();
        let conversion = DependencyIdentity::Conversion(definition.id());
        let routine = DependencyIdentity::opaque(definition.callback());
        let extension = test_helpers::extension_identity(&installed, "conversion_probe");
        let child = test_helpers::apply(
            test_helpers::schema_creation_child(installed.clone()),
            "ALTER EXTENSION conversion_probe DROP CONVERSION member;",
        )?;
        assert_eq!(child.default_conversion(&key), Some(&name));
        assert_eq!(child.extension_membership(&identity), None);
        assert_eq!(
            child.dependency_targets(&conversion),
            &[routine.clone(), DependencyIdentity::Schema("public".into())]
        );
        assert_eq!(
            child.direct_dependencies(&conversion)[..1],
            child.direct_dependents(&routine)
        );
        assert_eq!(
            child.direct_dependents(&routine),
            installed.direct_dependents(&routine)
        );
        assert!(child.direct_dependents(&conversion).is_empty());
        assert!(child.direct_dependents(&extension).is_empty());
        assert!(!child.dependency_targets(&extension).contains(&conversion));
        assert_eq!(
            installed.extension_membership(&identity),
            Some("conversion_probe")
        );

        let child = test_helpers::apply(child,
            "DROP EXTENSION conversion_probe;
             CREATE DEFAULT CONVERSION public.reuse FOR 'KOI8-R' TO 'WIN1251' FROM public.callback;"
        )?;
        assert_eq!(
            child.dependency_targets(&conversion),
            &[routine, DependencyIdentity::Schema("public".into())]
        );
        assert!(child.conversion(&name).is_some());
        assert_eq!(child.extension_membership(&identity), None);
        assert!(
            child
                .conversion(&FullName::with_schema("public", "reuse"))
                .is_none()
        );
        Ok(())
    }
}
