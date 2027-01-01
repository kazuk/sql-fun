//! Describe a resolved operator without selecting another overload.

use crate::{
    json_rpc::JsonRpcError,
    session::{
        describe_object::{DescribeTarget, operator_reference, related_references, type_reference},
        describe_resolution::ResolvedTarget,
        resource_id::{name_order, operator_name},
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeOperatorAttributes, DescribeOperatorEstimator,
    DescribeOperatorSettings, DescribeReference,
};
use ::sql_fun_sqlast::{
    context::{
        BaseParseContext,
        dependency::{DependencyEdge, DependencyIdentity},
    },
    names::{FullName, OperatorName},
    sem::{EstimatorSetting, OperatorId, OperatorIdentity, OperatorLinks, TypeReference},
};

pub(super) struct OperatorTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    left: Option<&'a TypeReference>,
    right: Option<&'a TypeReference>,
    result: &'a TypeReference,
    strict: bool,
    identity: Option<OperatorIdentity>,
}

impl<'a> OperatorTarget<'a> {
    pub(super) fn from_resolved(
        catalog: &'a dyn BaseParseContext,
        target: &ResolvedTarget<'a>,
    ) -> Option<Self> {
        let (name, left, right, result, strict) = match *target {
            ResolvedTarget::BinaryOperator(name, op) => (
                name,
                Some(op.left_arg_type()),
                Some(op.right_arg_type()),
                op.get_return_type(),
                op.is_strict(),
            ),
            ResolvedTarget::LeftUnaryOperator(name, op) => (
                name,
                Some(op.arg_type()),
                None,
                op.get_return_type(),
                op.is_strict(),
            ),
            ResolvedTarget::RightUnaryOperator(name, op) => (
                name,
                None,
                Some(op.arg_type()),
                op.get_return_type(),
                op.is_strict(),
            ),
            _ => return None,
        };
        // The dependency graph cannot represent a left-only signature.
        let identity =
            right.map(|ty| OperatorIdentity::bound(&OperatorName::from_full_name(name), left, ty));
        Some(Self {
            catalog,
            name,
            left,
            right,
            result,
            strict,
            identity,
        })
    }

    fn link(&self, setting: Option<&Option<OperatorId>>) -> DescribeMetadata<DescribeReference> {
        match setting {
            None => DescribeMetadata::NotRetained,
            Some(None) => DescribeMetadata::Absent,
            Some(Some(id)) => {
                if let Some(identity) = self.catalog.operator_by_id(*id)
                    && let Some(reference) = operator_reference(self.catalog, &identity)
                {
                    DescribeMetadata::Present(reference)
                } else {
                    DescribeMetadata::NotRetained
                }
            }
        }
    }

    fn settings(&self, links: &OperatorLinks) -> DescribeOperatorSettings {
        DescribeOperatorSettings::new(
            self.link(links.commutator()),
            self.link(links.negator()),
            estimator(links.restriction_estimator()),
            estimator(links.join_estimator()),
            links.hashes(),
            links.merges(),
        )
    }
}

fn estimator(
    setting: Option<&Option<EstimatorSetting>>,
) -> DescribeMetadata<DescribeOperatorEstimator> {
    let (parts, arity) = match setting {
        None => return DescribeMetadata::NotRetained,
        Some(None) => return DescribeMetadata::Absent,
        Some(Some(EstimatorSetting::Written(parts))) => (parts.clone(), None),
        Some(Some(EstimatorSetting::Builtin(name, arity))) => {
            let (catalog, schema, local) = name_order(name);
            let parts = [catalog, schema, Some(local)]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect();
            (parts, Some(*arity))
        }
    };
    DescribeMetadata::Present(DescribeOperatorEstimator::new(parts, arity))
}

impl DescribeTarget for OperatorTarget<'_> {
    type Attributes = DescribeOperatorAttributes;
    type Children = ();

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        DescribeMetadata::NotRetained
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let project = |ty| type_reference(self.catalog, ty, None);
        let settings = if let Some(id) = &self.identity
            && let Some(links) = self.catalog.operator_links(id)
        {
            Some(Box::new(self.settings(links)))
        } else {
            None
        };
        Ok(DescribeMetadata::Partial(DescribeOperatorAttributes::new(
            operator_name(self.name),
            self.left.map(project),
            self.right.map(project),
            project(self.result),
            self.strict,
            settings,
        )))
    }

    fn children(&self) -> Result<DescribeMetadata<()>, JsonRpcError> {
        Ok(DescribeMetadata::Absent)
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(identity) = &self.identity else {
            return DescribeMetadata::NotRetained;
        };
        let Some(id) = self.catalog.operator_id(identity) else {
            return DescribeMetadata::NotRetained;
        };
        let key = DependencyIdentity::operator(id);
        related_references(
            self.catalog,
            &key,
            self.catalog
                .direct_dependencies(&key)
                .iter()
                .map(DependencyEdge::target),
        )
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let Some(identity) = &self.identity else {
            return DescribeMetadata::NotRetained;
        };
        let Some(id) = self.catalog.operator_id(identity) else {
            return DescribeMetadata::NotRetained;
        };
        let key = DependencyIdentity::operator(id);
        related_references(
            self.catalog,
            &key,
            self.catalog
                .direct_dependents(&key)
                .iter()
                .map(DependencyEdge::dependent),
        )
    }
}
