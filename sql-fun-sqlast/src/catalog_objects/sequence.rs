use crate::{
    context::ParseContext,
    names::{ColumnName, FullName},
    sem::{
        AlterSequence, AnalysisError, CreateSequence, ForeignTableId, ObjectPrivilegeDeclaration,
        OwnerSpecification, SequenceId, SourcePathWithSpan, TableId, ViewId,
    },
};

/// Installed sequence state, including subsequent changes to its definition.
#[derive(Debug, Clone)]
pub struct Sequence(CreateSequence);

impl Sequence {
    pub(crate) fn from_create_sequence(dto: &CreateSequence, _context: &impl ParseContext) -> Self {
        Self(dto.clone())
    }
    /// Source location of the creation statement, when retained.
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.0.creation_location()
    }
    /// Applied sequence alterations in statement order.
    pub fn alter_statements(&self) -> &[AlterSequence] {
        self.0.alter_statements()
    }
    /// Privilege declarations recorded for this sequence.
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.0.privilege_declarations()
    }
    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.0.append_privilege(declaration)
    }
    /// Whether this sequence is temporary.
    pub const fn temporary(&self) -> bool {
        self.0.temporary()
    }
    pub(crate) fn with_catalog_name(&self, name: &FullName) -> Self {
        Self(self.0.with_catalog_name(name))
    }
    /// Current name of the owning table in the effective catalog.
    pub fn owned_by<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        self.0.owned_by(context)
    }
    /// Bound table that owns this sequence, if any.
    pub const fn owning_table_id(&self) -> Option<TableId> {
        self.0.owning_table_id()
    }
    /// Bound view that owns this sequence, if any.
    pub const fn owning_view_id(&self) -> Option<ViewId> {
        self.0.owning_view_id()
    }
    /// The bound owning column, when available.
    pub const fn owning_column(&self) -> Option<&ColumnName> {
        self.0.owning_column()
    }
    pub(crate) fn rename_owning_column(&mut self, destination: &ColumnName) {
        self.0.rename_owning_column(destination)
    }
    pub(crate) const fn is_identity_sequence(&self) -> bool {
        self.0.is_identity_sequence()
    }
    pub(crate) const fn foreign_owner(&self) -> Option<ForeignTableId> {
        self.0.foreign_owner()
    }
    /// Retained owner, if supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.0.owner()
    }
    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.0.change_owner(owner)
    }
    /// Return this declaration’s catalog identity.
    pub const fn id(&self) -> SequenceId {
        self.0.id()
    }
    #[cfg(test)]
    pub(crate) fn same_catalog_identity(&self, other: &Self) -> bool {
        self.0.same_catalog_identity(&other.0)
    }
    /// Current catalog name.
    pub const fn name(&self) -> &FullName {
        self.0.name()
    }
    /// Apply an analyzed sequence alteration.
    pub fn apply_alter(&mut self, alter_seq: &AlterSequence) -> Result<(), AnalysisError> {
        self.0.apply_alter(alter_seq)
    }
    pub(crate) fn apply_alter_if_applicable(
        &mut self,
        alter_seq: &AlterSequence,
    ) -> Result<bool, AnalysisError> {
        self.0.apply_alter_if_applicable(alter_seq)
    }
    pub(crate) fn identity_owner<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<Option<(&'a FullName, &ColumnName)>, AnalysisError> {
        self.0.identity_owner(context)
    }
    pub(crate) fn permits_role_owner_change(
        &self,
        context: &mut impl ParseContext,
        owner: &OwnerSpecification,
    ) -> Result<bool, AnalysisError> {
        self.0.permits_role_owner_change(context, owner)
    }
}
