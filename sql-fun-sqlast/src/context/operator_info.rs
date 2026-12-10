use crate::{
    context::{TypeInfoRead, type_info::CatalogTypeKey},
    names::OperatorName,
    sem::{OperatorDefinition, OperatorIdentity, OperatorLinks},
};

/// Catalog key for an operator declaration or shell.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OperatorCatalogKey {
    name: OperatorName,
    left: Option<CatalogTypeKey>,
    right: CatalogTypeKey,
}

impl OperatorCatalogKey {
    pub(crate) fn bind(
        catalog: &(impl TypeInfoRead + ?Sized),
        identity: &OperatorIdentity,
    ) -> Self {
        let operands = identity.operands();
        Self {
            name: identity.name().clone(),
            left: operands
                .left()
                .map(|ty| CatalogTypeKey::from_reference(catalog, ty)),
            right: CatalogTypeKey::from_reference(catalog, operands.right()),
        }
    }

    pub(crate) fn project(
        &self,
        catalog: &(impl TypeInfoRead + ?Sized),
    ) -> Option<OperatorIdentity> {
        let left = match &self.left {
            Some(left) => Some(left.reference(catalog)?),
            None => None,
        };
        let right = self.right.reference(catalog)?;
        Some(OperatorIdentity::from_signature(
            self.name.clone(),
            left,
            right,
        ))
    }
}

/// Stored settings with bound keys for related operators.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct CatalogOperatorLinks {
    settings: OperatorLinks,
    commutator: Option<OperatorCatalogKey>,
    negator: Option<OperatorCatalogKey>,
}

impl CatalogOperatorLinks {
    pub(crate) fn bind(catalog: &impl TypeInfoRead, settings: OperatorLinks) -> Self {
        Self {
            commutator: settings
                .target(true)
                .map(|target| OperatorCatalogKey::bind(catalog, target)),
            negator: settings
                .target(false)
                .map(|target| OperatorCatalogKey::bind(catalog, target)),
            settings,
        }
    }

    pub(crate) fn project(&self, catalog: &impl TypeInfoRead) -> OperatorLinks {
        let project = |key: &Option<OperatorCatalogKey>| match key {
            Some(key) => key.project(catalog),
            None => None,
        };
        self.settings
            .clone()
            .with_projected_targets(project(&self.commutator), project(&self.negator))
    }
}

/// get operator definition
pub trait OperatorInfoRead {
    /// Whether the builtin catalog requires this exact operator.
    fn operator_is_system_required(&self, _identity: &OperatorIdentity) -> bool {
        false
    }

    /// Read declaration links for an exact signature, including an operator shell.
    fn operator_links(&self, _identity: &OperatorIdentity) -> Option<OperatorLinks> {
        None
    }

    #[doc(hidden)]
    fn stored_operator_links(
        &self,
        _key: &OperatorCatalogKey,
    ) -> Option<Option<&CatalogOperatorLinks>> {
        None
    }

    /// A catalog guarantee that the operator returns a non-null value when
    /// both operands are non-null. Strictness alone does not provide this.
    /// `None` means no guarantee is available, including custom implementations.
    fn operator_result_is_not_null(&self, _name: &OperatorName) -> Option<bool> {
        None
    }

    /// Read an exact catalog identity, without search-path expansion.
    /// Use `BaseParseContext::get_operator` to resolve SQL references.
    ///
    /// `has_left`, `has_right` both true then returns Binary operator.
    /// one of `has_left`, `has_right` is true then returns Left unary or Right unary operator.
    ///
    fn get_operator_op(
        &self,
        name: &OperatorName,
        has_left: bool,
        has_right: bool,
    ) -> Option<&OperatorDefinition>;
}
