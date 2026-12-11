use crate::{
    ast::Dialect,
    names::{AliasName, ColumnName, FullName},
    sem::{ColumnDefinition, ParseContext, TableId, TypeReference},
};

/// A PostgreSQL system attribute bound to a table occurrence, not a declared column.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct SystemColumnRef {
    alias: AliasName,
    column: ColumnName,
    attribute: ColumnName,
    table: TableId,
    column_type: TypeReference,
    source_nullable: bool,
}

impl SystemColumnRef {
    pub(crate) const ATTRIBUTES: [&'static str; 6] =
        ["tableoid", "ctid", "xmin", "xmax", "cmin", "cmax"];

    pub(in crate::sem) fn lookup_type(
        context: &impl ParseContext,
        column: &ColumnName,
    ) -> Option<TypeReference> {
        if context.dialect() != Dialect::postgres() {
            return None;
        }
        let name = match column.as_str() {
            "tableoid" => "oid",
            "ctid" => "tid",
            "xmin" | "xmax" => "xid",
            "cmin" | "cmax" => "cid",
            _ => return None,
        };
        Some(TypeReference::from_master_type_name(name))
    }

    pub(super) fn new(
        alias: &AliasName,
        column: &ColumnName,
        table: TableId,
        column_type: &TypeReference,
        source_nullable: bool,
    ) -> Self {
        Self {
            alias: alias.clone(),
            column: column.clone(),
            attribute: column.clone(),
            table,
            column_type: column_type.clone(),
            source_nullable,
        }
    }

    /// Exact identity of the table providing this attribute.
    pub fn relation<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        Some(context.get_table_by_id(self.table)?.0)
    }

    pub(crate) const fn table_id(&self) -> TableId {
        self.table
    }

    /// Alias identifying the selected table occurrence.
    pub const fn alias(&self) -> &AliasName {
        &self.alias
    }

    /// Original system attribute, independent of projection or join renaming.
    pub const fn attribute(&self) -> &ColumnName {
        &self.attribute
    }

    pub(super) fn with_reference_name(mut self, alias: &AliasName, column: &ColumnName) -> Self {
        self.alias = alias.clone();
        self.column = column.clone();
        self
    }
}

impl super::ColumnReference for SystemColumnRef {
    fn get_type(&self) -> Option<TypeReference> {
        Some(self.column_type.clone())
    }

    fn is_not_null(&self) -> Option<bool> {
        Some(!self.source_nullable)
    }

    fn get_column_def(&self) -> &Option<ColumnDefinition> {
        &None
    }

    fn get_column_name(&self) -> &ColumnName {
        &self.column
    }
}

impl SystemColumnRef {
    pub(super) const fn projection_reference(&self) -> Option<(&str, &ColumnName)> {
        Some((self.alias.as_str(), &self.column))
    }
}

crate::sem::definition::definition_struct!(SystemColumnRef {
    plain: [alias, column, attribute],
    nested: [],
    analysis: [column_type, source_nullable],
    relation: "table" = get_table_by_id(table),
});
