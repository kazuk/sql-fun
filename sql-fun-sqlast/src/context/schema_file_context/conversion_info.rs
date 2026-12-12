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
    names::{FullName, SchemaName},
    sem::{AnalysisError, ConversionDefinition, ExtensionMembershipChange, OwnershipIdentity},
};

#[derive(Clone, Debug, Default)]
pub(super) struct ConversionLayer {
    definitions: HashMap<FullName, Option<ConversionDefinition>>,
    defaults: HashMap<(SchemaName, &'static str, &'static str), Option<FullName>>,
}

impl ConversionLayer {
    fn set(&mut self, definition: &ConversionDefinition, live: bool) {
        let name = definition.name();
        if definition.is_default() {
            let (source, destination) = definition.encodings();
            let schema = name.schema().expect("qualified conversion").clone();
            self.defaults.insert(
                (schema, source, destination),
                if live { Some(name.clone()) } else { None },
            );
        }
        self.definitions.insert(
            name.clone(),
            if live { Some(definition.clone()) } else { None },
        );
    }
}

impl ConversionInfoRead for SchemaCatalog {
    fn conversion(&self, name: &FullName) -> Option<&ConversionDefinition> {
        match self.conversions.definitions.get(name) {
            Some(local) => local.as_ref(),
            None => self.base.conversion(name),
        }
    }

    fn default_conversion(
        &self,
        schema: &SchemaName,
        encodings: (&'static str, &'static str),
    ) -> Option<&FullName> {
        match self
            .conversions
            .defaults
            .get(&(schema.clone(), encodings.0, encodings.1))
        {
            Some(local) => local.as_ref(),
            None => self.base.default_conversion(schema, encodings),
        }
    }
}

impl ConversionInfoWrite for SchemaFileContext {
    fn register_conversion(mut self, definition: &ConversionDefinition) -> Self {
        let name = definition.name();
        self.inner.catalog.conversions.set(definition, true);
        self.register_dependency(
            DependencyIdentity::Routine(Arc::new(definition.routine().clone())),
            DependentConversion::registration(name, DependencyKind::Normal),
        );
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
        context.inner.catalog.conversions.set(&definition, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::ObjectKind,
        context::{ConversionInfoRead, ExtensionInfoRead, ParseContext},
        names::FullName,
        sem::OwnershipIdentity,
        test_helpers::{conversion, schema_creation},
    };

    #[test]
    fn cascade_masks_inherited_conversion_and_releases_default_slot() -> testresult::TestResult {
        let parent = schema_creation::apply(
            conversion::context(),
            "CREATE SCHEMA other;
             CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean)
                RETURNS integer AS 'callback_fixture' LANGUAGE C;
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
        let reuse = FullName::with_schema("public", "reuse");
        let parent_definition = parent.conversion(&member).expect("conversion in parent");
        assert_eq!(parent_definition.routine().arguments().unwrap().len(), 6);

        let create = "CREATE DEFAULT CONVERSION public.reuse
            FOR 'KOI8-R' TO 'windows-1251' FROM public.callback;";
        let child = schema_creation::apply(schema_creation::child(parent.clone()), create)?;
        assert!(child.conversion(&reuse).is_none());

        let child = schema_creation::apply(child, "DROP TABLE public.owner CASCADE;")?;
        assert!(child.conversion(&member).is_none());
        assert!(child.conversion(&other).is_some());
        assert_eq!(child.extension_membership(&identity), None);
        let child = schema_creation::apply(child, create)?;
        assert!(child.conversion(&reuse).is_some());

        assert!(parent.conversion(&member).is_some());
        assert_eq!(
            parent.extension_membership(&identity),
            Some("conversion_probe")
        );
        assert!(parent.conversion(&reuse).is_none());
        Ok(())
    }

    #[test]
    fn detaching_preserves_the_default_slot() -> testresult::TestResult {
        let mut install = schema_creation::apply(
            conversion::context(),
            "CREATE FUNCTION public.callback(integer, integer, cstring, internal, integer, boolean)
                RETURNS integer AS 'callback_fixture' LANGUAGE C;",
        )?;
        install.enter_extension_script("conversion_probe", Some("public"));
        let installed = schema_creation::apply(install,
            "CREATE DEFAULT CONVERSION public.member FOR 'KOI8R' TO 'WIN1251' FROM public.callback;")?
            .freeze();
        let name = FullName::with_schema("public", "member");
        let identity = OwnershipIdentity::named(ObjectKind::CONVERSION, &name);
        assert_eq!(
            installed.extension_membership(&identity),
            Some("conversion_probe")
        );
        let child = schema_creation::apply(schema_creation::child(installed),
            "ALTER EXTENSION conversion_probe DROP CONVERSION member;
             DROP EXTENSION conversion_probe;
             CREATE DEFAULT CONVERSION public.reuse FOR 'KOI8-R' TO 'WIN1251' FROM public.callback;"
        )?;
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
