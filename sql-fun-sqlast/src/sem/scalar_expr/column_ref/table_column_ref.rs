use crate::{
    context::ParseContext,
    names::{AliasName, ColumnName, FullName, TableName},
    sem::{
        ColumnDefinition, ColumnRename, Nullable, TableId, TypeReference, source_flag::SourceFlag,
    },
};

/// table column reference
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct TableColumnRef {
    alias: AliasName,
    derived_name: SourceFlag,
    unqualified: SourceFlag,
    column: ColumnName,
    table_id: TableId,
    column_def: Option<ColumnDefinition>,
    datasource_nullable: Nullable,
}

impl super::ColumnReference for TableColumnRef {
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

impl TableColumnRef {
    pub(super) fn set_projection_name(&mut self, name: &ColumnName) {
        self.column = name.clone();
        if let Some(column) = &mut self.column_def {
            column.set_projection_name(name);
        }
    }

    pub(super) fn matches_column(&self, rename: &ColumnRename) -> bool {
        if let Some(column) = &self.column_def
            && let Some(source) = rename.source()
        {
            rename.matches_table_id(self.table_id) && column.name() == source.name()
        } else {
            false
        }
    }

    pub(super) const fn namespace_reference(&self) -> (&str, &ColumnName, bool) {
        (self.alias.as_str(), &self.column, self.unqualified.get())
    }

    pub(super) const fn mark_unqualified(&mut self) {
        self.unqualified = SourceFlag::new(true);
    }
    pub(super) fn renamed_output(&self, rename: &ColumnRename) -> Option<&ColumnName> {
        if rename.matches_table_id(self.table_id)
            && !self.derived_name.get()
            && &self.column == rename.destination()
        {
            Some(&self.column)
        } else {
            None
        }
    }

    pub(super) fn rename_column(&mut self, rename: &ColumnRename) {
        if rename.matches_table_id(self.table_id) {
            if !self.derived_name.get() && self.matches_column(rename) {
                self.column = rename.destination().clone();
            }
            if let Some(column) = &mut self.column_def {
                column.rename_column_name(rename);
            }
        }
    }
    pub(in crate::sem) const fn with_derived_name(mut self, value: bool) -> Self {
        self.derived_name = SourceFlag::new(value);
        self
    }

    pub(super) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Some(column) = &mut self.column_def {
            column.rename_relation(old, new);
        }
    }

    pub(super) fn with_reference_name(mut self, alias: &AliasName, column: &ColumnName) -> Self {
        self.alias = alias.clone();
        self.column = column.clone();
        self
    }

    pub(super) fn canonicalize_grouping_key(&mut self) {
        self.column_def = None;
    }
    /// Bound source column identity, before aliases or result naming.
    pub(crate) fn bound_column(&self) -> Option<&ColumnName> {
        self.column_def.as_ref()?.name().as_ref()
    }
    /// Exact relation identity for this resolved column.
    pub fn relation<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        Some(context.get_table_by_id(self.table_id)?.0)
    }

    /// Identity of the table that owns this column.
    pub const fn table_id(&self) -> TableId {
        self.table_id
    }
    /// Local source alias, including trigger OLD/NEW aliases.
    pub const fn alias(&self) -> &AliasName {
        &self.alias
    }
    pub(in crate::sem) fn canonicalize_alias(&mut self) {
        self.alias = AliasName::from("");
    }

    /// create instance
    #[must_use]
    pub fn new(
        alias: &AliasName,
        column: &ColumnName,
        table_id: TableId,
        column_def: Option<&ColumnDefinition>,
        datasource_nullable: Nullable,
    ) -> Self {
        Self {
            alias: alias.clone(),
            derived_name: SourceFlag::new(false),
            unqualified: SourceFlag::new(false),
            column: column.clone(),
            table_id,
            column_def: column_def.cloned(),
            datasource_nullable,
        }
    }
}

impl TableColumnRef {
    pub(super) const fn projection_reference(&self) -> Option<(&str, &ColumnName)> {
        Some((self.alias.as_str(), &self.column))
    }
}

crate::sem::definition::definition_struct!(TableColumnRef {
    plain: [alias, column],
    nested: [derived_name, unqualified],
    analysis: [column_def, datasource_nullable],
    relation: "table_name" = get_table_by_id(table_id),
});
