use crate::{
    names::{AliasName, ColumnName, CteName},
    sem::{ColumnDefinition, Nullable, TypeReference, source_flag::SourceFlag},
};

/// Column reference for CTE source
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CteColumnRef {
    alias: AliasName,
    #[serde(skip)]
    unqualified: SourceFlag,
    cte_name: CteName,
    column_name: ColumnName,
    column_def: Option<ColumnDefinition>,
    source_nullable: Nullable,
}

impl super::ColumnReference for CteColumnRef {
    fn get_type(&self) -> Option<TypeReference> {
        if let Some(col_def) = &self.column_def {
            col_def.get_type_cloned()
        } else {
            None
        }
    }

    fn is_not_null(&self) -> Option<bool> {
        if self.source_nullable {
            return Some(false);
        }
        let Some(column_def) = &self.column_def else {
            // column definition not resolved, returns Unknown
            return None;
        };
        // returns column nullability
        column_def.is_not_null()
    }

    fn get_column_def(&self) -> &Option<ColumnDefinition> {
        &self.column_def
    }

    fn get_column_name(&self) -> &ColumnName {
        &self.column_name
    }
}

impl CteColumnRef {
    pub(super) fn set_projection_name(&mut self, name: &ColumnName) {
        self.column_name = name.clone();
        if let Some(column) = &mut self.column_def {
            column.set_projection_name(name);
        }
    }

    pub(super) const fn mark_unqualified(&mut self) {
        self.unqualified = SourceFlag::new(true);
    }
    pub(super) const fn namespace_reference(&self) -> (&str, &ColumnName, bool) {
        (
            self.alias.as_str(),
            &self.column_name,
            self.unqualified.get(),
        )
    }

    pub(super) fn with_reference_name(mut self, alias: &AliasName, column: &ColumnName) -> Self {
        self.alias = alias.clone();
        self.column_name = column.clone();
        self
    }

    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.column_def = None;
    }
    pub(super) const fn binding_alias(&self) -> &AliasName {
        &self.alias
    }

    /// create instance
    #[must_use]
    pub fn new(
        alias: &AliasName,
        cte_name: &CteName,
        column_name: &ColumnName,
        column_def: Option<&ColumnDefinition>,
        source_nullable: Nullable,
    ) -> Self {
        Self {
            alias: alias.clone(),
            unqualified: SourceFlag::new(false),
            cte_name: cte_name.clone(),
            column_name: column_name.clone(),
            column_def: column_def.cloned(),
            source_nullable,
        }
    }
}

impl CteColumnRef {
    pub(super) const fn projection_reference(&self) -> Option<(&str, &ColumnName)> {
        Some((self.alias.as_str(), &self.column_name))
    }
}

crate::sem::definition::definition_struct!(CteColumnRef {
    plain: [alias, cte_name, column_name],
    nested: [unqualified],
    analysis: [column_def, source_nullable],
});
