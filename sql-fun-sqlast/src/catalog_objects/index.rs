use crate::{
    catalog_objects::{Table, TablespaceId},
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AnalysisError, ColumnDrop, ColumnRename, Constraint, CreateIndex, ForeignKeyCandidate,
        IndexAdoptionRejection, IndexElementWithOrder, IndexId, IndexStorageValue,
        IndexTargetBinding, InsertConflict, SemScalarExpr, SemanticVisitor, SourcePathWithSpan,
    },
};

/// An installed index.
#[derive(Debug, Clone)]
pub struct Index(CreateIndex);

impl Index {
    /// Explicitly declared tablespace, if supplied by the creating SQL.
    #[must_use]
    pub fn tablespace(&self) -> Option<&str> {
        self.0.tablespace()
    }

    pub(crate) const fn from_create_index(dto: CreateIndex, _context: &impl ParseContext) -> Self {
        Self(dto)
    }
    pub(crate) fn catalog_tablespace(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceId>, AnalysisError> {
        self.0.catalog_tablespace(context)
    }
    pub(crate) fn for_alter_analysis(&self) -> CreateIndex {
        self.0.clone()
    }
    pub(crate) fn with_name(self, name: &FullName) -> Self {
        Self(self.0.with_name(name))
    }
    pub(crate) const fn attach_to_index(&mut self, parent: IndexId) {
        self.0.attach_to_index(parent)
    }
    pub(crate) fn for_adoption(self, name: &FullName, deferrable: bool) -> CreateIndex {
        let mut replacement = self.0.with_name(name);
        replacement.mark_constraint_owned();
        replacement.retain_deferrability(deferrable);
        replacement
    }
    pub(crate) const fn detach_index(&mut self) {
        self.0.detach_index()
    }
    pub(crate) fn matches_partition_index(&self, other: &Self) -> bool {
        self.0.matches_partition_index(&other.0)
    }
    pub(crate) fn partition_name(
        &self,
        table: &FullName,
        constraint: Option<&Constraint>,
        context: &impl ParseContext,
        occupied: impl Fn(&FullName) -> bool,
    ) -> FullName {
        let keys = self
            .key_column_names()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("_");
        let stem = match constraint {
            Some(Constraint::PrimaryKey(_)) => format!("{}_pkey", table.local_name()),
            Some(Constraint::Unique(_)) => format!("{}_{}_key", table.local_name(), keys),
            _ => format!(
                "{}_{}_idx",
                table.local_name(),
                if keys.is_empty() { "expr" } else { &keys }
            ),
        };
        for suffix in 0.. {
            let local = if suffix == 0 {
                stem.clone()
            } else {
                format!("{stem}{suffix}")
            };
            let candidate = FullName::new(
                &table.catalog().cloned(),
                &table.schema().cloned(),
                &LocalName::from(local.as_str()),
            );
            if &candidate != table
                && !occupied(&candidate)
                && context.get_index_impl(&candidate).is_none()
                && context.resolve_relation_name(&candidate).is_none()
            {
                return candidate;
            }
        }
        unreachable!()
    }

    pub(crate) fn for_partition(
        &self,
        child: &Table,
        name: &FullName,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        self.0.for_partition(child, name, context).map(Self)
    }
    /// Direct parent of this partition index.
    pub const fn partition_parent(&self) -> Option<&IndexId> {
        self.0.partition_parent()
    }
    /// Source of the statement that established this index.
    #[must_use]
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.0.creation_location()
    }
    /// Retained ALTER INDEX locations in application order.
    #[must_use]
    pub fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        self.0.applied_alter_locations()
    }
    /// Whether the catalog recorded a location for every applied ALTER INDEX.
    #[must_use]
    pub const fn alter_history_complete(&self) -> bool {
        self.0.alter_history_complete()
    }
    pub(crate) fn record_alteration(&mut self, source: Option<&SourcePathWithSpan>) {
        self.0.record_alteration(source)
    }
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.0.visit_references(visitor)
    }
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.0.rename_column(rename)
    }
    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.0.rename_relation(old, new)
    }
    pub(crate) fn operator_class_dependencies(
        &self,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.0.operator_class_dependencies()
    }

    /// Index access method retained from CREATE INDEX.
    pub fn access_method(&self) -> &str {
        self.0.access_method()
    }
    /// Stable identity across renames and catalog layers.
    pub const fn id(&self) -> IndexId {
        self.0.id()
    }
    /// SQL-visible name, absent when PostgreSQL would generate the name.
    pub fn sql_name(&self) -> Option<&FullName> {
        self.0.sql_name()
    }
    pub(crate) fn is_unnamed_key(&self) -> bool {
        self.0.is_unnamed_key()
    }
    /// Explicit storage override. None means the database default is in effect.
    pub fn storage_parameter(&self, name: &str) -> Option<&IndexStorageValue> {
        self.0.storage_parameter(name)
    }
    /// Explicit expression-column statistics target. None means the system default.
    pub fn statistics_target(&self, column: i32) -> Option<i32> {
        self.0.statistics_target(column)
    }
    pub(crate) fn key_column_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.0.key_column_names()
    }
    /// Whether this index enforces uniqueness.
    pub const fn is_unique(&self) -> bool {
        self.0.is_unique()
    }
    pub(crate) const fn is_partial(&self) -> bool {
        self.0.is_partial()
    }
    pub(crate) fn adoption_rejection(
        &self,
        table: &Table,
        primary_key: bool,
        context: &impl ParseContext,
    ) -> Option<IndexAdoptionRejection> {
        self.0.adoption_rejection(table, primary_key, context)
    }
    pub(crate) fn has_expression_keys(&self) -> bool {
        self.0.has_expression_keys()
    }
    pub(crate) const fn is_immediate(&self) -> bool {
        self.0.is_immediate()
    }
    pub(crate) fn foreign_key_candidate(
        &self,
        columns: &[ColumnName],
        primary: Option<&str>,
    ) -> Option<ForeignKeyCandidate<'_>> {
        self.0.foreign_key_candidate(columns, primary)
    }
    /// Whether the catalog index is deferrable.
    pub const fn is_deferrable(&self) -> bool {
        self.0.is_deferrable()
    }
    /// Retained key entries in index order.
    pub fn keys(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.0.keys()
    }
    /// Retained INCLUDE entries in index order.
    pub fn includes(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.0.includes()
    }
    /// Predicate of a partial index.
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.0.predicate()
    }
    /// Effective storage settings stored in the catalog.
    pub fn storage_parameters(&self) -> impl Iterator<Item = (&str, &IndexStorageValue)> {
        self.0.storage_parameters()
    }
    /// Retained statistics settings keyed by one-based index column number.
    pub fn statistics_targets(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.0.statistics_targets()
    }
    /// Name of the constraint that owns this index.
    pub fn owning_constraint(&self) -> Option<&str> {
        self.0.owning_constraint()
    }
    /// Whether analyzed elements permit catalog application.
    pub const fn is_applicable(&self) -> bool {
        self.0.is_applicable()
    }
    /// Completed lookup of the indexed relation.
    pub const fn target(&self) -> &IndexTargetBinding {
        self.0.target()
    }
    pub(crate) fn belongs_to(&self, context: &impl ParseContext, table: &TableName) -> bool {
        self.0.belongs_to(context, table)
    }
    /// Return the qualified catalog identity, including the target table schema.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }
    pub(crate) fn depends_on_column(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
    ) -> Result<bool, AnalysisError> {
        self.0.depends_on_column(context, change)
    }
    pub(crate) fn matches_inference(
        &self,
        conflict: &InsertConflict,
    ) -> Result<Option<bool>, AnalysisError> {
        self.0.matches_inference(conflict)
    }
}
