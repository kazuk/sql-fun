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

impl Action {
    const fn add() -> Self {
        Self::Add
    }
    const fn set() -> Self {
        Self::Set
    }
    const fn replace() -> Self {
        Self::Replace
    }
    const fn drop_mapping(if_exists: bool) -> Self {
        Self::Drop(if_exists)
    }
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
        use crate::syn::AlterTsConfigType as Kind;
        let action = match stmt.get_kind().as_inner() {
            Some(Kind::AlterTsconfigAddMapping) => Action::add(),
            Some(Kind::AlterTsconfigAlterMappingForToken) => Action::set(),
            Some(Kind::AlterTsconfigReplaceDict | Kind::AlterTsconfigReplaceDictForToken) => {
                Action::replace()
            }
            Some(Kind::AlterTsconfigDropMapping) => Action::drop_mapping(stmt.get_missing_ok()),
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
