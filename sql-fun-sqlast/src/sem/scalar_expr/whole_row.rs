use crate::sem::ForeignTableId;
use crate::{
    ast::Dialect,
    context::ParseContext,
    names::{AliasName, ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnCollection, ColumnDefinition, ColumnRename,
        QueryProblem, SemScalarExpr, TableId, TypeDefinition, TypeReference, ViewId,
        scalar_expr::indirect::IndirectionExpr,
        traversal::{ColumnReferenceKind, SemanticVisitor, SemanticVisitorMut},
    },
};

/// A whole-row value retains a source occurrence rather than a fabricated column.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WholeRowExpr {
    qualifier: FullName,
    lookup: RowLookup,
    fields: WholeRowFields,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
enum RowLookup {
    Source(Box<RowSource>),
    #[serde(skip)]
    Table(TableId, Box<RowSource>),
    #[serde(skip)]
    ForeignTable(ForeignTableId, Box<RowSource>),
    #[serde(skip)]
    View(Box<ViewRowSource>),
    Failed(RowFailure),
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct RowSource {
    alias: AliasName,
    type_ref: Option<TypeReference>,
    levels_up: usize,
    not_null: Option<bool>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
struct ViewRowSource {
    source: RowSource,
    id: ViewId,
}

impl WholeRowExpr {
    /// Bound value of a selected exposed field, preserving source aliases.
    pub(crate) fn field_value(&self, name: &str) -> Option<&SemScalarExpr> {
        self.fields.value(name)
    }
    pub(super) fn has_renamed_field(&self, rename: &ColumnRename) -> bool {
        self.fields
            .0
            .iter()
            .any(|field| field.value.renamed_column_output(rename).is_some())
    }

    pub(super) fn rename_column(&mut self, rename: &ColumnRename) {
        if let Some(id) = self.table_id()
            && rename.matches_table_id(id)
        {
            for field in &mut self.fields.0 {
                if let Some(name) = field.value.renamed_column_output(rename) {
                    field.name = name.clone();
                }
            }
        }
    }

    pub(super) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        let source = match &mut self.lookup {
            RowLookup::Source(source)
            | RowLookup::ForeignTable(_, source)
            | RowLookup::Table(_, source) => source,
            RowLookup::View(view) => &mut view.source,
            RowLookup::Failed(_) => return,
        };
        if let Some(ty) = &mut source.type_ref {
            ty.rename_relation(old, new);
        }
    }

    pub(crate) fn resolved(
        qualifier: &FullName,
        alias: &AliasName,
        table: Option<TableId>,
        type_ref: Option<&TypeReference>,
        levels_up: usize,
        not_null: Option<bool>,
        fields: &WholeRowFields,
    ) -> Self {
        Self {
            qualifier: qualifier.clone(),
            lookup: RowLookup::source(alias, table, type_ref, levels_up, not_null),
            fields: fields.clone(),
        }
    }

    fn failed(
        context: &mut impl ParseContext,
        qualifier: &FullName,
        failure: RowFailure,
    ) -> Result<SemScalarExpr, AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::query(failure.problem(qualifier)))?;
        Ok(SemScalarExpr::whole_row(&Self {
            qualifier: qualifier.clone(),
            lookup: RowLookup::failed(failure),
            fields: WholeRowFields::default(),
        }))
    }

    /// Requested logical source qualifier.
    pub const fn qualifier(&self) -> &FullName {
        &self.qualifier
    }
    /// Selected local source alias; absent when lookup failed.
    pub fn alias(&self) -> Option<&AliasName> {
        self.lookup.source_ref().map(|s| &s.alias)
    }
    /// Bound view identity for a nominal view row.
    pub const fn view_id(&self) -> Option<ViewId> {
        match &self.lookup {
            RowLookup::View(view) => Some(view.id),
            RowLookup::Source(_)
            | RowLookup::ForeignTable(..)
            | RowLookup::Table(_, _)
            | RowLookup::Failed(_) => None,
        }
    }

    pub(crate) const fn is_nominal_relation(&self) -> bool {
        self.table_id().is_some()
            || self.view_id().is_some()
            || matches!(self.lookup, RowLookup::ForeignTable(..))
    }

    pub(crate) fn with_foreign_id(mut self, id: ForeignTableId) -> Self {
        if let RowLookup::Source(source) = self.lookup {
            self.lookup = RowLookup::ForeignTable(id, source);
        }
        self
    }
    pub(crate) fn with_view_id(mut self, id: Option<ViewId>) -> Self {
        if let Some(id) = id
            && let RowLookup::Source(source) = self.lookup
        {
            self.lookup = RowLookup::View(Box::new(ViewRowSource {
                source: *source,
                id,
            }));
        }
        self
    }

    /// Nominal table identity, when the selected source is a table.
    pub const fn table_id(&self) -> Option<TableId> {
        match &self.lookup {
            RowLookup::Table(id, _) => Some(*id),
            RowLookup::Source(_) | RowLookup::ForeignTable(..) => None,
            RowLookup::View(_) | RowLookup::Failed(_) => None,
        }
    }

    /// Current name of the bound table in the effective catalog.
    pub fn relation<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        if let RowLookup::ForeignTable(id, _) = self.lookup {
            return Some(context.foreign_table_by_id(id)?.name());
        }
        Some(context.get_table_by_id(self.table_id()?)?.0)
    }
    /// Query levels between this reference and its selected source.
    pub fn levels_up(&self) -> Option<usize> {
        self.lookup.source_ref().map(|s| s.levels_up)
    }
    /// Structured completed lookup failure; distinguishes missing and ambiguous sources.
    pub fn failure_code(&self) -> Option<&'static str> {
        self.lookup.failure().map(RowFailure::code)
    }

    pub(super) fn get_type(&self) -> Option<TypeReference> {
        let source = self.lookup.source_ref()?;
        if let Some(ty) = &source.type_ref {
            return Some(ty.clone());
        }
        Some(self.fields.get_type())
    }
    pub(super) const fn is_not_null(&self) -> Option<bool> {
        if let Some(source) = self.lookup.source_ref() {
            source.not_null
        } else {
            None
        }
    }
    pub(super) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.fields.walk(visitor)?;
        Ok(())
    }
    pub(super) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(id) = self.table_id() {
            visitor.schema_table(id)?;
        } else if let Some(id) = self.view_id() {
            visitor.schema_view(id)?;
        } else if let RowLookup::ForeignTable(id, _) = self.lookup {
            visitor.schema_foreign_table(id)?;
        }
        if visitor.walk_whole_row_fields() {
            let kind = if self.is_nominal_relation() {
                ColumnReferenceKind::WholeRowField
            } else {
                ColumnReferenceKind::Expression
            };
            self.fields.visit(visitor, kind)?;
        }
        Ok(())
    }
}

impl RowLookup {
    fn source(
        alias: &AliasName,
        table: Option<TableId>,
        type_ref: Option<&TypeReference>,
        levels_up: usize,
        not_null: Option<bool>,
    ) -> Self {
        let source = Box::new(RowSource::new(alias, type_ref, levels_up, not_null));
        if let Some(id) = table {
            Self::Table(id, source)
        } else {
            Self::Source(source)
        }
    }
    const fn failed(failure: RowFailure) -> Self {
        Self::Failed(failure)
    }
    const fn source_ref(&self) -> Option<&RowSource> {
        match self {
            Self::Source(source) | Self::ForeignTable(_, source) | Self::Table(_, source) => {
                Some(source)
            }
            Self::View(view) => Some(&view.source),
            Self::Failed(_) => None,
        }
    }
    const fn failure(&self) -> Option<&RowFailure> {
        match self {
            Self::Failed(problem) => Some(problem),
            Self::Source(_) | Self::ForeignTable(..) | Self::Table(_, _) | Self::View(_) => None,
        }
    }
}

impl SemScalarExpr {
    pub(crate) fn whole_row(row: &WholeRowExpr) -> Self {
        Self::WholeRow(Box::new(row.clone()))
    }
    /// Fields exposed by this composite value, including source-occurrence aliases.
    pub(crate) fn composite_columns(
        &self,
        context: &impl ParseContext,
    ) -> Option<ColumnCollection> {
        // A generic record cast preserves a constructor's anonymous field shape.
        if let Some(row) = self.row_constructor() {
            return row.get_type().row_columns(context);
        }
        // A scalar table-function source also retains projection fields. Its
        // scalar type must not become a composite merely because fields exist.
        let columns = self.get_type()?.row_columns(context)?;
        if let Some(row) = self.as_whole_row() {
            Some(row.fields.columns())
        } else {
            Some(columns)
        }
    }

    /// Columns available to SQL field references and composite star expansion.
    pub(crate) fn composite_projection_columns(
        &self,
        context: &impl ParseContext,
    ) -> Option<ColumnCollection> {
        if self.is_opaque_record_member(context) {
            return None;
        }
        self.composite_columns(context)
    }

    pub(super) fn is_opaque_record_member(&self, context: &impl ParseContext) -> bool {
        context.dialect() == Dialect::postgres() && self.is_anonymous_record_member()
    }

    fn is_anonymous_record_member(&self) -> bool {
        if let Self::TypeCast(cast) = self {
            return cast
                .record_operand()
                .is_some_and(Self::is_anonymous_record_member);
        }
        self.as_indirection()
            .is_some_and(IndirectionExpr::is_member_reference)
            && self
                .get_type()
                .is_some_and(|ty| ty.is_record() && ty.is_array() != Some(true))
    }

    /// Completed qualified whole-row binding, including failed lookup outcomes.
    pub fn as_whole_row(&self) -> Option<&WholeRowExpr> {
        match self {
            Self::WholeRow(row) => Some(row),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
enum RowFailure {
    NotFound,
    Ambiguous,
    UnknownDatabase,
    CrossDatabase,
}
impl RowFailure {
    const fn not_found() -> Self {
        Self::NotFound
    }
    const fn ambiguous() -> Self {
        Self::Ambiguous
    }
    const fn unknown_database() -> Self {
        Self::UnknownDatabase
    }
    const fn cross_database() -> Self {
        Self::CrossDatabase
    }
    fn problem(&self, qualifier: &FullName) -> QueryProblem {
        let reference = format!("{qualifier}.*");
        match self {
            Self::NotFound => QueryProblem::column_source_not_found(&reference),
            Self::Ambiguous => QueryProblem::column_source_ambiguous(&reference),
            Self::UnknownDatabase => QueryProblem::unknown_database(&reference),
            Self::CrossDatabase => QueryProblem::column_cross_database(&reference),
        }
    }
    const fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "column_source_not_found",
            Self::Ambiguous => "column_source_ambiguous",
            Self::UnknownDatabase => "unknown_database",
            Self::CrossDatabase => "column_cross_database",
        }
    }
}
impl WholeRowExpr {
    pub(crate) fn not_found_after_notification(qualifier: &FullName) -> SemScalarExpr {
        SemScalarExpr::whole_row(&Self {
            qualifier: qualifier.clone(),
            lookup: RowLookup::failed(RowFailure::not_found()),
            fields: WholeRowFields::default(),
        })
    }

    pub(crate) fn not_found(
        context: &mut impl ParseContext,
        qualifier: &FullName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        Self::failed(context, qualifier, RowFailure::not_found())
    }
    pub(crate) fn ambiguous(
        context: &mut impl ParseContext,
        qualifier: &FullName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        Self::failed(context, qualifier, RowFailure::ambiguous())
    }
    pub(crate) fn unknown_database(
        context: &mut impl ParseContext,
        qualifier: &FullName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        Self::failed(context, qualifier, RowFailure::unknown_database())
    }
    pub(crate) fn cross_database(
        context: &mut impl ParseContext,
        qualifier: &FullName,
    ) -> Result<SemScalarExpr, AnalysisError> {
        Self::failed(context, qualifier, RowFailure::cross_database())
    }
}

#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct WholeRowFields(Vec<WholeRowField>);

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct WholeRowField {
    name: ColumnName,
    value: SemScalarExpr,
}
impl WholeRowField {
    fn new(name: &ColumnName, value: &SemScalarExpr) -> Self {
        Self {
            name: name.clone(),
            value: value.clone(),
        }
    }
    fn definition(&self) -> ColumnDefinition {
        ColumnDefinition::new(
            &Some(self.name.clone()),
            self.value.get_type().as_ref(),
            self.value.is_not_null(),
            &[],
        )
    }
}
impl WholeRowFields {
    fn value(&self, name: &str) -> Option<&SemScalarExpr> {
        self.0
            .iter()
            .find(|field| field.name.as_str() == name)
            .map(|field| &field.value)
    }
    pub(crate) fn scalar_not_null(&self) -> Option<bool> {
        match self.0.as_slice() {
            [field] => field.value.is_not_null(),
            _ => None,
        }
    }

    pub(crate) fn push(&mut self, name: &ColumnName, value: &SemScalarExpr) {
        self.0.push(WholeRowField::new(name, value));
    }
    fn columns(&self) -> ColumnCollection {
        ColumnCollection::new(self.0.iter().map(WholeRowField::definition).collect())
    }
    fn get_type(&self) -> TypeReference {
        TypeReference::dynamic(&TypeDefinition::implicit_composite(&self.columns()))
    }
    fn walk<V: SemanticVisitorMut>(&mut self, visitor: &mut V) -> Result<(), AnalysisError> {
        for field in &mut self.0 {
            field.value.walk(visitor)?;
        }
        Ok(())
    }
    fn visit<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        for field in &self.0 {
            field.value.visit_with_column_kind(visitor, kind)?;
        }
        Ok(())
    }
}

impl RowSource {
    fn new(
        alias: &AliasName,
        type_ref: Option<&TypeReference>,
        levels_up: usize,
        not_null: Option<bool>,
    ) -> Self {
        Self {
            alias: alias.clone(),
            type_ref: type_ref.cloned(),
            levels_up,
            not_null,
        }
    }
}

crate::sem::definition::definition_struct!(WholeRowExpr {
    plain: [qualifier],
    nested: [],
    analysis: [lookup, fields],
});
