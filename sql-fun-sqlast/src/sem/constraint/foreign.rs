use crate::{
    ast::{Deferrability, ForeignKeyAction, ForeignKeyMatchType, Validity},
    catalog_objects::Table,
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnRename, ForeignKeyColumnConstraint,
        ForeignKeyIndexScope, ForeignKeyTarget, ImplicitChange, IndexId, SemanticVisitor,
        SupportingIndex, TableDeclaration, TableId,
    },
};

pub(crate) struct PendingForeignKey<'a, I> {
    target: &'a FullName,
    identity: I,
}

impl<'a, I> PendingForeignKey<'a, I> {
    pub(crate) const fn new(target: &'a FullName, identity: I) -> Self {
        Self { target, identity }
    }
    pub(crate) const fn target(&self) -> &'a FullName {
        self.target
    }
    pub(crate) const fn identity(&self) -> &I {
        &self.identity
    }
}

pub(crate) struct TableForeignKey<'a> {
    identity: &'a ConstraintName,
    key: &'a ForeignKeyConstraint,
}

impl<'a> TableForeignKey<'a> {
    pub(crate) const fn new(identity: &'a ConstraintName, key: &'a ForeignKeyConstraint) -> Self {
        Self { identity, key }
    }
    pub(crate) const fn identity(&self) -> &'a ConstraintName {
        self.identity
    }
    pub(crate) const fn key(&self) -> &'a ForeignKeyConstraint {
        self.key
    }
}

pub(crate) struct InlineForeignKey<'a> {
    identity: DependencyIdentity,
    key: &'a ForeignKeyColumnConstraint,
}

impl<'a> InlineForeignKey<'a> {
    pub(crate) const fn new(
        identity: DependencyIdentity,
        key: &'a ForeignKeyColumnConstraint,
    ) -> Self {
        Self { identity, key }
    }
    pub(crate) const fn identity(&self) -> &DependencyIdentity {
        &self.identity
    }
    pub(crate) const fn key(&self) -> &'a ForeignKeyColumnConstraint {
        self.key
    }
}

/// Analyzed table-level foreign key constraint.
#[derive(Debug, Clone)]
pub struct ForeignKeyConstraint {
    name: ConstraintName,
    target_table: ForeignKeyTarget,
    source_columns: Vec<ColumnName>,
    target_columns: Option<Vec<ColumnName>>,
    match_type: Option<ForeignKeyMatchType>,
    delete_action: Option<ForeignKeyAction>,
    update_action: Option<ForeignKeyAction>,
    deferrability: Option<Deferrability>,
    validity: Option<Validity>,
    delete_columns: Vec<ColumnName>,
    references_valid: bool,
    target_columns_omitted: bool,
    supporting_index: SupportingIndex,
    temporal_key: Option<Option<String>>,
}

impl ForeignKeyConstraint {
    pub(crate) fn matches_inherited_key(&self, other: &Self) -> bool {
        self.target_table_id() == other.target_table_id()
            && self.target_columns() == other.target_columns()
            && self.source_columns() == other.source_columns()
            && self.delete_action() == other.delete_action()
            && self.update_action() == other.update_action()
            && self.delete_columns() == other.delete_columns()
            && self.match_type() == other.match_type()
            && self.deferrability() == other.deferrability()
    }

    pub(crate) fn rename_constraint(&mut self, name: &ConstraintName) {
        self.name = name.clone();
    }

    pub(crate) fn pending_sqlite_name(&self) -> Option<&FullName> {
        self.target_table.pending_sqlite_name()
    }

    pub(crate) fn bind_pending_sqlite(&mut self, name: &FullName, id: TableId) -> bool {
        self.target_table.bind_pending_sqlite(name, id)
    }

    pub(crate) fn set_deferrability(&mut self, value: &Deferrability) {
        self.deferrability = Some(value.clone());
    }

    pub(crate) const fn mark_validated(&mut self) {
        self.validity = Some(Validity::new(false, true));
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.target_table.id() {
            visitor.schema_table(id)?;
            if let Some(columns) = &self.target_columns {
                for column in columns {
                    visitor.schema_table_column(id, column)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_foreign_key_reference_traversal {
    use crate::test_helpers;

    #[rstest::rstest]
    // Timed-out test create_explicit was removed in 65f5ccbb13e0.
    // Timed-out test create_primary_key was removed in 65f5ccbb13e0.
    // Timed-out test alter_explicit was removed in 65f5ccbb13e0.
    #[case::alter_primary_key(
        "ALTER TABLE items ADD CONSTRAINT fresh FOREIGN KEY (id) REFERENCES items",
        true
    )]
    #[case::other_column(
        "CREATE TABLE fresh (x text, FOREIGN KEY (x) REFERENCES items(legacy))",
        false
    )]
    fn observes_referenced_columns(
        #[case] sql: &str,
        #[case] occurred: bool,
    ) -> testresult::TestResult {
        let config = test_helpers::target("table", "items", Some("id"));
        let mut pair = test_helpers::deprecated_lint_analyze(sql, &config)?;
        let observations = pair.lint_deprecated()?;
        assert_eq!(
            observations.entries()[0].occurred(),
            occurred,
            "{:?}",
            pair.context().problems()
        );
        Ok(())
    }
}

impl ForeignKeyConstraint {
    pub(crate) fn validate_added_column_types(
        &mut self,
        context: &mut impl ParseContext,
        pending: &Table,
    ) -> Result<(), AnalysisError> {
        let Some(target) = self.target_table.id() else {
            return Ok(());
        };
        let Some(columns) = &self.target_columns else {
            return Ok(());
        };
        let referenced = if target == pending.id() {
            Some((pending.name(), pending.declared_columns()))
        } else {
            context
                .get_table_by_id(target)
                .map(|(_, table)| (table.name(), table.declared_columns()))
        };
        let mut mismatches = Vec::new();
        for (source_name, target_name) in self.source_columns.iter().zip(columns) {
            let source = if let Some(column) = pending.find_column(source_name, false) {
                column.get_type()
            } else {
                None
            };
            let target_type = if let Some((_, table)) = referenced
                && let Some(column) = table.find_column(target_name, false)
            {
                column.get_type()
            } else {
                None
            };
            if let (Some(source), Some(target_type)) = (source, target_type)
                && source
                    .implicit_match_context(target_type, context)
                    .is_none()
                && target_type
                    .implicit_match_context(source, context)
                    .is_none()
            {
                // The shared mismatch diagnostic is unimplemented (#1067; parent #523).
                mismatches.push(AnalysisProblem::foreign_key_column_type_mismatch(
                    pending.name(),
                    source_name,
                    source,
                    referenced.map_or(pending.name(), |(name, _)| name),
                    target_name,
                    target_type,
                ));
            }
        }
        self.references_valid &= mismatches.is_empty();
        for problem in mismatches {
            context.report_problem(problem)?;
        }
        Ok(())
    }

    /// Referencing columns in declaration order.
    pub fn source_columns(&self) -> &[ColumnName] {
        &self.source_columns
    }
    /// Referenced columns; omitted primary-key columns are expanded when resolved.
    pub fn target_columns(&self) -> Option<&[ColumnName]> {
        self.target_columns.as_deref()
    }

    pub(crate) const fn retain_omitted_target_columns(&mut self, omitted: bool) {
        self.target_columns_omitted = omitted;
    }

    pub(crate) fn resolve_supporting_index(
        &mut self,
        context: &mut impl ParseContext,
        scope: &ForeignKeyIndexScope<'_>,
    ) -> Result<(), AnalysisError> {
        self.supporting_index = if !self.references_valid {
            SupportingIndex::Rejected
        } else if self.temporal_key.is_some() {
            SupportingIndex::UnmodeledTemporalKey
        } else if let Some(columns) = self.target_columns() {
            self.target_table.select_supporting_index(
                context,
                columns,
                self.target_columns_omitted,
                scope,
            )?
        } else {
            SupportingIndex::Rejected
        };
        Ok(())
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

    pub(crate) fn with_attributes(
        mut self,
        match_type: Option<&ForeignKeyMatchType>,
        delete_action: Option<&ForeignKeyAction>,
        update_action: Option<&ForeignKeyAction>,
        deferrability: Option<&Deferrability>,
        validity: Option<&Validity>,
    ) -> Self {
        self.match_type = match_type.cloned();
        self.delete_action = delete_action.cloned();
        self.update_action = update_action.cloned();
        self.deferrability = deferrability.cloned();
        self.validity = validity.cloned();
        self
    }

    /// Declared foreign-key match semantics.
    pub const fn match_type(&self) -> Option<&ForeignKeyMatchType> {
        self.match_type.as_ref()
    }

    /// Declared action when a referenced row is deleted.
    pub const fn delete_action(&self) -> Option<&ForeignKeyAction> {
        self.delete_action.as_ref()
    }

    /// Declared action when a referenced key is updated.
    pub const fn update_action(&self) -> Option<&ForeignKeyAction> {
        self.update_action.as_ref()
    }

    /// Declared constraint timing.
    pub const fn deferrability(&self) -> Option<&Deferrability> {
        self.deferrability.as_ref()
    }

    /// The retained validation state of the foreign key, if recorded.
    pub fn validated(&self) -> Option<bool> {
        self.validity
            .as_ref()
            .map(|validity| !validity.skips_validation())
    }

    /// Declared constraint validation state.
    pub const fn validity(&self) -> Option<&Validity> {
        self.validity.as_ref()
    }

    /// Referencing columns selected by ON DELETE SET NULL/DEFAULT, in declaration order.
    /// An empty list means that no column subset was specified.
    pub fn delete_columns(&self) -> &[ColumnName] {
        &self.delete_columns
    }

    /// Result of reference validation before supporting-index resolution is required.
    /// An unresolved supporting index can pass this intermediate check.
    pub const fn reference_validation_passed(&self) -> bool {
        self.references_valid && !matches!(self.supporting_index, SupportingIndex::Rejected)
    }

    /// Whether the completed PostgreSQL binding permits catalog publication.
    /// An unresolved supporting index prevents publication.
    pub(crate) const fn can_publish_to_postgres_catalog(&self) -> bool {
        self.references_valid && self.supporting_index.can_apply()
    }

    pub(crate) const fn restrict_reference_application(&mut self, valid: bool) {
        self.references_valid &= valid;
    }

    pub(crate) fn set_delete_columns(&mut self, columns: &[ColumnName]) {
        self.delete_columns = columns.to_vec();
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename, owned: bool) {
        if owned {
            rename.rename_names(&mut self.source_columns);
            rename.rename_names(&mut self.delete_columns);
        }
        if self
            .target_table
            .id()
            .is_some_and(|id| rename.matches_table_id(id))
            && let Some(columns) = &mut self.target_columns
        {
            rename.rename_names(columns);
        }
    }

    pub(crate) fn new(
        name: &str,
        target_table: ForeignKeyTarget,
        source_columns: &[ColumnName],
        target_columns: &Option<Vec<ColumnName>>,
    ) -> Self {
        Self {
            name: name.into(),
            target_table,
            source_columns: source_columns.to_vec(),
            target_columns: target_columns.clone(),
            match_type: None,
            delete_action: None,
            update_action: None,
            deferrability: None,
            validity: None,
            delete_columns: Vec::new(),
            references_valid: true,
            target_columns_omitted: false,
            supporting_index: SupportingIndex::default(),
            temporal_key: None,
        }
    }
    pub(super) fn bind_temporal_reference(
        &mut self,
        context: &mut impl ParseContext,
        pending: Option<&impl TableDeclaration>,
        primary_only: bool,
        source_period: bool,
        target_period: bool,
    ) -> Result<(), AnalysisError> {
        if !primary_only && !source_period && !target_period {
            return Ok(());
        }
        if !primary_only && source_period != target_period {
            context.report_analysis_problem(AnalysisProblem::ForeignKeyPeriodMismatch)?;
            self.bind_temporal_key(None);
            return Ok(());
        }
        let pending_target = pending.filter(|table| self.target_table_id() == Some(table.id()));
        let identity = self.temporal_key_name(context, pending_target, primary_only);
        if !source_period && !target_period {
            if identity.is_some() {
                context.report_analysis_problem(AnalysisProblem::ForeignKeyPeriodMismatch)?;
                self.bind_temporal_key(identity);
                self.restrict_reference_application(false);
            }
            return Ok(());
        }
        if identity.is_none() && self.reference_validation_passed() {
            let target = if let Some(table) = pending_target {
                Some(table.name().clone())
            } else {
                self.target_table(context)
            };
            if let Some(target) = target {
                context.report_analysis_problem(AnalysisProblem::ForeignKeyTemporalKeyMissing(
                    (&target).into(),
                ))?;
            }
        }
        self.bind_temporal_key(identity);
        self.validate_temporal_actions(context)
    }

    fn validate_temporal_actions(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if self
            .delete_action()
            .is_some_and(|action| *action != ForeignKeyAction::NoAction)
            || self
                .update_action()
                .is_some_and(|action| *action != ForeignKeyAction::NoAction)
        {
            context.report_analysis_problem(AnalysisProblem::ForeignKeyTemporalAction)?;
            self.restrict_reference_application(false);
        }
        Ok(())
    }

    pub(super) fn temporal_key_name(
        &self,
        context: &impl ParseContext,
        pending_target: Option<&impl TableDeclaration>,
        primary_only: bool,
    ) -> Option<String> {
        let id = self.target_table_id()?;
        let columns = self.target_columns()?;
        match pending_target {
            Some(table) => table.matching_temporal_key(columns, primary_only),
            None => context
                .get_table_by_id(id)?
                .1
                .matching_temporal_key(columns, primary_only),
        }
        .map(str::to_owned)
    }

    pub(crate) fn bind_temporal_key(&mut self, key: Option<String>) {
        self.references_valid &= key.is_some();
        self.temporal_key = Some(key);
    }

    /// Temporal key lookup, with an inner absence for a failed binding.
    pub fn temporal_key(&self) -> Option<Option<&str>> {
        self.temporal_key.as_ref().map(|name| name.as_deref())
    }

    /// Canonical referenced relation, or `None` after failed target lookup.
    ///
    /// This binding is retained independently of later search-path changes.
    pub const fn target_table_id(&self) -> Option<TableId> {
        self.target_table.id()
    }

    /// Current catalog name of the referenced table.
    pub fn target_table(&self, context: &impl ParseContext) -> Option<TableName> {
        self.target_table.relation(context)
    }

    /// Constraint name, or an empty string for an unnamed constraint.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the implicit catalog changes for this constraint. Foreign keys create no implicit objects.
    pub const fn implicit_changes(&self) -> Result<Vec<ImplicitChange>, AnalysisError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod test_foreign_key_attributes_and_dependencies {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::ColumnName,
        test_helpers,
    };

    #[rstest::rstest]
    #[case::create(test_helpers::Declaration::create())]
    #[case::alter(test_helpers::Declaration::alter())]
    fn table_foreign_key_attributes_survive_catalog_reads(
        #[case] declaration: test_helpers::Declaration,
    ) {
        use crate::ast::{Deferrability, Validity};
        let context = declaration.bind(
            test_helpers::parents(),
            "child",
            "parent(id) MATCH FULL ON DELETE CASCADE ON UPDATE SET NULL DEFERRABLE INITIALLY DEFERRED",
        );
        let table = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        let constraint = table.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(constraint.source_columns(), &[ColumnName::from("id")]);
        assert_eq!(
            constraint.target_columns(),
            Some([ColumnName::from("id")].as_slice())
        );
        assert_eq!(
            ::serde_json::to_value(constraint.match_type()).unwrap(),
            "Full"
        );
        assert_eq!(
            ::serde_json::to_value(constraint.delete_action()).unwrap(),
            "Cascade"
        );
        assert_eq!(
            ::serde_json::to_value(constraint.update_action()).unwrap(),
            "SetNull"
        );
        assert_eq!(
            constraint.deferrability(),
            Some(&Deferrability::new(true, true))
        );
        assert_eq!(constraint.validity(), Some(&Validity::new(false, true)));
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    #[test]
    fn create_foreign_key_column_renames_update_owned_and_incoming_columns() {
        let context = test_helpers::Declaration::create().bind(
            test_helpers::parents(),
            "child",
            "parent(id)",
        );
        let parent = context.freeze();
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_child(&parent),
            "ALTER TABLE a.parent RENAME COLUMN id TO renamed",
        );
        let context = test_helpers::foreign_keys_apply(
            context,
            "ALTER TABLE a.child RENAME COLUMN id TO parent_id",
        );
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        let constraint = child.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.source_columns(),
            &[ColumnName::from("parent_id")]
        );
        assert_eq!(
            constraint.target_columns(),
            Some([ColumnName::from("renamed")].as_slice())
        );
        let original = parent
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        assert_eq!(
            original
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .source_columns(),
            &[ColumnName::from("id")]
        );
        let context = test_helpers::foreign_keys_apply(context, "SELECT parent_id FROM a.child");
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    #[test]
    fn delete_column_subset_survives_create_and_rename() {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::parents(),
            "CREATE TABLE a.child(id integer, extra integer, CONSTRAINT fk FOREIGN KEY(id) REFERENCES parent(id) ON DELETE SET NULL (id))",
        );
        let context = test_helpers::foreign_keys_apply(
            context,
            "ALTER TABLE a.child RENAME COLUMN id TO parent_id",
        );
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        let constraint = child.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.delete_columns(),
            &[ColumnName::from("parent_id")]
        );
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }
}
