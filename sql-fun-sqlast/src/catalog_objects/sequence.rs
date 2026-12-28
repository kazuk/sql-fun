use crate::{
    context::ParseContext,
    names::{ColumnName, FullName},
    sem::{
        AlterObjSubCommand, AlterSequence, AnalysisError, ColumnOwnershipKind, CreateSequence,
        ForeignTableId, ObjectPrivilegeDeclaration, OwnerSpecification, SequenceId,
        SequenceOwnership, SourcePathWithSpan, TableId, ViewId,
    },
};

/// Installed sequence state, including subsequent changes to its definition.
#[derive(Debug, Clone)]
pub struct Sequence {
    temporary: bool,
    name: FullName,
    identity: SequenceId,
    creation_location: Option<SourcePathWithSpan>,
    alter_statements: Vec<AlterSequence>,
    owner: Option<OwnerSpecification>,
    owned_by: Option<SequenceOwnership>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

impl Sequence {
    pub(crate) fn from_create_sequence(dto: &CreateSequence, _context: &impl ParseContext) -> Self {
        Self {
            temporary: dto.temporary(),
            name: dto.name().clone(),
            identity: dto.id(),
            creation_location: dto.creation_location().cloned(),
            alter_statements: Vec::new(),
            owner: dto.owner().cloned(),
            owned_by: dto.ownership().cloned(),
            privilege_declarations: Vec::new(),
        }
    }
    /// Successfully applied ALTER SEQUENCE statements in application order.
    #[must_use]
    pub fn alter_statements(&self) -> &[AlterSequence] {
        &self.alter_statements
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    /// Current name of the owning table in the effective catalog.
    pub fn owned_by<'a>(&self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        if let Some(id) = self.foreign_owner() {
            return Some(context.foreign_table_by_id(id)?.name());
        }
        Some(context.get_table_by_id(self.owning_table_id()?)?.0)
    }

    /// The bound owning column, when available.
    pub const fn owning_column(&self) -> Option<&ColumnName> {
        if let Some(owning) = &self.owned_by {
            owning.column()
        } else {
            None
        }
    }

    pub(crate) fn rename_owning_column(&mut self, destination: &ColumnName) {
        if let Some(
            SequenceOwnership::TableColumn(_, column, _)
            | SequenceOwnership::ViewColumn(_, column, _),
        ) = &mut self.owned_by
        {
            column.clone_from(destination);
        }
    }

    pub(crate) const fn is_identity_sequence(&self) -> bool {
        matches!(
            self.owned_by,
            Some(
                SequenceOwnership::TableColumn(_, _, ColumnOwnershipKind::Internal)
                    | SequenceOwnership::ViewColumn(_, _, ColumnOwnershipKind::Internal)
                    | SequenceOwnership::ForeignColumn(_, _, ColumnOwnershipKind::Internal)
            )
        )
    }

    pub(crate) const fn foreign_owner(&self) -> Option<ForeignTableId> {
        if let Some(SequenceOwnership::ForeignColumn(id, _, _)) = &self.owned_by {
            Some(*id)
        } else {
            None
        }
    }

    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    #[cfg(test)]
    pub(crate) fn same_catalog_identity(&self, other: &Self) -> bool {
        self.identity == other.identity
    }

    /// apply `alter sequence`
    pub fn apply_alter(&mut self, alter_seq: &AlterSequence) -> Result<(), AnalysisError> {
        self.apply_alter_if_applicable(alter_seq).map(|_| ())
    }

    pub(crate) fn apply_alter_if_applicable(
        &mut self,
        alter_seq: &AlterSequence,
    ) -> Result<bool, AnalysisError> {
        if !alter_seq.can_apply() {
            return Ok(false);
        }
        let mut updated = self.clone();
        updated.apply_alter_in(alter_seq)?;
        *self = updated;
        Ok(true)
    }

    fn apply_alter_in(&mut self, alter_seq: &AlterSequence) -> Result<(), AnalysisError> {
        self.alter_statements.push(alter_seq.clone());
        if let Some(dependency) = alter_seq.owned_by() {
            self.owned_by = dependency.ownership().cloned();
        }

        for cmd in alter_seq.commands() {
            match cmd {
                AlterObjSubCommand::ColumnStorage(..)
                | AlterObjSubCommand::ColumnCompression(..)
                | AlterObjSubCommand::DependsOnExtension(_)
                | AlterObjSubCommand::NoDependsOnExtension(_) => {
                    return AnalysisError::raise_unexpected_input("materialized view command");
                }
                AlterObjSubCommand::ChangeOwner(s) => {
                    self.change_owner(s);
                }
                AlterObjSubCommand::Activation(_)
                | AlterObjSubCommand::RowSecurity(_)
                | AlterObjSubCommand::ReplicaIdentity(_)
                | AlterObjSubCommand::ColumnDefinition(_)
                | AlterObjSubCommand::ColumnType(_)
                | AlterObjSubCommand::ColumnAttributes(_)
                | AlterObjSubCommand::AddConstraint(_)
                | AlterObjSubCommand::ChangeConstraint(_)
                | AlterObjSubCommand::DropCluster
                | AlterObjSubCommand::SetUnlogged(_)
                | AlterObjSubCommand::DropOids
                | AlterObjSubCommand::SetTablespace(_)
                | AlterObjSubCommand::Partition(..)
                | AlterObjSubCommand::Inheritance(..)
                | AlterObjSubCommand::TypedTable(..)
                | AlterObjSubCommand::SetAccessMethod(_)
                | AlterObjSubCommand::Storage(_)
                | AlterObjSubCommand::ClusterOn(_)
                | AlterObjSubCommand::Rejected(_)
                | AlterObjSubCommand::RejectedDefaultTarget(_)
                | AlterObjSubCommand::RenameTo(_)
                | AlterObjSubCommand::AddColumn(_)
                | AlterObjSubCommand::AlterColumn(_, _)
                | AlterObjSubCommand::RenameConstraint(..)
                | AlterObjSubCommand::RenameColumn(_)
                | AlterObjSubCommand::DropColumn(_)
                | AlterObjSubCommand::DropColumnDefault(_)
                | AlterObjSubCommand::SetTableColumnDefault(_)
                | AlterObjSubCommand::SetColumnDefault(_, _) => {
                    AnalysisError::raise_unexpected_input("unexpected alter sequence alter cmd")?;
                    AnalysisError::never()
                }
            }
        }
        Ok(())
    }

    /// Source location of the SQL statement that established this definition.
    #[must_use]
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    /// Whether the sequence was declared temporary.
    #[must_use]
    pub const fn temporary(&self) -> bool {
        self.temporary
    }

    pub(crate) fn with_catalog_name(&self, name: &FullName) -> Self {
        let mut definition = self.clone();
        definition.name = name.clone();
        definition
    }

    /// Bound table that owns this sequence, if any.
    pub const fn owning_table_id(&self) -> Option<TableId> {
        match &self.owned_by {
            Some(owning) => owning.table_id(),
            None => None,
        }
    }

    /// Bound view that owns this sequence, if any.
    pub const fn owning_view_id(&self) -> Option<ViewId> {
        match &self.owned_by {
            Some(owning) => owning.view_id(),
            None => None,
        }
    }

    /// Retained ownership; None means no ownership information was supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    /// Return this declaration’s catalog identity.
    pub const fn id(&self) -> SequenceId {
        self.identity
    }

    /// get sequence name
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    pub(crate) fn identity_owner<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<Option<(&'a FullName, &ColumnName)>, AnalysisError> {
        let Some(owner) = self
            .owned_by
            .as_ref()
            .filter(|_| self.is_identity_sequence())
        else {
            return Ok(None);
        };
        let Some(column) = owner.column() else {
            return AnalysisError::raise_unexpected_none("identity sequence owner column");
        };
        Ok(Some((owner.bound_owner(context)?.0, column)))
    }

    pub(crate) fn permits_role_owner_change(
        &self,
        context: &mut impl ParseContext,
        owner: &OwnerSpecification,
    ) -> Result<bool, AnalysisError> {
        if let Some(owning @ SequenceOwnership::ViewColumn(..)) = &self.owned_by
            && Some(owner) != self.owner()
        {
            return owning.permits_sequence(context, self.name(), Some(owner));
        }
        Ok(true)
    }
}
