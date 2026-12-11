use ::sql_fun_core::IVec;

use crate::{
    ast::{CastTarget, DropBehavior, TryFromWithTokens, TypeName, postgres::required},
    error::AnalysisError,
    syn::{self, ListOpt, Opt, ScanToken},
};

#[derive(Clone, Debug)]
pub(crate) struct DropCast {
    types: CastTarget,
    if_exists: bool,
    behavior: DropBehavior,
}

impl DropCast {
    pub(super) const fn types(&self) -> &CastTarget {
        &self.types
    }

    pub(crate) const fn if_exists(&self) -> bool {
        self.if_exists
    }

    pub(crate) const fn behavior(&self) -> DropBehavior {
        self.behavior
    }

    pub(crate) const fn endpoints(&self) -> [&TypeName; 2] {
        [&self.types.source, &self.types.target]
    }
}

impl TryFromWithTokens<&syn::DropStmt> for DropCast {
    type Error = AnalysisError;

    fn try_from_with_tokens(
        value: &syn::DropStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let objects = required(value.get_objects().as_inner(), "drop_stmt.objects")?;
        let [target] = objects.as_slice() else {
            return AnalysisError::raise_unexpected_input("DROP CAST target");
        };
        Ok(Self {
            types: CastTarget::try_from_node(target, tokens)?,
            if_exists: value.get_missing_ok(),
            behavior: DropBehavior::try_from(value.get_behavior().as_inner())?,
        })
    }
}
