use crate::{
    ast::FdwOption,
    catalog_objects::Table,
    context::{ForeignServerId, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName},
    sem::{
        AnalysisError, CheckConstraint, ColumnCollection, ForeignTableDefinition, ForeignTableId,
        InheritedDeclarations, MissingForeignServer, OwnerSpecification, PartitionChange,
        SemanticVisitor, SourcePathWithSpan, TablePartitionBound, TriggerReferences, TypeStorage,
    },
};

/// An installed foreign table.
#[derive(Debug, Clone)]
pub struct ForeignTable(
    ForeignTableDefinition,
    std::collections::HashMap<ConstraintName, usize>,
);

impl ForeignTable {
    /// Source locations of parent alterations that changed this foreign table.
    pub fn inherited_alter_sources(&self) -> &[SourcePathWithSpan] {
        self.0.inherited_alter_sources()
    }
    pub(crate) fn record_inherited_alter(&mut self, source: &SourcePathWithSpan) {
        self.0.record_inherited_alter(source);
    }

    pub(crate) const fn origins(&self) -> &InheritedDeclarations {
        self.0.origins()
    }
    pub(crate) fn set_origins(&mut self, origins: &InheritedDeclarations) {
        self.0.set_origins(origins);
    }
    pub(crate) fn from_foreign_table_definition(
        dto: &ForeignTableDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self(dto.clone(), Self::check_positions(dto))
    }

    // Rebuild on definition installation and partition changes, which can
    // materialize checks. Renames preserve declaration positions.
    fn check_positions(
        dto: &ForeignTableDefinition,
    ) -> std::collections::HashMap<ConstraintName, usize> {
        dto.checks()
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.name().is_empty())
            .map(|(i, c)| (ConstraintName::from(c.name()), i))
            .collect()
    }
    pub(crate) fn check(&self, name: &ConstraintName) -> Option<&CheckConstraint> {
        self.0.checks().get(*self.1.get(name)?)
    }
    pub(crate) fn rename_check(
        &mut self,
        old: &ConstraintName,
        new: &ConstraintName,
    ) -> Result<(), AnalysisError> {
        let Some(position) = self.1.remove(old) else {
            return AnalysisError::raise_unexpected_none("inherited foreign check");
        };
        self.0.rename_check(position, new);
        self.1.insert(new.clone(), position);
        Ok(())
    }
    pub(crate) fn for_alter_analysis(&self, name: &FullName) -> ForeignTableDefinition {
        self.0.for_alter_analysis(name)
    }
    pub(crate) fn validate_attachment(
        &self,
        parent: &Table,
        context: &mut impl ParseContext,
    ) -> Result<Option<String>, AnalysisError> {
        self.0.validate_attachment(parent, context)
    }
    /// Direct partition parent, distinct from INHERITS parents.
    pub fn partition_parent(&self) -> Option<&DependencyIdentity> {
        self.0.partition_parent()
    }
    /// Bound analyzed against the parent partition keys.
    pub fn partition_bound(&self) -> Option<TablePartitionBound<'_>> {
        self.0.partition_bound()
    }
    pub(crate) fn apply_partition(
        &mut self,
        change: &PartitionChange,
        parent: &Table,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        self.0.apply_partition(change, parent, context)?;
        self.1 = Self::check_positions(&self.0);
        Ok(())
    }
    /// Explicitly assigned owner.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.0.owner()
    }
    /// Explicit storage strategy for a column, absent for the type default.
    pub fn column_storage(&self, name: &ColumnName) -> Option<TypeStorage> {
        self.0.column_storage(name)
    }
    /// Directly associated triggers.
    pub const fn triggers(&self) -> &TriggerReferences {
        self.0.triggers()
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.0.associate_trigger(name)
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.0.dissociate_trigger(name)
    }
    /// Logical relation identity.
    pub const fn id(&self) -> ForeignTableId {
        self.0.id()
    }
    /// Qualified catalog key.
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }
    /// Server creation resolved during analysis.
    ///
    /// # Errors
    /// Returns the requested server name if lookup failed.
    pub const fn server(&self) -> Result<ForeignServerId, &MissingForeignServer> {
        self.0.server()
    }
    /// Ordered output columns.
    pub const fn columns(&self) -> &ColumnCollection {
        self.0.columns()
    }
    /// Sources in LIKE clause order, independent of removal dependencies.
    pub fn like_sources(&self) -> &[DependencyIdentity] {
        self.0.like_sources()
    }
    /// Inheritance dependencies.
    pub fn parents(&self) -> &[DependencyIdentity] {
        self.0.parents()
    }
    /// Constraints evaluated against the complete foreign row.
    pub fn checks(&self) -> &[CheckConstraint] {
        self.0.checks()
    }
    /// Foreign server options declared for this relation.
    pub fn options(&self) -> &[FdwOption] {
        self.0.options()
    }
    #[cfg(test)]
    pub(crate) fn column_option_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.0.column_option_names()
    }
    /// Options for one column, empty when no options are declared.
    pub fn column_options(&self, name: &ColumnName) -> &[FdwOption] {
        self.0.column_options(name)
    }
    pub(crate) fn visit_references(
        &self,
        v: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        self.0.visit_references(v)
    }
}
