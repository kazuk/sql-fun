use std::{collections::HashMap, sync::Arc};

use crate::{
    ast::ObjectKind,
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
        AnalysisError, ConversionDefinition, DefaultConversionKey, ExtensionMembershipChange,
        OwnershipIdentity,
    },
};

#[derive(Clone, Debug, Default)]
pub(super) struct ConversionLayer {
    definitions: HashMap<FullName, Option<ConversionDefinition>>,
    defaults: HashMap<DefaultConversionKey, Option<FullName>>,
}

impl ConversionLayer {
    pub(super) fn move_binding(
        &mut self,
        old: &FullName,
        new: &FullName,
        definition: ConversionDefinition,
    ) {
        if let Some(key) = definition.default_key()
            && let (Some(source), Some(destination)) = (old.schema(), new.schema())
        {
            self.defaults
                .insert(DefaultConversionKey::new(source, key.encodings()), None);
            self.defaults.insert(
                DefaultConversionKey::new(destination, key.encodings()),
                Some(new.clone()),
            );
        }
        self.definitions.insert(old.clone(), None);
        self.definitions.insert(new.clone(), Some(definition));
    }

    fn insert(&mut self, definition: &ConversionDefinition) {
        if let Some(key) = definition.default_key() {
            self.defaults.insert(key, Some(definition.name().clone()));
        }
        self.definitions
            .insert(definition.name().clone(), Some(definition.clone()));
    }

    fn remove(&mut self, definition: &ConversionDefinition) {
        if let Some(key) = definition.default_key() {
            self.defaults.insert(key, None);
        }
        self.definitions.insert(definition.name().clone(), None);
    }
}

impl ConversionInfoRead for SchemaCatalog {
    fn conversion(&self, name: &FullName) -> Option<&ConversionDefinition> {
        match self.conversions.definitions.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.conversion(name),
        }
    }

    fn default_conversion(&self, key: &DefaultConversionKey) -> Option<&FullName> {
        match self.conversions.defaults.get(key) {
            Some(local) => local.as_ref(),
            None => self.base.default_conversion(key),
        }
    }
}

impl ConversionInfoWrite for SchemaFileContext {
    fn register_conversion(mut self, definition: &ConversionDefinition) -> Self {
        let name = definition.name();
        self.inner.catalog.conversions.insert(definition);
        let action = DependentConversion::registration(name, DependencyKind::Normal);
        self.register_dependency(
            DependencyIdentity::opaque(definition.callback()),
            action.clone(),
        );
        self.inner
            .catalog
            .register_namespace(definition.schema_id(), action);
        self.record_named_extension_member(ObjectKind::CONVERSION, name);
        self
    }
}

#[derive(Debug)]
pub(super) struct DependentConversion(FullName);

impl DependentConversion {
    pub(super) fn registration(name: &FullName, kind: DependencyKind) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Conversion(name.clone()),
            kind,
            Arc::new(Self(name.clone())),
        )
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
        let Some(definition) = context.conversion(&self.0).cloned() else {
            return Ok(());
        };
        let member = OwnershipIdentity::named(ObjectKind::CONVERSION, &self.0);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context.inner.catalog.conversions.remove(&definition);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{
            BaseParseContext, ConversionInfoRead, ExtensionInfoRead, FrozenBaseContext,
            ParseContext, SchemaFileContext,
            dependency::{DependencyIdentity, DependencyKind},
        },
        names::FullName,
        sem::{AnalysisError, AnalysisProblem, ConversionDefinition, OwnershipIdentity},
        test_helpers::{conversion, schema_creation},
    };

    #[test]
    fn cascade_masks_inherited_conversion_and_releases_default_slot() -> testresult::TestResult {
        let parent = schema_creation::apply(
            conversion::context(),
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
        let identity = OwnershipIdentity::named(ObjectKind::CONVERSION, &member);
        let other = FullName::with_schema("other", "member");
        let parent_definition = parent.conversion(&member).expect("conversion in parent");
        let default_key = parent_definition.default_key().unwrap();
        let routine = DependencyIdentity::opaque(parent_definition.callback());
        let conversion = DependencyIdentity::Conversion(member.clone());
        let extension = DependencyIdentity::Extension("conversion_probe".into());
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
        let child = schema_creation::apply(child, "DROP TABLE public.owner CASCADE;")?;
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

        let child = schema_creation::apply(
            child,
            r#"CREATE DEFAULT CONVERSION public.member
             FOR 'KOI8-R' TO 'windows-1251' FROM public."Mixed.name";"#,
        )?;
        let recreated = child.conversion(&member).expect("recreated conversion");
        assert_eq!(recreated.callback(), &["public", "Mixed.name"]);
        let replacement = DependencyIdentity::opaque(recreated.callback());
        assert_ne!(replacement, routine);
        assert_eq!(child.default_conversion(&default_key), Some(&member));
        assert_eq!(
            child.dependency_targets(&conversion),
            &[
                replacement.clone(),
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                )
            ]
        );
        assert_eq!(
            child.direct_dependencies(&conversion)[..1],
            child.direct_dependents(&replacement)
        );
        assert!(child.direct_dependents(&conversion).is_empty());
        assert!(
            child
                .direct_dependents(&routine)
                .iter()
                .all(|edge| edge.dependent() != &conversion)
        );
        assert_eq!(child.extension_membership(&identity), None);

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
        member: &ConversionDefinition,
        routine: &DependencyIdentity,
        extension: &DependencyIdentity,
    ) -> Result<SchemaFileContext, AnalysisError> {
        let default_key = member.default_key().unwrap();
        let conversion = DependencyIdentity::Conversion(member.name().clone());
        let reuse = FullName::with_schema("public", "reuse");
        let rejected_conversion = DependencyIdentity::Conversion(reuse.clone());
        let child = schema_creation::apply(
            schema_creation::child(parent.clone()),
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
        assert!(child.dependency_targets(&rejected_conversion).is_empty());

        assert!(child.direct_dependents(&rejected_conversion).is_empty());
        Ok(child)
    }

    #[rstest::rstest]
    #[case::restrict("DROP EXTENSION callback_probe RESTRICT")]
    #[case::cascade("DROP EXTENSION callback_probe CASCADE")]
    fn dropping_callback_owner_preserves_conversion(#[case] sql: &str) -> testresult::TestResult {
        let parent = schema_creation::apply(
            conversion::context(),
            "CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean)
                RETURNS integer AS 'callback_fixture' LANGUAGE C;
             CREATE EXTENSION callback_probe;
             ALTER EXTENSION callback_probe ADD FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean);
             CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;",
        )?
        .freeze();
        let name = FullName::with_schema("public", "member");
        assert!(parent.extension_exists("callback_probe"));
        let key = parent.conversion(&name).unwrap().default_key().unwrap();
        let target = DependencyIdentity::opaque(&["public".into(), "callback".into()]);
        let conversion = DependencyIdentity::Conversion(name.clone());
        let child = schema_creation::apply(schema_creation::child(parent.clone()), sql)?;
        assert!(child.problems().is_empty());
        assert!(!child.extension_exists("callback_probe"));
        assert!(child.conversion(&name).is_some());
        assert_eq!(child.default_conversion(&key), Some(&name));
        assert_eq!(
            child.dependency_targets(&conversion),
            &[
                target.clone(),
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                )
            ]
        );
        Ok(())
    }

    #[test]
    fn detaching_preserves_the_default_slot() -> testresult::TestResult {
        let mut install = conversion::context();
        install.enter_extension_script("conversion_probe", Some("public"));
        let installed = schema_creation::apply(
            install,
            "CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM callback;",
        )?
        .freeze();
        let name = FullName::with_schema("public", "member");
        let identity = OwnershipIdentity::named(ObjectKind::CONVERSION, &name);
        assert_eq!(
            installed.extension_membership(&identity),
            Some("conversion_probe")
        );
        let definition = installed.conversion(&name).unwrap();
        assert_eq!(definition.callback(), &["callback"]);
        let key = definition.default_key().unwrap();
        let conversion = DependencyIdentity::Conversion(name.clone());
        let routine = DependencyIdentity::opaque(definition.callback());
        let extension = DependencyIdentity::Extension("conversion_probe".into());
        let child = schema_creation::apply(
            schema_creation::child(installed.clone()),
            "ALTER EXTENSION conversion_probe DROP CONVERSION member;",
        )?;
        assert_eq!(child.default_conversion(&key), Some(&name));
        assert_eq!(child.extension_membership(&identity), None);
        assert_eq!(
            child.dependency_targets(&conversion),
            &[
                routine.clone(),
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                )
            ]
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

        let child = schema_creation::apply(child,
            "DROP EXTENSION conversion_probe;
             CREATE DEFAULT CONVERSION public.reuse FOR 'KOI8-R' TO 'WIN1251' FROM public.callback;"
        )?;
        assert_eq!(
            child.dependency_targets(&conversion),
            &[
                routine,
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&child, "public").unwrap()
                )
            ]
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
