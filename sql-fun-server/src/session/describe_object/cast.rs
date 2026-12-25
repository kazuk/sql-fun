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
            CastMethod::Binary => Some(DescribeCastMethod::binary()),
            CastMethod::InOut => Some(DescribeCastMethod::in_out()),
            CastMethod::Function => self.function_method(),
        }
    }

    fn function_method(&self) -> Option<DescribeCastMethod> {
        if let Some(signature) = self.definition.builtin_signature() {
            if signature.is_empty() {
                return None;
            }
            return Some(DescribeCastMethod::builtin_function(signature));
        }
        let function = self.definition.schema_function()?;
        let arguments = retained_arguments(function.arguments())?;
        Some(DescribeCastMethod::schema_function(
            qualified_name(&function.catalog_name(self.catalog)?),
            arguments
                .iter()
                .map(|arg| {
                    arg.as_ref()
                        .map(|ty| type_reference(self.catalog, ty, None))
                })
                .collect(),
        ))
    }
}

fn retained_arguments(
    arguments: Option<&[Option<TypeReference>]>,
) -> Option<&[Option<TypeReference>]> {
    arguments.filter(|args| !args.is_empty() && args.iter().all(Option::is_some))
}

#[cfg(test)]
mod argument_tests {
    use crate::session::describe_object::cast::retained_arguments;

    #[test]
    fn incomplete_argument_lists_cannot_identify_a_cast_function() {
        assert!(retained_arguments(None).is_none());
        assert!(retained_arguments(Some(&[])).is_none());
        assert!(retained_arguments(Some(&[None])).is_none());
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
            CastContext::ImplicitPrefeerd => DescribeCastContext::preferred_implicit(),
            CastContext::Implicit => DescribeCastContext::implicit(),
            CastContext::Assignment => DescribeCastContext::assignment(),
            CastContext::Explicit => DescribeCastContext::explicit(),
            CastContext::NoConversion => DescribeCastContext::no_conversion(),
        };
        let method = self.method();
        let complete = method.is_some();
        let attributes = DescribeCastAttributes::new(
            type_reference(self.catalog, &self.source, None),
            type_reference(self.catalog, &self.target, None),
            context,
            method.map_or(DescribeMetadata::NotRetained, DescribeMetadata::Present),
        );
        Ok(if complete {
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
    use crate::schema_cache::test_helpers::SchemaProject;
    use crate::session::describe_object::{DescribeTarget, cast::CastTarget};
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
