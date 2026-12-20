use crate::{
    names::{AliasName, ColumnName},
    sem::{
        ColumnDefinition, ColumnRename, Nullable, TypeReference, ViewId,
        scalar_expr::column_ref::{ColumnReference, ColumnReferenceExpr},
        source_flag::SourceFlag,
    },
};

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct ViewColumnRef {
    alias: AliasName,
    unqualified: SourceFlag,
    column: ColumnName,
    view_id: ViewId,
    column_def: Option<ColumnDefinition>,
    datasource_nullable: Nullable,
}

impl ColumnReference for ViewColumnRef {
    fn get_type(&self) -> Option<TypeReference> {
        if let Some(col_def) = &self.column_def {
            col_def.get_type_cloned()
        } else {
            None
        }
    }

    fn is_not_null(&self) -> Option<bool> {
        if self.datasource_nullable {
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
        &self.column
    }
}

impl ViewColumnRef {
    pub(super) fn matches_column(&self, rename: &ColumnRename) -> bool {
        rename.matches_view_id(self.view_id)
            && self
                .column_def
                .as_ref()
                .is_some_and(|column| column.name().as_ref() == Some(rename.requested()))
    }

    pub(super) fn rename_column(&mut self, rename: &ColumnRename) {
        if self.matches_column(rename) {
            rename.rename_name(&mut self.column);
            if let Some(column) = &mut self.column_def {
                column.rename_column_name(rename);
            }
        }
    }

    pub(super) const fn view_id(&self) -> ViewId {
        self.view_id
    }

    pub(super) fn set_projection_name(&mut self, name: &ColumnName) {
        self.column = name.clone();
        if let Some(column) = &mut self.column_def {
            column.set_projection_name(name);
        }
    }

    pub(super) const fn mark_unqualified(&mut self) {
        self.unqualified = SourceFlag::new(true);
    }
    pub(super) const fn namespace_reference(&self) -> (&str, &ColumnName, bool) {
        (self.alias.as_str(), &self.column, self.unqualified.get())
    }

    pub(super) fn with_reference_name(mut self, alias: &AliasName, column: &ColumnName) -> Self {
        self.alias = alias.clone();
        self.column = column.clone();
        self
    }

    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.column_def = None;
    }
    fn new(
        alias: &AliasName,
        column: &ColumnName,
        view_id: ViewId,
        column_def: &Option<ColumnDefinition>,
        datasource_nullable: Nullable,
    ) -> Self {
        Self {
            alias: alias.clone(),
            unqualified: SourceFlag::new(false),
            column: column.clone(),
            view_id,
            column_def: column_def.clone(),
            datasource_nullable,
        }
    }
}

impl ColumnReferenceExpr {
    pub(crate) fn view_column(
        alias: &AliasName,
        column: &ColumnName,
        view_id: ViewId,
        definition: Option<&ColumnDefinition>,
        nullable: Nullable,
    ) -> Self {
        Self::ViewColumn(ViewColumnRef::new(
            alias,
            column,
            view_id,
            &definition.cloned(),
            nullable,
        ))
    }
}

impl ViewColumnRef {
    pub(super) const fn projection_reference(&self) -> Option<(&str, &ColumnName)> {
        Some((self.alias.as_str(), &self.column))
    }
}

crate::sem::definition::definition_struct!(ViewColumnRef {
    plain: [alias, column],
    nested: [unqualified],
    analysis: [column_def, datasource_nullable],
    relation: "view_name" = get_view_by_id(view_id),
});
