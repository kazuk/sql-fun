//! Project retained operator class metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{
            DescribeTarget,
            operator_family_member::{family_id, project_members},
            qualified_name, related_references, retained_subset,
        },
        resource_id::named_resource_id,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeOperatorClassAttributes,
    DescribeOperatorFamilyMember, DescribeReference, ListObjectKind,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext, NamedCatalogKind,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    names::FullName,
    sem::{OperatorClassDefinition, OperatorFamilyKey},
};

pub(super) fn class_id(name: &FullName, method: &str) -> String {
    named_resource_id(
        NamedCatalogKind::OperatorClass(method),
        ListObjectKind::OperatorClass.resource_token(),
        name,
    )
}

pub(super) fn reference_id(
    catalog: &dyn BaseParseContext,
    identity: &DependencyIdentity,
) -> Option<String> {
    match identity {
        DependencyIdentity::BoundOperatorClass(id) => {
            let class = catalog.operator_class_by_id(*id)?;
            Some(class_id(&class.qualified_name(), class.access_method()))
        }
        DependencyIdentity::OperatorClass(name, method) => {
            catalog.master_operator_class(name, method)?;
            Some(class_id(name, method))
        }
        _ => None,
    }
}

pub(super) struct OperatorClassTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    family: OperatorFamilyKey,
    class: &'a OperatorClassDefinition,
}

impl<'a> OperatorClassTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        class: &'a OperatorClassDefinition,
    ) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::operator_class(
                catalog,
                &class.qualified_name(),
                class.access_method(),
            ),
            family: OperatorFamilyKey::new(
                class.family().qualified_name(),
                class.family().access_method(),
            ),
            class,
        }
    }
}

impl DescribeTarget for OperatorClassTarget<'_> {
    type Attributes = DescribeOperatorClassAttributes;
    type Children = Vec<DescribeOperatorFamilyMember>;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        Ok(DescribeMetadata::Present(
            DescribeOperatorClassAttributes::new(
                qualified_name(&self.class.qualified_name()),
                self.class.access_method().to_owned(),
                family_id(&self.family),
                qualified_name(&self.class.input_type().qualified_name()),
                self.class.default(),
                self.class
                    .key_type()
                    .as_ref()
                    .map(|ty| qualified_name(&ty.qualified_name())),
            ),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let Some(family) = self.catalog.operator_family(&self.family) else {
            return Ok(DescribeMetadata::NotRetained);
        };
        let mut slots: Vec<_> = family.class_members(self.class).collect();
        let members = project_members(self.catalog, &mut slots);
        Ok(
            if family.has_complete_ownership() && slots.len() == members.len() {
                DescribeMetadata::Present(members)
            } else {
                retained_subset(members)
            },
        )
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependencies(&self.identity)
                .iter()
                .map(DependencyEdge::target),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        related_references(
            self.catalog,
            &self.identity,
            self.catalog
                .direct_dependents(&self.identity)
                .iter()
                .map(DependencyEdge::dependent),
        )
    }
}
