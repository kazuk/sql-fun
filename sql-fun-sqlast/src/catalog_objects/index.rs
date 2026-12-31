use crate::{
    ast::Dialect,
    catalog_objects::{Table, TablespaceId},
    context::{ExtensionId, ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AlterIndex, AnalysisError, ColumnDrop, ColumnRename, ColumnRenamer, Constraint,
        CreateIndex, ForeignKeyCandidate, ForeignKeyRef, IndexAdoptionRejection, IndexAlteration,
        IndexElementCollection, IndexElementWithOrder, IndexId, IndexStorageChange,
        IndexStorageParameter, IndexStorageTarget, IndexStorageValue, IndexTargetBinding,
        InsertConflict, OwnerMatch, OwnerSpecification, RelationRenamer, SemScalarExpr,
        SemanticVisitor, SourcePathWithSpan, optional,
        problem::{IndexProblem, IndexProblemKind},
    },
};

/// An installed index.
#[derive(Debug, Clone)]
pub struct Index {
    partition_parent: Option<IndexId>,
    extensions: std::collections::HashSet<ExtensionId>,
    id: IndexId,
    access_method: String,
    storage_parameters: std::collections::BTreeMap<String, IndexStorageValue>,
    statistics: std::collections::BTreeMap<i32, i32>,
    name: FullName,
    target: IndexTargetBinding,
    key_columns: IndexElementCollection,
    include_columns: IndexElementCollection,
    unique: bool,
    constraint_owned: bool,
    deferrable: bool,
    predicate: Option<SemScalarExpr>,
    nondefault_key_modifiers: bool,
    nulls_not_distinct: bool,
    resolved_tablespace: Option<TablespaceId>,
    creation_location: Option<SourcePathWithSpan>,
    applied_alter_locations: Vec<SourcePathWithSpan>,
    alter_history_complete: bool,
}

impl Index {
    pub(crate) fn matches_tablespace_move(
        &self,
        owners: &[OwnerSpecification],
        context: &impl ParseContext,
    ) -> OwnerMatch {
        if self.name().schema().is_some_and(|schema| {
            matches!(schema.as_str(), "pg_catalog" | "pg_toast")
                || schema.as_str().starts_with("pg_temp_")
                || schema.as_str().starts_with("pg_toast_temp_")
        }) {
            return OwnerMatch::DoesNotMatch;
        }
        let owner = if let Some(id) = self.target().table_id() {
            let Some((_, table)) = context.get_table_by_id(id) else {
                return OwnerMatch::Indeterminate;
            };
            if table.temporary() {
                return OwnerMatch::DoesNotMatch;
            }
            table.owner()
        } else if let Some(id) = self.target().view_id()
            && let Some((_, view)) = context.get_view_by_id(id)
        {
            view.owner()
        } else {
            return OwnerMatch::Indeterminate;
        };
        OwnerSpecification::matches_filter(owner, owners)
    }

    /// Effective tablespace for an installed PostgreSQL index.
    #[must_use]
    pub const fn resolved_tablespace(&self) -> Option<TablespaceId> {
        self.resolved_tablespace
    }

    pub(crate) const fn set_resolved_tablespace(&mut self, tablespace: TablespaceId) {
        self.resolved_tablespace = Some(tablespace);
    }

    pub(crate) fn from_create_index(dto: &CreateIndex, _context: &impl ParseContext) -> Self {
        Self {
            partition_parent: dto.partition_parent().copied(),
            extensions: std::collections::HashSet::new(),
            id: dto.id(),
            access_method: dto.access_method().to_owned(),
            storage_parameters: dto
                .storage_parameters()
                .map(|(key, value)| (key.to_owned(), value.clone()))
                .collect(),
            statistics: std::collections::BTreeMap::new(),
            name: dto.name().clone(),
            target: dto.target().clone(),
            key_columns: dto.catalog_key_columns().clone(),
            include_columns: dto.catalog_include_columns().clone(),
            unique: dto.is_unique(),
            constraint_owned: dto.owning_constraint().is_some(),
            deferrable: dto.is_deferrable(),
            predicate: dto.predicate().cloned(),
            nondefault_key_modifiers: dto.catalog_nondefault_key_modifiers(),
            nulls_not_distinct: dto.catalog_nulls_not_distinct(),
            resolved_tablespace: dto.resolved_tablespace_id(),
            creation_location: None,
            applied_alter_locations: Vec::new(),
            alter_history_complete: false,
        }
    }

    pub(crate) const fn extension_dependencies(&self) -> &std::collections::HashSet<ExtensionId> {
        &self.extensions
    }

    pub(crate) fn evaluate_storage_change(
        &mut self,
        change: &IndexStorageChange,
    ) -> Vec<IndexProblem> {
        change.evaluate_parameters(self)
    }
    pub(crate) fn apply_storage_effect(&mut self, name: &str, value: Option<&IndexStorageValue>) {
        if let Some(value) = value {
            self.storage_parameters
                .insert(name.to_owned(), value.clone());
        } else {
            self.storage_parameters.remove(name);
        }
    }
    pub(crate) fn statistics_column_problem(&self, column: i32) -> Option<IndexProblemKind> {
        self.key_columns
            .statistics_column_problem(&self.include_columns, column)
    }
    pub(crate) fn apply_statistics(&mut self, column: i32, target: i32) {
        if target == -1 {
            self.statistics.remove(&column);
        } else {
            self.statistics.insert(column, target);
        }
    }
    pub(crate) fn apply_alteration(&mut self, statement: &AlterIndex) {
        for operation in statement.operations() {
            if let IndexAlteration::ExtensionDependency(change) = operation {
                if let Some(id) = change.extension() {
                    if change.is_remove() {
                        self.extensions.remove(&id);
                    } else {
                        self.extensions.insert(id);
                    }
                }
            } else if let IndexAlteration::SetTablespace(reference) = operation {
                if let Some(id) = reference.id() {
                    self.set_resolved_tablespace(id);
                }
            } else if let Some(change) = operation.storage_change() {
                for (name, value) in change.effects() {
                    self.apply_storage_effect(name, value);
                }
            } else if let Some(change) = operation.statistics_change()
                && let Some(target) = change.effective_target()
            {
                self.apply_statistics(change.column(), target);
            }
        }
        if let Some(destination) = statement.rename_destination() {
            self.name = destination.clone();
        }
    }
    pub(crate) fn with_name(mut self, name: &FullName) -> Self {
        self.name = name.clone();
        self
    }
    pub(crate) const fn attach_to_index(&mut self, parent: IndexId) {
        self.partition_parent = Some(parent);
    }
    pub(crate) fn for_adoption(mut self, name: &FullName, deferrable: bool) -> Self {
        self.name = name.clone();
        self.constraint_owned = true;
        self.deferrable = deferrable;
        self
    }
    pub(crate) const fn detach_index(&mut self) {
        self.partition_parent = None;
    }
    pub(crate) fn matches_partition_index(&self, other: &Self) -> bool {
        self.partition_parent.is_none()
            && self.access_method == other.access_method
            && self.unique == other.unique
            && self.constraint_owned == other.constraint_owned
            && self.deferrable == other.deferrable
            && self.nulls_not_distinct == other.nulls_not_distinct
            && self.predicate == other.predicate
            && self.key_columns.matches_partition(&other.key_columns)
            && self
                .include_columns
                .matches_partition(&other.include_columns)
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
        let mut copy = self.clone().with_name(name);
        copy.target = IndexTargetBinding::table(child.name(), child.is_partitioned());
        copy.target.bind_table(child.id());
        copy.id = IndexId::next();
        copy.partition_parent = Some(self.id);
        copy.extensions.clear();
        copy.resolved_tablespace = None;
        copy.applied_alter_locations.clear();
        copy.key_columns.rebind_partition(child, context)?;
        copy.include_columns.rebind_partition(child, context)?;
        if let Some(expr) = &mut copy.predicate {
            child.rebind_partition_expression(expr, context)?;
        }
        Ok(copy)
    }
    /// Direct parent of this partition index.
    pub const fn partition_parent(&self) -> Option<&IndexId> {
        self.partition_parent.as_ref()
    }
    /// Source of the statement that established this index.
    #[must_use]
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }
    /// Retained ALTER INDEX locations in application order.
    #[must_use]
    pub fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        &self.applied_alter_locations
    }
    /// Whether the catalog recorded a location for every applied ALTER INDEX.
    #[must_use]
    pub const fn alter_history_complete(&self) -> bool {
        self.alter_history_complete
    }
    pub(crate) fn record_creation(&mut self, source: Option<&SourcePathWithSpan>) {
        self.creation_location = source.cloned();
        self.applied_alter_locations.clear();
        self.alter_history_complete = true;
    }
    pub(crate) fn record_alteration(&mut self, source: Option<&SourcePathWithSpan>) {
        if let Some(source) = source {
            self.applied_alter_locations.push(source.clone());
        } else {
            self.alter_history_complete = false;
        }
    }
}

#[cfg(test)]
mod test_provenance {
    use crate::{
        StringSpan,
        catalog_objects::Index,
        names::{FullName, TableName},
        sem::{CreateIndex, IndexElementCollection, SourcePathWithSpan},
        test_helpers::TestParseContext,
    };

    #[test]
    fn history_keeps_known_locations_when_some_history_is_unavailable() {
        let name = FullName::with_schema("public", "idx");
        let definition = CreateIndex::new(
            &name,
            &TableName::from(FullName::with_schema("public", "items")),
            &IndexElementCollection::default(),
        );
        let mut index = Index::from_create_index(&definition, &TestParseContext::default());
        let source = SourcePathWithSpan::new("schema.sql", &StringSpan::new(10, 40));

        assert!(index.creation_location().is_none());
        assert!(!index.alter_history_complete());
        index.record_alteration(Some(&source));
        assert!(!index.alter_history_complete());
        assert_eq!(index.applied_alter_locations().len(), 1);

        index.record_creation(None);
        assert!(index.creation_location().is_none());
        assert!(index.alter_history_complete());
        assert!(index.applied_alter_locations().is_empty());

        index.record_alteration(None);
        index.record_alteration(Some(&source));
        assert!(!index.alter_history_complete());
        let [retained] = index.applied_alter_locations() else {
            panic!("expected the one retained alteration");
        };
        assert_eq!(retained.source_path(), source.source_path());
        assert_eq!(retained.span().offset(), source.span().offset());
    }
}

impl Index {
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.target.view_id() {
            visitor.schema_view(id)?;
        } else if let Some(id) = self.target.table_id() {
            visitor.schema_table(id)?;
        }
        self.key_columns.visit_references(&self.target, visitor)?;
        self.include_columns
            .visit_references(&self.target, visitor)?;
        if let Some(predicate) = &self.predicate {
            predicate.visit(visitor)?;
        }
        Ok(())
    }
    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        if self
            .target
            .table_id()
            .is_some_and(|id| rename.matches_table_id(id))
            || self
                .target
                .view_id()
                .is_some_and(|id| rename.matches_view_id(id))
        {
            self.key_columns.rename_column(rename)?;
            self.include_columns.rename_column(rename)?;
            optional(&mut self.predicate, &mut ColumnRenamer::new(rename))?;
        }
        Ok(())
    }
    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        self.key_columns.rename_relation(old, new, &mut visitor)?;
        self.include_columns
            .rename_relation(old, new, &mut visitor)?;
        optional(&mut self.predicate, &mut visitor)
    }
    pub(crate) fn operator_class_dependencies(
        &self,
    ) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.key_columns
            .operator_class_dependencies(&self.access_method)
    }

    /// Index access method retained from CREATE INDEX.
    pub fn access_method(&self) -> &str {
        &self.access_method
    }
    /// Stable identity across renames and catalog layers.
    pub const fn id(&self) -> IndexId {
        self.id
    }
    /// SQL-visible name, absent when PostgreSQL would generate the name.
    pub fn sql_name(&self) -> Option<&FullName> {
        if self.is_unnamed_key() {
            None
        } else {
            Some(self.name())
        }
    }
    pub(crate) fn is_unnamed_key(&self) -> bool {
        self.constraint_owned && self.name.name().as_str().starts_with('\0')
    }
    /// Explicit storage override. None means the database default is in effect.
    pub fn storage_parameter(&self, name: &str) -> Option<&IndexStorageValue> {
        self.storage_parameters.get(name)
    }
    /// Explicit expression-column statistics target. None means the system default.
    pub fn statistics_target(&self, column: i32) -> Option<i32> {
        self.statistics.get(&column).copied()
    }
    pub(crate) fn key_column_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.key_columns.key_column_names()
    }
    /// Whether this index enforces uniqueness.
    pub const fn is_unique(&self) -> bool {
        self.unique
    }
    pub(crate) const fn is_partial(&self) -> bool {
        self.predicate.is_some()
    }
    pub(crate) fn adoption_rejection(
        &self,
        table: &Table,
        primary_key: bool,
        context: &impl ParseContext,
    ) -> Option<IndexAdoptionRejection> {
        if table.is_partitioned() {
            Some(IndexAdoptionRejection::PartitionedTable)
        } else if self.owning_constraint().is_some() {
            Some(IndexAdoptionRejection::AlreadyOwned)
        } else if self.target().table_id() != Some(table.id()) {
            Some(IndexAdoptionRejection::WrongTable)
        } else if !self.is_unique() {
            Some(IndexAdoptionRejection::Nonunique)
        } else if self.has_expression_keys() {
            Some(IndexAdoptionRejection::ExpressionKeys)
        } else if self.has_repeated_key_columns() {
            Some(IndexAdoptionRejection::RepeatedColumn)
        } else if self.is_partial() {
            Some(IndexAdoptionRejection::Partial)
        } else if self.access_method() != "btree" {
            Some(IndexAdoptionRejection::NonBtree)
        } else if self.nondefault_key_modifiers {
            Some(IndexAdoptionRejection::NondefaultModifiers)
        } else if primary_key
            && self.nulls_not_distinct
            && context
                .postgres_version()
                .is_some_and(|version| version.major() >= 16)
        {
            Some(IndexAdoptionRejection::NullsNotDistinctPrimaryKey)
        } else {
            None
        }
    }
    fn has_repeated_key_columns(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.key_column_names().any(|name| !seen.insert(name))
    }
    pub(crate) fn has_expression_keys(&self) -> bool {
        self.key_columns.has_expression_keys()
    }
}

#[cfg(test)]
mod metadata_tests {
    use crate::{
        catalog_objects::Index,
        names::{ColumnName, FullName, TableName},
        sem::{
            CreateIndex, IndexElement, IndexElementCollection, IndexElementWithOrder,
            ScalarConstExpr, SemScalarExpr, SortOrder,
        },
        test_helpers::TestParseContext,
    };

    #[test]
    fn metadata_separates_keys_includes_and_predicates() {
        let name = FullName::with_schema("public", "items");
        let table = TableName::from(name.clone());
        let key = ColumnName::from("id");
        let mut keys = IndexElementCollection::from_column_names(&vec![key.clone()].into());
        let includes =
            IndexElementCollection::from_column_names(&vec![ColumnName::from("payload")].into());
        let expression = SemScalarExpr::new_const(ScalarConstExpr::new_integer(1));
        let mut index = CreateIndex::new_with_include_column(&name, &table, &keys, &includes);
        let mut installed = Index::from_create_index(&index, &TestParseContext::default());
        assert!(installed.is_unique());
        assert!(!installed.is_partial());
        assert!(!installed.has_expression_keys());
        assert_eq!(installed.key_column_names().collect::<Vec<_>>(), [&key]);
        keys.push(IndexElementWithOrder::new(
            &IndexElement::from(&expression),
            SortOrder::Asc,
            &None,
        ));
        index = CreateIndex::new(&name, &table, &keys);
        index.set_predicate(Some(expression));
        installed = Index::from_create_index(&index, &TestParseContext::default());
        assert!(installed.is_partial());
        assert!(installed.has_expression_keys());
    }
}

impl Index {
    pub(crate) const fn is_immediate(&self) -> bool {
        !self.deferrable
    }
    pub(crate) fn supports_foreign_key_target(
        &self,
        fk: &ForeignKeyRef<'_>,
        parent: &Table,
        context: &impl ParseContext,
    ) -> bool {
        if context.dialect() == Dialect::sqlite() {
            return fk.target_columns().is_some_and(|columns| {
                columns.len() == fk.arity() && self.supports_sqlite_foreign_key(columns, parent)
            });
        }
        let primary_columns;
        let (columns, primary) = if let Some(columns) = fk.target_columns() {
            (columns, None)
        } else {
            let Some(identity) = parent.retained_primary_key_identity() else {
                return false;
            };
            primary_columns = parent
                .primary_key_columns()
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            (primary_columns.as_slice(), Some(identity))
        };
        columns.len() == fk.arity()
            && self.is_immediate()
            && self.foreign_key_candidate(columns, primary).is_some()
    }

    fn supports_sqlite_foreign_key(&self, columns: &[ColumnName], parent: &Table) -> bool {
        self.is_unique()
            && !self.is_partial()
            && self
                .key_columns
                .supports_sqlite_foreign_key(columns, parent.declared_columns())
    }

    pub(crate) fn foreign_key_candidate(
        &self,
        columns: &[ColumnName],
        primary: Option<&str>,
    ) -> Option<ForeignKeyCandidate<'_>> {
        if !self.unique
            || self.access_method != "btree"
            || self.predicate.is_some()
            || !self.key_columns.supports_foreign_key(columns)
            || primary.is_some_and(|name| self.owning_constraint() != Some(name))
        {
            return None;
        }
        Some(ForeignKeyCandidate::new(
            self.name(),
            self.id(),
            self.is_immediate(),
        ))
    }
    /// Whether the catalog index is deferrable.
    pub const fn is_deferrable(&self) -> bool {
        self.deferrable
    }
    /// Retained key entries in index order.
    pub fn keys(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.key_columns.entries()
    }
    /// Retained INCLUDE entries in index order.
    pub fn includes(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.include_columns.entries()
    }
    /// Predicate of a partial index.
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.predicate.as_ref()
    }
    /// Effective storage settings stored in the catalog.
    pub fn storage_parameters(&self) -> impl Iterator<Item = (&str, &IndexStorageValue)> {
        self.storage_parameters
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }
    /// Retained statistics settings keyed by one-based index column number.
    pub fn statistics_targets(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.statistics
            .iter()
            .map(|(&column, &target)| (column, target))
    }
    /// Name of the constraint that owns this index.
    pub fn owning_constraint(&self) -> Option<&str> {
        if self.constraint_owned {
            Some(self.name.name().as_str())
        } else {
            None
        }
    }
    /// Completed lookup of the indexed relation.
    pub const fn target(&self) -> &IndexTargetBinding {
        &self.target
    }
    pub(crate) fn belongs_to(&self, context: &impl ParseContext, table: &TableName) -> bool {
        self.target.table_id().is_some()
            && self.target.current_name(context) == Some(table.full_name())
    }
    /// Return the qualified catalog identity, including the target table schema.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }
    pub(crate) fn depends_on_column(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
    ) -> Result<bool, AnalysisError> {
        if !self.belongs_to(context, change.table()) {
            return Ok(false);
        }
        let mut affected = self.key_columns.depends_on_column(context, change)?;
        affected |= self.include_columns.depends_on_column(context, change)?;
        if let Some(predicate) = &self.predicate {
            affected |= change.expression_dependency(context, predicate)?;
        }
        Ok(affected)
    }
    pub(crate) fn matches_inference(
        &self,
        conflict: &InsertConflict,
    ) -> Result<Option<bool>, AnalysisError> {
        if !self.unique {
            return Ok(Some(false));
        }
        self.key_columns
            .matches_inference(conflict, self.predicate.as_ref())
    }
}

impl IndexStorageTarget for Index {
    fn name(&self) -> &FullName {
        self.name()
    }
    fn apply_storage_parameter(
        &mut self,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind> {
        if reset {
            self.apply_storage_effect(parameter.name(), None);
        } else {
            let value = IndexStorageValue::parse(
                self.access_method(),
                parameter.name(),
                parameter.value().unwrap_or("true"),
            )?;
            self.apply_storage_effect(parameter.name(), Some(&value));
        }
        Ok(())
    }
}
