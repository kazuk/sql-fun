//! Project retained sequence metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, privilege, reference},
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeSequenceAttributes,
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, dependency::DependencyIdentity},
    sem::CreateSequence,
};

pub(super) struct SequenceTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    sequence: &'a CreateSequence,
}

impl<'a> SequenceTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        sequence: &'a CreateSequence,
    ) -> Self {
        Self { catalog, sequence }
    }
}

impl DescribeTarget for SequenceTarget<'_> {
    type Attributes = DescribeSequenceAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        // Sequence source locations are tracked in #1451.
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let owner = if let Some(owner) = self.sequence.owner() {
            owner.name().or(owner.session_keyword()).map(str::to_owned)
        } else {
            None
        };
        let privileges = self
            .sequence
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        // SQLAST does not retain the sequence value type or options (#545).
        Ok(DescribeMetadata::Partial(DescribeSequenceAttributes::new(
            self.sequence.temporary(),
            owner,
            privileges,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let owner = if let Some(id) = self.sequence.owning_table_id() {
            Some(DependencyIdentity::Table(id))
        } else {
            self.sequence.owning_view_id().map(DependencyIdentity::View)
        };
        if let Some(owner) = owner
            && let Some(reference) = reference(self.catalog, &owner)
        {
            DescribeMetadata::Partial(vec![reference])
        } else {
            DescribeMetadata::NotRetained
        }
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        // Sequence-backed defaults are tracked in #1452.
        DescribeMetadata::NotRetained
    }
}
