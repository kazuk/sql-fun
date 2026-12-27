mod cte_column_ref;
mod invalid_column_ref;
mod merge_record_column_ref;
mod output_column_ref;
mod qualified_column_failure;
mod subquery_column_ref;
mod system_column_ref;
mod table_column_ref;
mod table_func_col_ref;
mod view_column_ref;

pub use self::{
    cte_column_ref::CteColumnRef,
    invalid_column_ref::{
        UndefinedAliasColumnRef, UnknownSourceColumnRef, UnknownTableFuncColumnRef,
    },
    merge_record_column_ref::MergeRecordColumnRef,
    output_column_ref::OutputColumnRef,
    qualified_column_failure::QualifiedColumnFailure,
    subquery_column_ref::SubQueryColumnRef,
    system_column_ref::SystemColumnRef,
    table_column_ref::TableColumnRef,
    table_func_col_ref::TableFunctionColumnRef,
    view_column_ref::ViewColumnRef,
};

use crate::sem::{ForeignTableId, TableId};

use crate::{
    ast::{Expr, Name},
    context::{BaseParseContext, ParseContext},
    names::{AliasName, ColumnName, CteName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnDefinition, ColumnRename, DeleteRowColumn,
        DeleteRowVersion, SemScalarExpr, SemanticVisitor, TypeReference, ViewId,
        WildcardQualifiers, WildcardRewriteError, data_source::MergeRecordRole,
        definition::DefinitionRef, query_access::AccessColumn as QueryAccessAccessColumn,
        scalar_expr::SemScalarExprNode, traversal::ColumnReferenceKind,
    },
};

trait ColumnReference {
    fn get_type(&self) -> Option<TypeReference>;
    fn is_not_null(&self) -> Option<bool>;
    fn get_column_def(&self) -> &Option<ColumnDefinition>;
    fn get_column_name(&self) -> &ColumnName;
}

/// Column reference
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ColumnReferenceExpr {
    /// Failed qualified lookup with its requested identity and reason.
    QualifiedFailure(QualifiedColumnFailure),
    /// PostgreSQL DELETE RETURNING OLD/NEW target-column binding.
    DeleteRow(DeleteRowColumn),
    /// MERGE target, source, or row-image column binding.
    MergeRecord(MergeRecordColumnRef),
    /// Reference to a resolved projection position (alias or ordinal).
    OutputColumn(OutputColumnRef),
    /// CTE column
    CteColumn(CteColumnRef),
    /// Table column
    #[serde(skip)]
    TableColumn(TableColumnRef),
    /// Column declaration in a row scope awaiting a table binding.
    PendingTableColumn(SubQueryColumnRef),
    /// Bound foreign column.
    #[serde(skip)]
    ForeignColumn(ForeignTableId, SubQueryColumnRef),
    /// PostgreSQL system attribute, separate from declared table columns.
    #[serde(skip)]
    SystemColumn(SystemColumnRef),
    /// View column
    #[serde(skip)]
    ViewColumn(ViewColumnRef),
    /// table function result column
    TableFuncColumn(Box<TableFunctionColumnRef>),
    /// A resolved `JSON_TABLE` output column.
    JsonTableColumn(SubQueryColumnRef),
    /// A resolved XMLTABLE output column.
    XmlTableColumn(SubQueryColumnRef),
    /// Sub-query column
    SubQueryColumn(SubQueryColumnRef),

    /// referenced alias not defined in from clause
    UndefinedAlias(UndefinedAliasColumnRef),
    /// table or view not found in source definition
    UndefinedTableOrView(UnknownSourceColumnRef),
    /// table function not found in source definition
    UndefinedFunction(UnknownTableFuncColumnRef),
    /// column not found
    UndefinedColumn(ColumnName),
    /// column name ambiguous
    AmbiguousColumnRef(ColumnName),
}

impl SemScalarExprNode for ColumnReferenceExpr {
    fn get_type(&self) -> Option<TypeReference> {
        self.get_type()
    }

    fn is_not_null(&self) -> Option<bool> {
        self.is_not_null()
    }
}

impl ColumnReferenceExpr {
    /// Serialize this column binding using names from the effective catalog.
    #[must_use]
    pub fn definition_in<'a>(
        &'a self,
        catalog: &'a dyn BaseParseContext,
    ) -> impl ::serde::Serialize + 'a {
        DefinitionRef::with_catalog(self, Some(catalog))
    }

    pub(crate) fn matches_column(&self, rename: &ColumnRename) -> bool {
        if let Self::ForeignColumn(id, value) = self {
            rename.matches_foreign_id(*id) && value.get_column_name() == rename.requested()
        } else if let Self::TableColumn(value) = self {
            value.matches_column(rename)
        } else if let Self::ViewColumn(value) = self {
            value.matches_column(rename)
        } else {
            false
        }
    }

    pub(crate) const fn namespace_reference(&self) -> Option<(&str, &ColumnName, bool)> {
        match self {
            Self::TableColumn(value) => Some(value.namespace_reference()),
            Self::ViewColumn(value) => Some(value.namespace_reference()),
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => Some(value.namespace_reference()),
            Self::CteColumn(value) => Some(value.namespace_reference()),
            _ => None,
        }
    }

    pub(super) const fn mark_unqualified(&mut self) {
        match self {
            Self::TableColumn(value) => value.mark_unqualified(),
            Self::ViewColumn(value) => value.mark_unqualified(),
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => value.mark_unqualified(),
            Self::CteColumn(value) => value.mark_unqualified(),
            _ => {}
        }
    }
    pub(crate) fn renamed_output(&self, rename: &ColumnRename) -> Option<&ColumnName> {
        if let Self::TableColumn(value) = self {
            value.renamed_output(rename)
        } else {
            None
        }
    }

    pub(crate) fn with_derived_column_name(self, derived: bool) -> Self {
        if let Self::TableColumn(value) = self {
            Self::TableColumn(value.with_derived_name(derived))
        } else {
            self
        }
    }

    pub(in crate::sem) fn set_projection_name(&mut self, name: &ColumnName) {
        match self {
            Self::TableColumn(value) => value.set_projection_name(name),
            Self::ViewColumn(value) => value.set_projection_name(name),
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => value.set_projection_name(name),
            Self::CteColumn(value) => value.set_projection_name(name),
            _ => {}
        }
    }
    pub(in crate::sem) fn rename_column(&mut self, rename: &ColumnRename) {
        if let Self::ForeignColumn(id, value) = self
            && rename.matches_foreign_id(*id)
            && value.get_column_name() == rename.requested()
        {
            value.set_projection_name(rename.destination());
        } else if let Self::TableColumn(value) = self {
            value.rename_column(rename);
        } else if let Self::ViewColumn(value) = self {
            value.rename_column(rename);
        }
    }

    pub(in crate::sem) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Self::TableColumn(value) = self {
            value.rename_relation(old, new);
        }
    }

    /// SQL source spelling retained by a completed projection binding.
    pub(crate) fn projection_reference(&self) -> Option<(&str, &ColumnName)> {
        match self {
            Self::TableColumn(value) => value.projection_reference(),
            Self::SystemColumn(value) => value.projection_reference(),
            Self::ViewColumn(value) => value.projection_reference(),
            Self::TableFuncColumn(value) => value.projection_reference(),
            Self::CteColumn(value) => value.projection_reference(),
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => value.projection_reference(),
            Self::DeleteRow(value) => value.source().projection_reference(),
            Self::MergeRecord(value) => value.source().projection_reference(),
            _ => None,
        }
    }

    pub(super) fn with_reference_name(self, alias: &AliasName, column: &ColumnName) -> Self {
        match self {
            Self::MergeRecord(value) => Self::MergeRecord(value.with_reference_name(alias, column)),
            Self::TableColumn(value) => Self::TableColumn(value.with_reference_name(alias, column)),
            Self::SystemColumn(value) => {
                Self::SystemColumn(value.with_reference_name(alias, column))
            }
            Self::ViewColumn(value) => Self::ViewColumn(value.with_reference_name(alias, column)),
            Self::CteColumn(value) => Self::CteColumn(value.with_reference_name(alias, column)),
            Self::JsonTableColumn(value) => {
                Self::JsonTableColumn(value.with_reference_name(alias, column))
            }
            Self::XmlTableColumn(value) => {
                Self::XmlTableColumn(value.with_reference_name(alias, column))
            }
            Self::SubQueryColumn(value) => {
                Self::SubQueryColumn(value.with_reference_name(alias, column))
            }
            Self::ForeignColumn(id, value) => {
                Self::ForeignColumn(id, value.with_reference_name(alias, column))
            }
            Self::PendingTableColumn(value) => {
                Self::PendingTableColumn(value.with_reference_name(alias, column))
            }
            Self::TableFuncColumn(value) => {
                Self::table_function(value.with_reference_name(alias, column))
            }
            _ => self,
        }
    }

    pub(crate) fn qualified_failure(failure: &QualifiedColumnFailure) -> Self {
        Self::QualifiedFailure(failure.clone())
    }
    /// Completed qualification failure, when this column did not bind a source.
    pub const fn qualification_failure(&self) -> Option<&QualifiedColumnFailure> {
        if let Self::QualifiedFailure(failure) = self {
            Some(failure)
        } else {
            None
        }
    }
    pub(super) const fn grouping_reference_resolved(&self) -> bool {
        !matches!(
            self,
            Self::QualifiedFailure(_)
                | Self::UndefinedAlias(_)
                | Self::UndefinedTableOrView(_)
                | Self::UndefinedFunction(_)
                | Self::UndefinedColumn(_)
                | Self::AmbiguousColumnRef(_)
        )
    }
    pub(super) fn canonicalize_grouping_key(&mut self) {
        match self {
            Self::CteColumn(value) => value.canonicalize_grouping_key(),
            Self::TableColumn(value) => value.canonicalize_grouping_key(),
            Self::ViewColumn(value) => value.canonicalize_grouping_key(),
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => value.canonicalize_grouping_key(),
            Self::TableFuncColumn(value) => value.canonicalize_grouping_key(),
            _ => {}
        }
    }

    /// Resolved table-column binding.
    pub const fn table_column_reference(&self) -> Option<&TableColumnRef> {
        if let Self::TableColumn(reference) = self {
            Some(reference)
        } else {
            None
        }
    }
    /// Resolved PostgreSQL system-attribute binding.
    pub const fn system_column_reference(&self) -> Option<&SystemColumnRef> {
        if let Self::SystemColumn(reference) = self {
            Some(reference)
        } else {
            None
        }
    }

    pub(crate) fn system_column(
        alias: &AliasName,
        column: &ColumnName,
        table: TableId,
        column_type: &TypeReference,
        nullable: bool,
    ) -> Self {
        Self::SystemColumn(SystemColumnRef::new(
            alias,
            column,
            table,
            column_type,
            nullable,
        ))
    }

    /// MERGE record binding, when this reference belongs to a MERGE record.
    pub const fn merge_record_reference(&self) -> Option<&MergeRecordColumnRef> {
        if let Self::MergeRecord(reference) = self {
            Some(reference)
        } else {
            None
        }
    }

    pub(crate) fn undefined_alias_resolved<C: ParseContext>(
        context: &mut C,
        alias: &AliasName,
        column: &ColumnName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        UndefinedAliasColumnRef::new_with_report(context, alias, column)
    }

    pub(crate) fn merge_record(role: MergeRecordRole, source: &Self, nullable: bool) -> Self {
        let source = match source {
            Self::MergeRecord(reference) => reference.source(),
            _ => source,
        };
        Self::MergeRecord(MergeRecordColumnRef::new(role, source, nullable))
    }

    pub(crate) const fn delete_row_reference(&self) -> Option<&DeleteRowColumn> {
        match self {
            Self::DeleteRow(column) => Some(column),
            _ => None,
        }
    }

    pub(crate) fn bound_view_column(&self, id: ViewId) -> Option<&ColumnName> {
        match self {
            Self::ViewColumn(column) if column.view_id() == id => Some(column.get_column_name()),
            _ => None,
        }
    }

    pub(crate) fn delete_row(version: DeleteRowVersion, source: &Self) -> Self {
        Self::DeleteRow(DeleteRowColumn::new(version, source))
    }

    pub(crate) fn view_source_column(&self) -> Option<&ColumnName> {
        match self {
            Self::TableColumn(value) => value.get_column_def().as_ref()?.name().as_ref(),
            Self::ForeignColumn(_, value) => value.get_column_def().as_ref()?.name().as_ref(),
            Self::ViewColumn(value) => value.get_column_def().as_ref()?.name().as_ref(),
            _ => None,
        }
    }

    pub(crate) fn table_column(
        alias: &AliasName,
        column: &ColumnName,
        table: TableId,
        definition: Option<&ColumnDefinition>,
        nullable: bool,
    ) -> Self {
        Self::TableColumn(TableColumnRef::new(
            alias, column, table, definition, nullable,
        ))
    }

    pub(in crate::sem) fn index_column_name(&self) -> Option<&ColumnName> {
        match self {
            Self::TableColumn(value) => Some(value.get_column_name()),
            Self::ViewColumn(value) => Some(value.get_column_name()),
            _ => None,
        }
    }

    pub(in crate::sem) fn canonicalize_index_binding(&mut self) {
        if let Self::TableColumn(value) = self {
            value.canonicalize_alias();
        }
    }

    pub(crate) fn output_column(index: usize, definition: &ColumnDefinition) -> Self {
        Self::OutputColumn(OutputColumnRef::new(index, definition))
    }
    pub(crate) const fn output_index(&self) -> Option<usize> {
        match self {
            Self::OutputColumn(value) => Some(value.index()),
            _ => None,
        }
    }
    pub(super) fn constraint_binding(&self) -> Option<(&str, &ColumnName)> {
        match self {
            Self::TableFuncColumn(value) => Some(value.constraint_binding()),
            Self::MergeRecord(value) => value.source().constraint_binding(),
            Self::CteColumn(value) => {
                Some((value.binding_alias().as_str(), value.get_column_name()))
            }
            Self::ForeignColumn(_, value)
            | Self::PendingTableColumn(value)
            | Self::XmlTableColumn(value)
            | Self::JsonTableColumn(value)
            | Self::SubQueryColumn(value) => {
                Some((value.binding_alias().as_str(), value.get_column_name()))
            }
            _ => None,
        }
    }

    pub(crate) fn cte_column(
        alias: &AliasName,
        cte_name: &CteName,
        column_name: &ColumnName,
        column_def: Option<&ColumnDefinition>,
        source_nullable: bool,
    ) -> Self {
        Self::CteColumn(CteColumnRef::new(
            alias,
            cte_name,
            column_name,
            column_def,
            source_nullable,
        ))
    }

    /// get column type
    #[must_use]
    pub fn get_type(&self) -> Option<TypeReference> {
        match self {
            Self::DeleteRow(value) => value.column_type(),
            Self::MergeRecord(value) => value.column_type(),
            Self::OutputColumn(r) => r.get_type(),
            Self::CteColumn(r) => r.get_type(),
            Self::TableColumn(r) => r.get_type(),
            Self::SystemColumn(r) => r.get_type(),
            Self::ViewColumn(r) => r.get_type(),
            Self::TableFuncColumn(r) => r.get_type(),
            Self::ForeignColumn(_, r)
            | Self::PendingTableColumn(r)
            | Self::XmlTableColumn(r)
            | Self::JsonTableColumn(r)
            | Self::SubQueryColumn(r) => r.get_type(),
            Self::UndefinedAlias(r) => r.get_type(),
            Self::UndefinedTableOrView(r) => r.get_type(),
            Self::UndefinedFunction(r) => r.get_type(),
            Self::UndefinedColumn(_) => None,
            Self::AmbiguousColumnRef(_) | Self::QualifiedFailure(_) => None,
        }
    }

    /// get column is not null
    #[must_use]
    pub fn is_not_null(&self) -> Option<bool> {
        match self {
            Self::DeleteRow(value) => value.is_not_null(),
            Self::MergeRecord(value) => value.is_not_null(),
            Self::OutputColumn(r) => r.is_not_null(),
            Self::CteColumn(r) => r.is_not_null(),
            Self::TableColumn(r) => r.is_not_null(),
            Self::SystemColumn(r) => r.is_not_null(),
            Self::ViewColumn(r) => r.is_not_null(),
            Self::TableFuncColumn(r) => r.is_not_null(),
            Self::ForeignColumn(_, r)
            | Self::PendingTableColumn(r)
            | Self::XmlTableColumn(r)
            | Self::JsonTableColumn(r)
            | Self::SubQueryColumn(r) => r.is_not_null(),
            Self::UndefinedAlias(r) => r.is_not_null(),
            Self::UndefinedTableOrView(r) => r.is_not_null(),
            Self::UndefinedFunction(r) => r.is_not_null(),
            Self::UndefinedColumn(_) => None,
            Self::AmbiguousColumnRef(_) | Self::QualifiedFailure(_) => None,
        }
    }

    /// get column definition
    #[must_use]
    pub fn get_column_def(&self) -> &Option<ColumnDefinition> {
        match self {
            Self::DeleteRow(value) => value.column_definition(),
            Self::MergeRecord(value) => value.column_definition(),
            Self::OutputColumn(r) => r.get_column_def(),
            Self::CteColumn(r) => r.get_column_def(),
            Self::TableColumn(r) => r.get_column_def(),
            Self::SystemColumn(r) => r.get_column_def(),
            Self::ViewColumn(r) => r.get_column_def(),
            Self::TableFuncColumn(r) => r.get_column_def(),
            Self::ForeignColumn(_, r)
            | Self::PendingTableColumn(r)
            | Self::XmlTableColumn(r)
            | Self::JsonTableColumn(r)
            | Self::SubQueryColumn(r) => r.get_column_def(),
            Self::UndefinedAlias(r) => r.get_column_def(),
            Self::UndefinedTableOrView(r) => r.get_column_def(),
            Self::UndefinedFunction(r) => r.get_column_def(),
            Self::UndefinedColumn(_) => &None,
            Self::AmbiguousColumnRef(_) | Self::QualifiedFailure(_) => &None,
        }
    }

    /// get column name
    #[must_use]
    pub fn get_column_name(&self) -> &ColumnName {
        match self {
            Self::DeleteRow(value) => value.column_name(),
            Self::MergeRecord(value) => value.column_name(),
            Self::OutputColumn(r) => r.get_column_name(),
            Self::CteColumn(r) => r.get_column_name(),
            Self::TableColumn(r) => r.get_column_name(),
            Self::SystemColumn(r) => r.get_column_name(),
            Self::ViewColumn(r) => r.get_column_name(),
            Self::TableFuncColumn(r) => r.get_column_name(),
            Self::ForeignColumn(_, r)
            | Self::PendingTableColumn(r)
            | Self::XmlTableColumn(r)
            | Self::JsonTableColumn(r)
            | Self::SubQueryColumn(r) => r.get_column_name(),
            Self::UndefinedAlias(r) => r.get_column_name(),
            Self::UndefinedTableOrView(r) => r.get_column_name(),
            Self::UndefinedFunction(r) => r.get_column_name(),
            Self::UndefinedColumn(c) => c,
            Self::AmbiguousColumnRef(c) => c,
            Self::QualifiedFailure(failure) => failure.column(),
        }
    }

    /// create undefined column reference instance
    pub fn undefined_column_with_report<TParseContext>(
        context: &mut TParseContext,
        column: &ColumnName,
    ) -> Result<SemScalarExpr, AnalysisError>
    where
        TParseContext: ParseContext,
    {
        Self::undefined_column_resolved(context, column)
    }

    pub(crate) fn undefined_column_resolved<TContext: ParseContext>(
        context: &mut TContext,
        column: &ColumnName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::column_not_found_in_source(column))?;
        Ok(SemScalarExpr::ColumnRef(Self::UndefinedColumn(
            column.clone(),
        )))
    }

    /// create ambiguous column reference instance
    pub fn ambiguous_column_with_report<TParseContext>(
        context: &mut TParseContext,
        column: &ColumnName,
    ) -> Result<SemScalarExpr, AnalysisError>
    where
        TParseContext: ParseContext,
    {
        Self::ambiguous_column_resolved(context, column)
    }

    pub(crate) fn ambiguous_column_resolved<TContext: ParseContext>(
        context: &mut TContext,
        column: &ColumnName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::ambiguous_column(column))?;
        Ok(SemScalarExpr::ColumnRef(Self::AmbiguousColumnRef(
            column.clone(),
        )))
    }
}

impl ColumnReferenceExpr {
    pub(crate) fn is_bound_view_column(&self) -> bool {
        match self {
            Self::ViewColumn(_) => true,
            Self::DeleteRow(value) => value.source().is_bound_view_column(),
            Self::MergeRecord(value) => value.source().is_bound_view_column(),
            _ => false,
        }
    }

    pub(crate) fn access_column(
        &self,
        context: &impl ParseContext,
    ) -> Option<QueryAccessAccessColumn> {
        use crate::sem::query_access::{AccessColumn, AccessObjectKind};
        match self {
            Self::TableColumn(value) => {
                let column = value.get_column_def().as_ref()?.name().as_ref()?;
                Some(AccessColumn::new(
                    AccessObjectKind::table(),
                    value.relation(context)?,
                    column,
                ))
            }
            Self::ViewColumn(value) => {
                let column = value.get_column_def().as_ref()?.name().as_ref()?;
                let (name, view) = context.get_view_by_id(value.view_id())?;
                let kind = if view.is_materialized() {
                    AccessObjectKind::materialized_view()
                } else {
                    AccessObjectKind::view()
                };
                Some(AccessColumn::new(kind, name, column))
            }
            Self::SystemColumn(value) => Some(AccessColumn::new(
                AccessObjectKind::table(),
                value.relation(context)?,
                value.attribute(),
            )),
            Self::DeleteRow(value) => value.source().access_column(context),
            Self::MergeRecord(value) => value.source().access_column(context),
            _ => None,
        }
    }
}

impl ColumnReferenceExpr {
    pub(crate) fn projection_expression(
        &self,
        bindings: &WildcardQualifiers,
        context: &impl ParseContext,
    ) -> Result<Expr, WildcardRewriteError> {
        if let Some(table) = self.table_column_reference()
            && let Some(relation) = table.relation(context)
            && let Some(qualifier) = bindings.reference_for(relation, table.alias())
        {
            let mut parts = qualifier.to_vec();
            parts.push(self.get_column_name().to_string());
            return Ok(Expr::projection_column(&Name::from_parts(&parts)));
        }
        let Some((alias, column)) = self.projection_reference() else {
            return Err(WildcardRewriteError::invalid(
                "wildcard column binding is unresolved",
            ));
        };
        let parts = if alias.is_empty() {
            vec![column.to_string()]
        } else {
            vec![alias.to_owned(), column.to_string()]
        };
        Ok(Expr::projection_column(&Name::from_parts(&parts)))
    }
}

impl ColumnReferenceExpr {
    pub(crate) fn visit_reference<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        visitor.column_reference(self)?;
        match self {
            Self::ForeignColumn(id, _) => {
                visitor.schema_foreign_column(*id, self.get_column_name())?
            }
            Self::TableColumn(value) => {
                if let Some(column) = value.bound_column() {
                    visitor.bound_table_column(value.table_id(), column, kind)?;
                }
            }
            Self::ViewColumn(value) => {
                if let Some(definition) = value.get_column_def()
                    && let Some(column) = definition.name()
                {
                    visitor.bound_view_column(value.view_id(), column, kind)?;
                }
            }
            Self::SystemColumn(value) => {
                visitor.bound_table_column(value.table_id(), value.attribute(), kind)?
            }
            Self::DeleteRow(value) => value.source().visit_reference(visitor, kind)?,
            Self::MergeRecord(value) => value.source().visit_reference(visitor, kind)?,
            _ => {}
        }
        Ok(())
    }
}

crate::sem::definition::definition_enum!(ColumnReferenceExpr {
    plain: [
        UndefinedAlias,
        UndefinedTableOrView,
        UndefinedFunction,
        UndefinedColumn,
        AmbiguousColumnRef
    ],
    nested: [
        DeleteRow,
        QualifiedFailure,
        MergeRecord,
        OutputColumn,
        CteColumn,
        TableColumn,
        SystemColumn,
        ViewColumn,
        PendingTableColumn,
        TableFuncColumn,
        JsonTableColumn,
        XmlTableColumn,
        SubQueryColumn
    ],
    transparent: [],
    unit: [],
    bound: [ForeignColumn],
});
