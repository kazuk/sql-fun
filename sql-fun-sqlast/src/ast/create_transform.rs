use crate::{
    ast::{ObjectTarget, TryFromWithTokens, TypeName, postgres::required},
    error::AnalysisError,
    syn::{self, Opt, ScanToken},
};
use ::sql_fun_core::IVec;

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct CreateTransform {
    replace: bool,
    data_type: TypeName,
    language: String,
    from_sql: Option<ObjectTarget>,
    to_sql: Option<ObjectTarget>,
}

impl TryFromWithTokens<&syn::CreateTransformStmt> for CreateTransform {
    type Error = AnalysisError;
    fn try_from_with_tokens(
        value: &syn::CreateTransformStmt,
        tokens: &IVec<ScanToken>,
    ) -> Result<Self, Self::Error> {
        let ty = required(value.get_type_name().as_inner(), "CREATE TRANSFORM type")?;
        let routine = |function| ObjectTarget::try_from_object_with_args(&function, tokens);
        Ok(Self {
            replace: value.get_replace(),
            data_type: TypeName::try_from_with_tokens(&ty, tokens)?,
            language: value.get_lang(),
            from_sql: value.get_fromsql().as_inner().map(routine).transpose()?,
            to_sql: value.get_tosql().as_inner().map(routine).transpose()?,
        })
    }
}
