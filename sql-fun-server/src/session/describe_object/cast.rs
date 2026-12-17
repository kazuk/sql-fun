//! Describe a declared cast without inferring other coercion paths.
use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, qualified_name, related_references, type_reference,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeCastAttributes, DescribeCastContext, DescribeCastMethod, DescribeLocation,
    DescribeMetadata, DescribeReference,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    sem::{CastContext, CastDefinition, CastMethod, TypeReference},
};

pub(super) struct CastTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    source: TypeReference,
    target: TypeReference,
    definition: &'a CastDefinition,
    identity: DependencyIdentity,
}

impl<'a> CastTarget<'a> {
    pub(super) fn new(
        catalog: &'a dyn BaseParseContext,
        source: TypeReference,
        target: TypeReference,
        definition: &'a CastDefinition,
    ) -> Self {
        let identity = DependencyIdentity::cast(&source, &target);
        Self {
            catalog,
            source,
            target,
            definition,
            identity,
        }
    }

    fn method(&self) -> Option<DescribeCastMethod> {
        match self.definition.method()? {
            CastMethod::Binary => Some(DescribeCastMethod::Binary),
            CastMethod::InOut => Some(DescribeCastMethod::InOut),
            CastMethod::Function => {
                if let Some(signature) = self.definition.builtin_signature() {
                    return Some(DescribeCastMethod::BuiltinFunction {
                        signature: signature.to_owned(),
                    });
                }
                let function = self.definition.schema_function()?;
                Some(DescribeCastMethod::SchemaFunction {
                    name: qualified_name(function.name()),
                    arguments: function
                        .arguments()?
                        .iter()
                        .map(|arg| {
                            arg.as_ref()
                                .map(|ty| type_reference(self.catalog, ty, None))
                        })
                        .collect(),
                })
            }
        }
    }
}

impl DescribeTarget for CastTarget<'_> {
    type Attributes = DescribeCastAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let context = match self.definition.context() {
            CastContext::ImplicitPrefeerd => DescribeCastContext::PreferredImplicit,
            CastContext::Implicit => DescribeCastContext::Implicit,
            CastContext::Assignment => DescribeCastContext::Assignment,
            CastContext::Explicit => DescribeCastContext::Explicit,
            CastContext::NoConversion => DescribeCastContext::NoConversion,
        };
        let method = self
            .method()
            .map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present);
        let attributes = DescribeCastAttributes::new(
            type_reference(self.catalog, &self.source, None),
            type_reference(self.catalog, &self.target, None),
            context,
            method,
        );
        Ok(if self.definition.method().is_some() {
            DescribeMetadata::Present(attributes)
        } else {
            DescribeMetadata::Partial(attributes)
        })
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
    use super::{CastTarget, DescribeTarget};
    use crate::schema_cache::test_helpers::SchemaProject;
    use ::sql_fun_sqlast::{
        names::FullName,
        sem::{CastContext, CastDefinition, TypeReference},
    };

    #[tokio::test]
    async fn describe_cast_without_a_retained_method() {
        let project = SchemaProject::new();
        let schema = project.initialized_schema(&project.service()).await;
        let name = FullName::with_schema("pg_catalog", "int4");
        let definition = CastDefinition::new(CastContext::Assignment);
        let target = CastTarget::new(
            schema.base_context(),
            TypeReference::concrete_type_ref(&name, false),
            TypeReference::concrete_type_ref(&name, true),
            &definition,
        );
        let Ok(attrs) = target.attributes() else {
            panic!("expected cast attributes")
        };
        let attrs = ::serde_json::to_value(attrs).unwrap();
        assert_eq!(attrs["status"], "partial");
        assert_eq!(attrs["value"]["method"]["status"], "not_retained");
        assert_eq!(attrs["value"]["context"], "assignment");
    }
}
