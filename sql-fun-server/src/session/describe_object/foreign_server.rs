//! Project retained foreign server metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, related_references},
};
use ::sql_fun_server_api::payloads::{
    DescribeForeignServerAttributes, DescribeLocation, DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::context::{
    BaseParseContext, ForeignServerBinding,
    dependency::{DependencyEdge, DependencyIdentity},
};

pub(super) struct ForeignServerTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    identity: DependencyIdentity,
    server: &'a ForeignServerBinding,
}

impl<'a> ForeignServerTarget<'a> {
    pub(super) fn new(catalog: &'a dyn BaseParseContext, server: &'a ForeignServerBinding) -> Self {
        Self {
            catalog,
            identity: DependencyIdentity::ForeignServer(server.id()),
            server,
        }
    }
}

impl DescribeTarget for ForeignServerTarget<'_> {
    type Attributes = DescribeForeignServerAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let Some(wrapper) = self
            .catalog
            .foreign_data_wrapper_by_id(self.server.definition().wrapper_id())
        else {
            return Ok(DescribeMetadata::NotRetained);
        };
        Ok(DescribeMetadata::Partial(
            DescribeForeignServerAttributes::new(wrapper.name().to_owned()),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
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

#[cfg(test)]
mod tests {
    use crate::{
        session::describe_object::{DescribeTarget, foreign_server::ForeignServerTarget},
        test_helpers::trigger_project,
    };
    use ::sql_fun_sqlast::context::{ForeignDataWrapperInfoRead, ForeignServerInfoRead};

    #[tokio::test]
    async fn describes_wrapper_in_selected_context() {
        let project = trigger_project();
        std::fs::write(
            project.builtin_sql(),
            "CREATE FOREIGN DATA WRAPPER wrapper; CREATE SERVER server FOREIGN DATA WRAPPER wrapper;",
        )
        .unwrap();
        let schema = project.initialized_schema(&project.service()).await;
        let catalog = schema.base_context();
        let server = catalog.foreign_server("server").unwrap();
        let attributes = ForeignServerTarget::new(catalog, server)
            .attributes()
            .unwrap_or_else(|_| panic!("expected attributes"));
        let value = ::serde_json::to_value(attributes).unwrap();
        assert_eq!(value["status"], "partial");
        assert_eq!(value["value"]["wrapper"], "wrapper");

        let other_project = trigger_project();
        std::fs::write(
            other_project.builtin_sql(),
            "CREATE FOREIGN DATA WRAPPER wrapper;",
        )
        .unwrap();
        let other = other_project
            .initialized_schema(&other_project.service())
            .await;
        assert!(
            other
                .base_context()
                .foreign_data_wrapper("wrapper")
                .is_some()
        );
        let attributes = ForeignServerTarget::new(other.base_context(), server)
            .attributes()
            .unwrap_or_else(|_| panic!("expected attributes"));
        let value = ::serde_json::to_value(attributes).unwrap();
        assert_eq!(value["status"], "not_retained");
        assert!(value.get("value").is_none());
    }
}
