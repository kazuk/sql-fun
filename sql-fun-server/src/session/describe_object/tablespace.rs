//! Tablespace catalog projection.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{DescribeTarget, retained_location, retained_locations},
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeReference, DescribeTablespaceAttributes,
};
use ::sql_fun_sqlast::catalog_objects::Tablespace;

pub(super) struct TablespaceTarget<'a>(pub(super) &'a Tablespace);

impl DescribeTarget for TablespaceTarget<'_> {
    type Attributes = DescribeTablespaceAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        self.0
            .creation()
            .and_then(retained_location)
            .map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present)
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        retained_locations(self.0.alterations(), retained_location)
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let space = self.0;
        let owner = space
            .owner()
            .and_then(|owner| owner.name().or_else(|| owner.session_keyword()))
            .map(str::to_owned);
        Ok(DescribeMetadata::Present(
            DescribeTablespaceAttributes::new(
                space.is_builtin(),
                owner,
                space.location().map(str::to_owned),
                space.options().clone(),
            ),
        ))
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        DescribeMetadata::NotRetained
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        DescribeMetadata::NotRetained
    }
}

#[cfg(test)]
mod tests {
    use crate::{schema_cache::SchemaProject, session::describe_object::describe};

    #[tokio::test]
    async fn describes_builtin_and_renamed_tablespaces() {
        let project = SchemaProject::new();
        let schema = project
            .initialized_schema_with_sql(
                &project.service(),
                "CREATE TABLESPACE fast OWNER CURRENT_USER LOCATION '/catalog-fixture';
             ALTER TABLESPACE fast RENAME TO cold;
             ALTER TABLESPACE cold SET (random_page_cost = 2);",
            )
            .await;
        let catalog = schema.base_context();
        let builtin = ::serde_json::to_value(
            describe(catalog, "tablespace:pg_default")
                .ok()
                .expect("builtin tablespace"),
        )
        .unwrap();
        assert_eq!(
            builtin["definition"]["attributes"]["value"]["builtin"],
            true
        );
        let current = ::serde_json::to_value(
            describe(catalog, "tablespace:cold")
                .ok()
                .expect("renamed tablespace"),
        )
        .unwrap();
        let attrs = &current["definition"]["attributes"]["value"];
        assert_eq!(attrs["owner"], "CURRENT_USER");
        assert_eq!(attrs["location"], "/catalog-fixture");
        assert_eq!(attrs["options"]["random_page_cost"], "2");
        assert!(describe(catalog, "tablespace:fast").is_err());
    }
}
