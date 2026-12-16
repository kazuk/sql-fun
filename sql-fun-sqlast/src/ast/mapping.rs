use crate::{
    ast::{Name, postgres::required},
    error::AnalysisError,
    syn::{self, ListOpt, Opt},
};

#[derive(Clone, Debug)]
pub(crate) enum Action {
    Add,
    Set,
    Replace,
    Drop(bool),
}

#[derive(Clone, Debug)]
pub(crate) struct Mapping {
    name: Name,
    tokens: Vec<String>,
    dictionaries: Vec<Name>,
    action: Action,
}

impl Mapping {
    pub(crate) fn target(&self) -> &[String] {
        self.name.parts()
    }
    pub(crate) fn tokens(&self) -> &[String] {
        &self.tokens
    }
    pub(crate) fn dictionaries(&self) -> impl Iterator<Item = &[String]> {
        self.dictionaries.iter().map(Name::parts)
    }
    pub(crate) const fn action(&self) -> &Action {
        &self.action
    }
}

impl TryFrom<&syn::AlterTsConfigurationStmt> for Mapping {
    type Error = AnalysisError;
    fn try_from(stmt: &syn::AlterTsConfigurationStmt) -> Result<Self, Self::Error> {
        use syn::AlterTsConfigType as Kind;
        let action = match stmt.get_kind().as_inner() {
            Some(Kind::AlterTsconfigAddMapping) => Action::Add,
            Some(Kind::AlterTsconfigAlterMappingForToken) => Action::Set,
            Some(Kind::AlterTsconfigReplaceDict | Kind::AlterTsconfigReplaceDictForToken) => {
                Action::Replace
            }
            Some(Kind::AlterTsconfigDropMapping) => Action::Drop(stmt.get_missing_ok()),
            _ => return AnalysisError::raise_unexpected_none("mapping action"),
        };
        let tokens = stmt
            .get_tokentype()
            .as_inner()
            .unwrap_or_default()
            .iter()
            .map(|node| required(node.as_string().get_sval(), "token alias"))
            .collect::<Result<_, _>>()?;
        let dictionaries = stmt
            .get_dicts()
            .as_inner()
            .unwrap_or_default()
            .iter()
            .map(|node| Name::try_from(node.as_list().get_items()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            name: Name::try_from(stmt.get_cfgname())?,
            tokens,
            dictionaries,
            action,
        })
    }
}
