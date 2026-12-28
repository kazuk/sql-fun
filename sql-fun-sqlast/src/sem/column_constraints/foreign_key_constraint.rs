use crate::{
    ast::{
        ColumnConstraint as AstColumnConstraint, Deferrability, ForeignKeyAction,
        ForeignKeyMatchType, TableConstraint as AstTableConstraint, Validity,
    },
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, ColumnConstraint, ColumnConstraintKind, ColumnConstraintTrait, ColumnRename,
        ForeignKeyIndexScope, ForeignKeyTarget, IndexId, SemanticVisitor, SupportingIndex, TableId,
        TypeReference,
    },
};

/// foreign key constraint
#[derive(Debug, Eq, Hash, PartialEq, Clone)]
pub struct ForeignKeyColumnConstraint {
    table_name: TableName,
    column_name: ColumnName,
    primary_key_table: ForeignKeyTarget,
    primary_key_column: Option<ColumnName>,
    primary_key_column_type: Option<TypeReference>,
    match_type: Option<ForeignKeyMatchType>,
    delete_action: Option<ForeignKeyAction>,
    update_action: Option<ForeignKeyAction>,
    deferrablity: Option<Deferrability>,
    validity: Option<Validity>,
    name: Option<ConstraintName>,
    catalog_slot: Option<usize>,
    target_columns_omitted: bool,
    supporting_index: SupportingIndex,
}

impl ForeignKeyColumnConstraint {
    pub(crate) fn matches_catalog_identity(&self, name: Option<&str>, slot: Option<usize>) -> bool {
        if let Some(slot) = slot {
            self.catalog_slot() == Some(slot)
        } else {
            self.name() == name
        }
    }

    pub(crate) fn pending_sqlite_name(&self) -> Option<&FullName> {
        self.primary_key_table.pending_sqlite_name()
    }

    pub(crate) fn bind_pending_sqlite(&mut self, name: &FullName, id: TableId) -> bool {
        self.primary_key_table.bind_pending_sqlite(name, id)
    }

    pub(crate) fn set_deferrability(&mut self, value: &Deferrability) {
        self.deferrablity = Some(value.clone());
    }

    pub(crate) const fn mark_validated(&mut self) {
        self.validity = Some(Validity::new(false, true));
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.primary_key_table.id() {
            visitor.schema_table(id)?;
            if self.primary_key_column_type.is_some()
                && let Some(column) = &self.primary_key_column
            {
                visitor.schema_table_column(id, column)?;
            }
        }
        Ok(())
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            rename.rename_name(&mut self.column_name);
        }
        if self
            .primary_key_table
            .id()
            .is_some_and(|id| rename.matches_table_id(id))
            && let Some(column) = &mut self.primary_key_column
        {
            rename.rename_name(column);
        }
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.table_name.rename_reference(old, new);
    }

    /// Create a constraint with a canonical target, or `None` for unresolved lookup.
    ///
    /// The caller supplies a completed lookup result, never an unqualified SQL name.
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        table_name: &TableName,
        column_name: &ColumnName,
        primary_key_table: Option<TableId>,
        primary_key_column: Option<&ColumnName>,
        primary_key_column_type: Option<&TypeReference>,
        match_type: Option<&ForeignKeyMatchType>,
        delete_action: Option<ForeignKeyAction>,
        update_action: Option<ForeignKeyAction>,
        deferrablity: Option<Deferrability>,
        validity: Option<Validity>,
    ) -> Self {
        Self::with_target(
            table_name,
            column_name,
            ForeignKeyTarget::new(primary_key_table),
            primary_key_column,
            primary_key_column_type,
            match_type,
            delete_action,
            update_action,
            deferrablity,
            validity,
        )
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn with_target(
        table_name: &TableName,
        column_name: &ColumnName,
        primary_key_table: ForeignKeyTarget,
        primary_key_column: Option<&ColumnName>,
        primary_key_column_type: Option<&TypeReference>,
        match_type: Option<&ForeignKeyMatchType>,
        delete_action: Option<ForeignKeyAction>,
        update_action: Option<ForeignKeyAction>,
        deferrablity: Option<Deferrability>,
        validity: Option<Validity>,
    ) -> Self {
        Self {
            table_name: table_name.clone(),
            column_name: column_name.clone(),
            primary_key_table,
            primary_key_column: primary_key_column.cloned(),
            primary_key_column_type: primary_key_column_type.cloned(),
            match_type: match_type.cloned(),
            delete_action,
            update_action,
            deferrablity,
            validity,
            name: None,
            catalog_slot: None,
            target_columns_omitted: false,
            supporting_index: SupportingIndex::default(),
        }
    }
}

#[cfg(test)]
mod test_foreign_key_binding {
    use crate::{
        ast::ForeignKeyAction,
        names::{ColumnName, FullName},
        sem::{ColumnConstraint, PgBuiltInType},
        test_helpers,
    };

    #[test]
    fn retains_the_bound_inline_reference() {
        let context = test_helpers::bind(
            test_helpers::parents(),
            "child",
            "parent(id) ON DELETE CASCADE NOT DEFERRABLE",
            false,
        );
        let constraint = test_helpers::inline(&context, &FullName::with_schema("a", "child"));
        assert!(constraint.primary_key_table_id().is_some());
        assert_eq!(
            constraint.primary_key_table(&context),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert_eq!(
            constraint.primary_key_column(),
            Some(&ColumnName::from("id"))
        );
        assert_eq!(
            constraint.primary_key_column_type(),
            Some(&PgBuiltInType::int4())
        );
        assert_eq!(constraint.delete_action, Some(ForeignKeyAction::Cascade));
        assert!(!constraint.deferrablity.as_ref().unwrap().is_deferrable());
        assert!(::serde_json::to_value(ColumnConstraint::foreign_key(constraint)).is_err());
    }
}

impl ForeignKeyColumnConstraint {
    pub(crate) fn retain_sqlite_binding(&mut self, slot: usize) {
        self.catalog_slot = Some(slot);
        self.supporting_index = SupportingIndex::TableOnly;
    }

    pub(crate) const fn retain_catalog_binding(&mut self, slot: usize, omitted: bool) {
        self.catalog_slot = Some(slot);
        self.target_columns_omitted = omitted;
    }

    pub(crate) fn dependency_identity(&self, table: TableId) -> Option<DependencyIdentity> {
        if let Some(slot) = self.dependency_slot() {
            Some(DependencyIdentity::InlineForeignKey(table, slot))
        } else {
            Some(DependencyIdentity::Constraint(table, self.name()?.into()))
        }
    }

    /// SQLite permits duplicate inline constraint names, so its edges use slots.
    pub(crate) fn dependency_slot(&self) -> Option<usize> {
        if matches!(self.supporting_index, SupportingIndex::TableOnly) || self.name().is_none() {
            self.catalog_slot()
        } else {
            None
        }
    }

    pub(crate) const fn catalog_slot(&self) -> Option<usize> {
        self.catalog_slot
    }

    pub(crate) fn resolve_supporting_index(
        &mut self,
        context: &mut impl ParseContext,
        scope: &ForeignKeyIndexScope<'_>,
    ) -> Result<(), AnalysisError> {
        self.supporting_index = if self.primary_key_column_type.is_some()
            && let Some(column) = &self.primary_key_column
        {
            self.primary_key_table.select_supporting_index(
                context,
                std::slice::from_ref(column),
                self.target_columns_omitted,
                scope,
            )?
        } else {
            SupportingIndex::Rejected
        };
        Ok(())
    }

    pub(crate) const fn references_can_apply(&self) -> bool {
        self.primary_key_column.is_some()
            && (self.catalog_slot.is_none() || self.supporting_index.can_apply())
    }

    /// Supporting index selected during semantic analysis.
    pub fn supporting_index(&self) -> Option<&FullName> {
        self.supporting_index.selected()
    }

    pub(crate) const fn supporting_index_id(&self) -> Option<IndexId> {
        self.supporting_index.id()
    }

    pub(crate) fn rename_supporting_index(&mut self, old: &FullName, new: &FullName) {
        self.supporting_index.rename(old, new);
    }

    pub(crate) fn rename_constraint(&mut self, name: &ConstraintName) {
        self.name = Some(name.clone());
    }
    pub(crate) fn retain_name(&mut self, name: Option<&str>) {
        self.name = name.map(ConstraintName::from);
    }

    pub(crate) fn retain_postgres_deferrability(&mut self, following: &[AstTableConstraint]) {
        let mut deferrable = None;
        let mut deferred = None;
        for attribute in following {
            match attribute.constraint() {
                AstColumnConstraint::Deferrability(value) => deferrable = Some(*value),
                AstColumnConstraint::Deferred => deferred = Some(true),
                AstColumnConstraint::Immediate => deferred = Some(false),
                AstColumnConstraint::Enforcement(_) => {}
                _ => break,
            }
        }
        if deferrable.is_some() || deferred.is_some() {
            let deferred = deferred.unwrap_or(false);
            self.deferrablity = Some(Deferrability::new(deferrable.unwrap_or(deferred), deferred));
        }
    }

    /// Explicit constraint name.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Declared ON DELETE action, when supplied.
    pub const fn delete_action(&self) -> Option<&ForeignKeyAction> {
        self.delete_action.as_ref()
    }

    /// Declared ON UPDATE action, when supplied.
    pub const fn update_action(&self) -> Option<&ForeignKeyAction> {
        self.update_action.as_ref()
    }

    /// Declared deferrability, when supplied.
    pub const fn deferrability(&self) -> Option<&Deferrability> {
        self.deferrablity.as_ref()
    }

    /// Whether the constraint validates existing rows.
    pub fn is_validated(&self) -> bool {
        self.validity
            .as_ref()
            .is_none_or(|value| !value.skips_validation())
    }

    /// Canonical referenced relation, or `None` after failed target lookup.
    ///
    /// Later search-path changes do not alter this retained binding.
    pub const fn primary_key_table_id(&self) -> Option<TableId> {
        self.primary_key_table.id()
    }

    /// Current catalog name of the referenced table.
    pub fn primary_key_table(&self, context: &impl ParseContext) -> Option<TableName> {
        self.primary_key_table.relation(context)
    }

    /// Referenced column, if the declaration identifies a single target column.
    pub const fn primary_key_column(&self) -> Option<&ColumnName> {
        self.primary_key_column.as_ref()
    }

    /// get primary key column type
    pub const fn primary_key_column_type(&self) -> Option<&TypeReference> {
        self.primary_key_column_type.as_ref()
    }

    /// get match type
    pub const fn match_type(&self) -> Option<&ForeignKeyMatchType> {
        self.match_type.as_ref()
    }
}

impl ColumnConstraintTrait for ForeignKeyColumnConstraint {
    fn kind(&self) -> ColumnConstraintKind {
        ColumnConstraintKind::ForeignKey
    }

    fn table_name(&self) -> &TableName {
        &self.table_name
    }

    fn column_name(&self) -> &ColumnName {
        &self.column_name
    }
}

impl ColumnConstraint {
    /// create ForeignKey variant
    pub const fn foreign_key(value: ForeignKeyColumnConstraint) -> Self {
        Self::ForeignKey(value)
    }

    /// get ForeignKey variant
    pub const fn as_foreign_key(&self) -> Option<&ForeignKeyColumnConstraint> {
        if let Self::ForeignKey(c) = self {
            Some(c)
        } else {
            None
        }
    }
}
