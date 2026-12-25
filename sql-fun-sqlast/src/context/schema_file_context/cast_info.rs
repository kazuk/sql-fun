use crate::{
    context::{
        CastCatalogLayer, CastInfoRead, ExtensionInfoRead, SchemaFileContext,
        dependency::{
            CastIdentity, CatalogDependent, DependencyIdentity, DependencyKind,
            DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::SchemaCatalog,
    },
    sem::{
        AnalysisError, CastDefinition, ExtensionMembershipChange, OwnershipIdentity,
        OwnershipIdentityLegacy, TypeReference,
    },
};

#[derive(Debug)]
pub(super) struct DependentCast(std::sync::Arc<CastIdentity>);

impl DependentCast {
    pub(super) fn registration(identity: &std::sync::Arc<CastIdentity>) -> DependencyRegistration {
        Self::registration_with_kind(identity, DependencyKind::Normal)
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let [Some(source), Some(target)] = member.arguments()? else {
            return None;
        };
        let DependencyIdentity::Cast(identity) = DependencyIdentity::cast(source, target) else {
            unreachable!("cast identity");
        };
        Some(Self::registration_with_kind(
            &identity,
            DependencyKind::ExtensionMember,
        ))
    }

    fn registration_with_kind(
        identity: &std::sync::Arc<CastIdentity>,
        kind: DependencyKind,
    ) -> DependencyRegistration {
        DependencyRegistration::new(
            DependencyIdentity::Cast(identity.clone()),
            kind,
            std::sync::Arc::new(Self(identity.clone())),
        )
    }
}

impl CatalogDependent for DependentCast {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        let member = OwnershipIdentity::cast(&[
            Some(self.0.source().clone()),
            Some(self.0.target().clone()),
        ]);
        if let Some(extension) = context.extension_membership(&member) {
            let change =
                ExtensionMembershipChange::removed(extension, &member, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .casts
            .entry(self.0.source().clone())
            .or_default()
            .insert(self.0.target().clone(), None);
        Ok(())
    }
}

impl CastInfoRead for SchemaCatalog {
    fn cast_catalog_layer(&self) -> CastCatalogLayer<'_> {
        CastCatalogLayer::Schema(&self.base)
    }

    fn local_declared_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<&CastDefinition> {
        self.casts.get(source)?.get(target)?.as_ref()
    }

    fn local_cast_is_removed(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.casts
            .get(source)
            .is_some_and(|targets| matches!(targets.get(target), Some(None)))
    }

    fn local_cast_sources(&self) -> Vec<TypeReference> {
        self.casts
            .iter()
            .filter(|(_, targets)| targets.values().any(Option::is_some))
            .map(|(source, _)| source.clone())
            .collect()
    }

    fn local_cast_targets(&self, source: &TypeReference) -> Vec<TypeReference> {
        self.casts
            .get(source)
            .into_iter()
            .flat_map(|targets| targets.iter())
            .filter(|(_, declaration)| declaration.is_some())
            .map(|(target, _)| target.clone())
            .collect()
    }
}

#[cfg(test)]
mod test_local_declarations {
    use crate::{
        context::{CastCatalogLayer, CastInfoRead},
        sem::CastContext,
        test_helpers::cast_layers,
    };

    #[test]
    fn local_keys_and_declarations_keep_ineligible_shadowing_entries() {
        let (mut layer, source, shared, inherited) = cast_layers::cast_layer();
        cast_layers::register(&mut layer, &source, &shared, CastContext::explicit());

        assert_eq!(layer.local_cast_sources(), vec![source.clone()]);
        assert_eq!(layer.local_cast_targets(&source), vec![shared.clone()]);
        let local = layer.local_declared_cast(&source, &shared).unwrap();
        assert_eq!(local.context(), CastContext::explicit());
        assert!(layer.local_declared_cast(&source, &inherited).is_none());
        let CastCatalogLayer::Schema(parent) = layer.cast_catalog_layer() else {
            panic!("expected inherited schema layer");
        };
        assert!(
            parent
                .local_declared_cast(&source, &shared)
                .unwrap()
                .use_in_implicit()
        );
        assert!(parent.local_declared_cast(&source, &inherited).is_some());
    }
}
