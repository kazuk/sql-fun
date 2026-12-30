//! Project retained operator family metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, operator_family_member::project_members, qualified_name,
        related_references, retained_subset,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeOperatorFamilyAttributes,
    DescribeOperatorFamilyMember, DescribeReference,
};
use ::sql_fun_sqlast::{
    catalog_objects::OperatorFamily,
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
};

pub(super) struct OperatorFamilyTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: Option<DependencyIdentity>,
    family: &'a OperatorFamily,
}

impl<'a> OperatorFamilyTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, family: &'a OperatorFamily) -> Self {
        Self {
            catalog,
            identity: catalog
                .operator_family_id(family.key())
                .map(DependencyIdentity::OperatorFamily),
            family,
        }
    }
}

impl DescribeTarget for OperatorFamilyTarget<'_> {
    type Attributes = DescribeOperatorFamilyAttributes;
    type Children = Vec<DescribeOperatorFamilyMember>;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let key = self.family.key();
        Ok(DescribeMetadata::Present(
            DescribeOperatorFamilyAttributes::new(
                qualified_name(key.name()),
                key.method().to_owned(),
            ),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        let mut slots: Vec<_> = self.family.members().collect();
        let members = project_members(self.catalog, &mut slots);
        Ok(if slots.len() == members.len() {
            DescribeMetadata::Present(members)
        } else {
            retained_subset(members)
        })
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(identity) = &self.identity else {
            return DescribeMetadata::NotRetained;
        };
        related_references(
            self.catalog,
            identity,
            self.catalog
                .direct_dependencies(identity)
                .iter()
                .map(DependencyEdge::target),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(identity) = &self.identity else {
            return DescribeMetadata::NotRetained;
        };
        related_references(
            self.catalog,
            identity,
            self.catalog
                .direct_dependents(identity)
                .iter()
                .map(DependencyEdge::dependent),
        )
    }
}
