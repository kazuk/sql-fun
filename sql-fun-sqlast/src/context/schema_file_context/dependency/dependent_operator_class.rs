use std::sync::Arc;

use crate::{
    context::{
        OperatorFamilyInfoRead, ParseContext, SchemaFileContext,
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
    ) -> Option<DependencyRegistration> {
        let method = member.access_method()?;
        Some(Self::registration(
            DependencyIdentity::OperatorClass(member.name().clone(), method.to_owned()),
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
        if !source.removes_operator_family(&key) {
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
