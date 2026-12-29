use std::sync::Arc;

use crate::{
    context::{
        SchemaFileContext,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::OperatorName,
    sem::{AnalysisError, CascadeTarget, DropOperator, OperatorIdentity, OwnershipIdentityLegacy},
};

#[derive(Debug)]
pub struct DependentOperator(Arc<OperatorIdentity>);

impl DependentOperator {
    pub fn drop_registration(identity: &OperatorIdentity) -> DependencyRegistration {
        let identity = Arc::new(identity.clone());
        DependencyRegistration::new(
            DependencyIdentity::Operator(identity.clone()),
            DependencyKind::Normal,
            Arc::new(Self::new(identity)),
        )
    }

    pub fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> Option<DependencyRegistration> {
        let [left, Some(right)] = member.arguments()? else {
            return None;
        };
        let name = member.name();
        let identity = Arc::new(OperatorIdentity::from_signature(
            OperatorName::from_parts(
                name.schema().map(|schema| schema.as_str()),
                name.name().as_str(),
            ),
            left.clone(),
            right.clone(),
        ));
        Some(DependencyRegistration::new(
            DependencyIdentity::operator(&identity),
            DependencyKind::ExtensionMember,
            Arc::new(Self(identity)),
        ))
    }

    pub const fn new(identity: Arc<OperatorIdentity>) -> Self {
        Self(identity)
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
        for action in DropOperator::direct_dependent_removals(context, &self.0) {
            if matches!(action.target(), CascadeTarget::OperatorFamily(..)) {
                action.remove(context, source.source_span())?;
            }
        }
        context.remove_operator(&self.0, source.source_span())
    }
}
