//! Tablespace catalog projection.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{
            DescribeTarget, object_reference, related_references, retained_location,
            retained_locations,
        },
        resource_id::resource_name,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeObjectResponse, DescribeReference,
    DescribeTablespaceAttributes, DescribeTablespaceDefinition, ListObjectKind,
};
use ::sql_fun_sqlast::{
    catalog_objects::{Tablespace, TablespaceId},
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    names::FullName,
};

pub(in crate::session) struct TablespaceTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    space: &'a Tablespace,
}

impl<'a> TablespaceTarget<'a> {
    pub(super) fn describe(
        catalog: &'a dyn BaseParseContext,
        wire: &str,
        space: &'a Tablespace,
    ) -> Result<DescribeObjectResponse, JsonRpcError> {
        let target = Self { catalog, space };
        Ok(DescribeObjectResponse::new(
            wire,
            target.creation(),
            target.alterations(),
            DescribeTablespaceDefinition::new(target.attributes()?, target.children()?).into(),
            target.dependencies(),
            target.dependents(),
        ))
    }

    pub(super) fn reference(
        catalog: &dyn BaseParseContext,
        id: TablespaceId,
    ) -> Option<DescribeReference> {
        Some(object_reference(&Self::resource_id(
            catalog.tablespace_by_id(id)?,
        )))
    }

    pub(in crate::session) fn resource_id(space: &Tablespace) -> String {
        let name = FullName::from_local_name(space.name());
        let token = ListObjectKind::Tablespace.resource_token();
        format!("{token}:{}", resource_name(&name))
    }
}

impl DescribeTarget for TablespaceTarget<'_> {
    type Attributes = DescribeTablespaceAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        if let Some(source) = self.space.creation()
            && let Some(location) = retained_location(source)
        {
            DescribeMetadata::Present(location)
        } else {
            DescribeMetadata::NotRetained
        }
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        retained_locations(self.space.alterations(), retained_location)
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let space = self.space;
        let owner = match space.owner() {
            Some(owner) => owner.name().or(owner.session_keyword()).map(str::to_owned),
            None => None,
        };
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
        let identity = DependencyIdentity::Tablespace(self.space.id());
        related_references(
            self.catalog,
            &identity,
            self.catalog
                .direct_dependents(&identity)
                .iter()
                .map(DependencyEdge::dependent),
        )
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

    #[tokio::test]
    async fn shows_the_current_placement_in_both_reference_directions() {
        let project = SchemaProject::new();
        let schema = project
            .initialized_schema_with_sql(
                &project.service(),
                "CREATE TABLESPACE archive LOCATION '/catalog-fixture';
             CREATE TABLESPACE destination LOCATION '/catalog-fixture';
             CREATE TABLE item (id int4) TABLESPACE archive;
             CREATE INDEX idx ON item (id) TABLESPACE archive;
             ALTER TABLESPACE archive RENAME TO storage;
             ALTER TABLE item SET TABLESPACE destination;",
            )
            .await;
        let catalog = schema.base_context();
        let object = |id| {
            ::serde_json::to_value(describe(catalog, id).ok().expect("described object")).unwrap()
        };
        let references = |object: &::serde_json::Value, direction: &str| {
            object[direction]["value"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry["resource_id"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        assert!(
            references(&object("table:public.item"), "dependencies")
                .contains(&"tablespace:destination".to_owned())
        );
        assert_eq!(
            references(&object("tablespace:destination"), "dependents"),
            ["table:public.item"]
        );
        assert_eq!(
            references(&object("tablespace:storage"), "dependents"),
            ["index:public.idx"]
        );
        assert!(
            references(&object("index:public.idx"), "dependencies")
                .contains(&"tablespace:storage".to_owned())
        );
    }
}
