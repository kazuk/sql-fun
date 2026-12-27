mod arbiter;
mod ddl;
mod settings;
mod target;

pub(super) use self::ddl::ConstraintIndex;
pub(crate) use self::target::IndexTargetBehavior;
pub use self::{settings::IndexStorageValue, target::IndexTargetBinding};

use crate::{
    ast::Dialect,
    catalog_objects::OperatorClass,
    context::dependency::DependencyIdentity,
    sem::{OperatorClassId, TablespaceReference},
};

use crate::sem::{CatalogNameLookup, IndexStorageParameter, TableId};

use crate::{
    catalog_objects::{Table, TablespaceId},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, ColumnDrop, ColumnReferenceExpr, ColumnRename, ParseContext, SemScalarExpr,
        SemanticVisitor, SemanticVisitorMut, SourcePathWithSpan,
        problem::IndexProblemKind,
        traversal::{ColumnReferenceKind, ColumnRenamer, RelationRenamer, optional},
    },
};

use ::sql_fun_core::IVec;

/// Index item sort order
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq, Hash)]
pub enum SortOrder {
    /// ascending
    Asc,
    /// dessending
    Desc,
}

/// `IndexElement` has column or expression
#[derive(Debug, Clone)]
pub enum IndexElement {
    /// Column already supplied by a semantic constructor, such as an implicit constraint index.
    /// Consumers pair this name with the owning table.
    ColumnName(ColumnName),
    /// Named column from CREATE INDEX syntax, with its completed lookup outcome.
    BoundColumn(Box<ColumnReferenceExpr>),
    /// expression variant
    Expr(Box<SemScalarExpr>),
}

impl IndexElement {
    fn visit_references<V: SemanticVisitor>(
        &self,
        target: &IndexTargetBinding,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::ColumnName(column) => {
                if let Some(id) = target.view_id() {
                    visitor.schema_view_column(id, column)
                } else if let Some(id) = target.table_id() {
                    visitor.schema_table_column(id, column)
                } else {
                    Ok(())
                }
            }
            Self::BoundColumn(binding) => {
                binding.visit_reference(visitor, ColumnReferenceKind::Expression)
            }
            Self::Expr(expression) => expression.visit(visitor),
        }
    }

    fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        match self {
            Self::ColumnName(name) => rename.rename_name(name),
            Self::BoundColumn(binding) => binding.rename_column(rename),
            Self::Expr(value) => value.walk(&mut ColumnRenamer::new(rename))?,
        }
        Ok(())
    }

    fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::BoundColumn(binding) => binding.rename_relation(old, new),
            Self::Expr(expression) => expression.walk(visitor)?,
            Self::ColumnName(_) => {}
        }
        Ok(())
    }

    const fn is_expression(&self) -> bool {
        matches!(self, Self::Expr(_))
    }

    pub(in crate::sem) fn column_name(&self) -> Option<&ColumnName> {
        match self {
            Self::ColumnName(name) => Some(name),
            Self::BoundColumn(binding) => binding.index_column_name(),
            Self::Expr(expr) => expr.index_column_name(),
        }
    }
}
impl From<&ColumnName> for IndexElement {
    fn from(value: &ColumnName) -> Self {
        Self::ColumnName(value.clone())
    }
}

impl From<&SemScalarExpr> for IndexElement {
    fn from(value: &SemScalarExpr) -> Self {
        Self::Expr(Box::new(value.clone()))
    }
}

#[derive(Debug, Clone)]
enum IndexOperatorClass {
    Explicit(CatalogNameLookup, Option<OperatorClassId>),
    Default(FullName, Option<OperatorClassId>),
}

impl IndexOperatorClass {
    fn explicit(
        binding: CatalogNameLookup,
        method: &str,
        context: &impl ParseContext,
    ) -> Box<Self> {
        let id = if let Some(name) = binding.resolved_name() {
            context.operator_class_id(name, method)
        } else {
            None
        };
        Box::new(Self::Explicit(binding, id))
    }

    fn default_class(class: &OperatorClass) -> Box<Self> {
        Box::new(Self::Default(class.qualified_name(), class.id()))
    }

    fn dependency(&self, method: &str) -> Option<DependencyIdentity> {
        match self {
            Self::Explicit(_, Some(id)) | Self::Default(_, Some(id)) => {
                Some(DependencyIdentity::BoundOperatorClass(*id))
            }
            _ => Some(DependencyIdentity::OperatorClass(
                self.resolved_name()?.clone(),
                method.to_owned(),
            )),
        }
    }

    const fn resolved_name(&self) -> Option<&FullName> {
        match self {
            Self::Explicit(binding, _) => binding.resolved_name(),
            Self::Default(name, _) => Some(name),
        }
    }
}

/// combine column and sort order , `col_name`
#[derive(Debug, Clone)]
pub struct IndexElementWithOrder {
    element: IndexElement,
    operator_class: Option<Box<IndexOperatorClass>>,
    collation: Option<Box<CatalogNameLookup>>,
    nulls_first: Option<bool>,
    options: IVec<IndexStorageParameter>,
    col_name: Option<String>,
    order: SortOrder,
}

impl IndexElementWithOrder {
    /// Explicit collation and its lookup outcome.
    pub fn collation(&self) -> Option<&CatalogNameLookup> {
        self.collation.as_deref()
    }
    /// Explicit null placement, if given.
    pub const fn nulls_first(&self) -> Option<bool> {
        self.nulls_first
    }
    /// Operator class parameters in declaration order.
    pub fn class_options(&self) -> impl Iterator<Item = &IndexStorageParameter> {
        self.options.iter()
    }
    /// The effective class selected for this key.
    pub fn resolved_class(&self) -> Option<&FullName> {
        self.operator_class.as_deref()?.resolved_name()
    }

    /// Retained column or expression definition.
    pub const fn element(&self) -> &IndexElement {
        &self.element
    }

    /// Retained name declared on the entry.
    pub fn declared_name(&self) -> Option<&str> {
        self.col_name.as_deref()
    }

    /// Effective sort order in the semantic definition.
    pub const fn order(&self) -> SortOrder {
        self.order
    }

    /// create instance
    #[must_use]
    pub fn new(element: &IndexElement, order: SortOrder, col_name: &Option<String>) -> Self {
        Self {
            element: element.clone(),
            operator_class: None,
            collation: None,
            nulls_first: None,
            options: IVec::default(),
            col_name: col_name.clone(),
            order,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct IndexElementCollection(Vec<IndexElementWithOrder>);

impl IndexElementCollection {
    fn matches_partition(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|(a, b)| {
                a.order == b.order
                    && a.resolved_class() == b.resolved_class()
                    && match (&a.element, &b.element) {
                        (IndexElement::Expr(x), IndexElement::Expr(y)) => x == y,
                        _ => {
                            a.element.column_name().is_some()
                                && a.element.column_name() == b.element.column_name()
                        }
                    }
            })
    }

    fn visit_references<V: SemanticVisitor>(
        &self,
        target: &IndexTargetBinding,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for entry in &self.0 {
            entry.element.visit_references(target, visitor)?;
        }
        Ok(())
    }

    fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        for column in &mut self.0 {
            column.element.rename_relation(old, new, visitor)?;
        }
        Ok(())
    }

    pub fn from_column_names(column_names: &IVec<ColumnName>) -> Self {
        Self(
            column_names
                .iter()
                .map(|v| {
                    let col = IndexElement::from(v);
                    IndexElementWithOrder::new(&col, SortOrder::Asc, &None)
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod index_element_collection_tests {
    use crate::{
        names::ColumnName,
        sem::create_index::{
            IndexElement, IndexElementCollection, IndexElementWithOrder, SortOrder,
        },
    };
    use ::sql_fun_core::IVec;

    #[test]
    fn from_column_names_uses_asc_order_and_no_alias() {
        let columns: IVec<ColumnName> =
            vec![ColumnName::from("id"), ColumnName::from("name")].into();

        let collection = IndexElementCollection::from_column_names(&columns);

        assert_eq!(collection.0.len(), 2);
        match &collection.0[0] {
            IndexElementWithOrder {
                element: IndexElement::ColumnName(name),
                col_name,
                order,
                ..
            } => {
                assert_eq!(name, &ColumnName::from("id"));
                assert!(col_name.is_none());
                assert!(matches!(order, SortOrder::Asc));
            }
            _ => panic!("expected column name index element"),
        }
        match &collection.0[1] {
            IndexElementWithOrder {
                element: IndexElement::ColumnName(name),
                col_name,
                order,
                ..
            } => {
                assert_eq!(name, &ColumnName::from("name"));
                assert!(col_name.is_none());
                assert!(matches!(order, SortOrder::Asc));
            }
            _ => panic!("expected column name index element"),
        }
    }
}

impl IndexElementCollection {
    pub(crate) fn push(&mut self, item: IndexElementWithOrder) {
        self.0.push(item);
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum IndexAdoptionRejection {
    PartitionedTable,
    AlreadyOwned,
    WrongTable,
    Nonunique,
    ExpressionKeys,
    Partial,
    NonBtree,
    NondefaultModifiers,
    NullsNotDistinctPrimaryKey,
    RepeatedSource,
    RepeatedColumn,
}

/// Identity of an index declaration within an in-memory catalog lineage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IndexId(u64);

impl IndexId {
    // PostgreSQL identifiers cannot contain NUL. This catalog slot therefore
    // cannot collide with a declared name or resolve from SQL.
    pub(crate) fn unnamed_slot(self) -> String {
        format!("\0key{}", self.0)
    }

    pub(crate) fn next() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Relative allocation order selects the earliest eligible foreign-key index.
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("index generation counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Analyzed CREATE INDEX statement.
#[derive(Debug, Clone)]
pub struct CreateIndex {
    partition_parent: Option<IndexId>,
    id: IndexId,
    if_not_exists: bool,
    access_method: String,
    tablespace: Option<String>,
    resolved_tablespace: Option<TablespaceReference>,
    storage_parameters: std::collections::BTreeMap<String, IndexStorageValue>,
    statistics: std::collections::BTreeMap<i32, i32>,

    name: FullName,
    target: IndexTargetBinding,
    key_columns: IndexElementCollection,
    include_columns: IndexElementCollection,
    unique: bool,
    constraint_owned: bool,
    deferrable: bool,
    applicable: bool,
    predicate: Option<SemScalarExpr>,
    nondefault_key_modifiers: bool,
    nulls_not_distinct: bool,
    creation_location: Option<SourcePathWithSpan>,
    applied_alter_locations: Vec<SourcePathWithSpan>,
    alter_history_complete: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct ForeignKeyCandidate<'a> {
    name: &'a FullName,
    id: IndexId,
    immediate: bool,
}

impl ForeignKeyCandidate<'_> {
    pub(super) const fn name(&self) -> &FullName {
        self.name
    }
    pub(super) const fn id(&self) -> IndexId {
        self.id
    }
    pub(super) const fn is_immediate(&self) -> bool {
        self.immediate
    }
}

impl CreateIndex {
    /// The tablespace explicitly selected for this index.
    #[must_use]
    pub fn tablespace(&self) -> Option<&str> {
        self.tablespace.as_deref()
    }

    pub(crate) fn analyze_generated_and_apply<C: ParseContext>(
        &self,
        mut context: C,
    ) -> Result<C, AnalysisError> {
        let mut index = self.clone();
        if context.dialect() == Dialect::postgres() {
            if !index.bind_pending_table(&context) {
                return AnalysisError::raise_unexpected_none("generated index target table");
            }
            let temporary = index
                .target()
                .temporary_for_tablespace(&context)
                .unwrap_or(false);
            if !index.bind_tablespace(temporary, &mut context)? {
                return Ok(context);
            }
        }
        context.apply_create_index(&index)
    }

    pub(crate) fn bind_tablespace(
        &mut self,
        temporary: bool,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let tablespace = self.resolve_tablespace(temporary, context)?;
        let valid = tablespace.id().is_some();
        self.resolved_tablespace = Some(tablespace);
        self.applicable &= valid;
        Ok(valid)
    }

    pub(crate) fn resolve_tablespace(
        &self,
        temporary: bool,
        context: &mut impl ParseContext,
    ) -> Result<TablespaceReference, AnalysisError> {
        if let Some(tablespace) = &self.resolved_tablespace {
            return Ok(tablespace.clone());
        }
        let inherited = if let Some(parent) = self.partition_parent()
            && let Some(index) = context.get_index_by_id(*parent)
        {
            index.resolved_tablespace()
        } else {
            None
        };
        let declared = if inherited.is_some() {
            None
        } else {
            self.tablespace()
        };
        TablespaceReference::for_creation(
            declared,
            temporary,
            inherited,
            self.target().is_partitioned(),
            context,
        )
    }

    pub(crate) const fn resolved_tablespace_id(&self) -> Option<TablespaceId> {
        if let Some(reference) = &self.resolved_tablespace {
            reference.id()
        } else {
            None
        }
    }

    pub(crate) fn foreign_key_candidate(
        &self,
        columns: &[ColumnName],
        primary: Option<&str>,
    ) -> Option<ForeignKeyCandidate<'_>> {
        if !self.can_support_foreign_key(columns)
            || primary.is_some_and(|name| self.owning_constraint() != Some(name))
        {
            return None;
        }
        Some(ForeignKeyCandidate {
            name: self.name(),
            id: self.id(),
            immediate: self.is_immediate(),
        })
    }
}

impl CreateIndex {
    pub(crate) const fn attach_to_index(&mut self, parent: IndexId) {
        self.partition_parent = Some(parent);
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
        copy.resolved_tablespace = None;
        copy.tablespace = None;
        copy.applied_alter_locations.clear();
        for entry in copy
            .key_columns
            .0
            .iter_mut()
            .chain(&mut copy.include_columns.0)
        {
            if let Some(name) = entry.element.column_name() {
                entry.element = IndexElement::ColumnName(name.clone());
            } else if let IndexElement::Expr(expr) = &mut entry.element {
                child.rebind_partition_expression(expr, context)?;
            }
        }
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
        names::{FullName, TableName},
        sem::{CreateIndex, IndexElementCollection, SourcePathWithSpan},
    };

    #[test]
    fn history_keeps_known_locations_when_some_history_is_unavailable() {
        let name = FullName::with_schema("public", "idx");
        let mut index = CreateIndex::new(
            &name,
            &TableName::from(FullName::with_schema("public", "items")),
            &IndexElementCollection::default(),
        );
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

impl CreateIndex {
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
            for column in self
                .key_columns
                .0
                .iter_mut()
                .chain(self.include_columns.0.iter_mut())
            {
                column.element.rename_column(rename)?;
            }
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
            .0
            .iter()
            .filter_map(|key| key.operator_class.as_ref()?.dependency(&self.access_method))
    }

    #[cfg(test)]
    pub(crate) fn operator_classes(&self) -> impl Iterator<Item = &FullName> {
        self.key_columns
            .0
            .iter()
            .filter_map(|key| key.operator_class.as_ref()?.resolved_name())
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

    pub(crate) fn set_access_method(&mut self, method: &str) {
        self.access_method = if method.is_empty() {
            "btree".to_owned()
        } else {
            method.to_owned()
        };
    }
    /// Explicit storage override; None means the database default is in effect.
    pub fn storage_parameter(&self, name: &str) -> Option<&IndexStorageValue> {
        self.storage_parameters.get(name)
    }
    /// Explicit expression-column statistics target; None means the system default.
    pub fn statistics_target(&self, column: i32) -> Option<i32> {
        self.statistics.get(&column).copied()
    }
    pub(crate) fn apply_statistics(&mut self, column: i32, target: i32) {
        if target == -1 {
            self.statistics.remove(&column);
        } else {
            self.statistics.insert(column, target);
        }
    }
    pub(crate) fn statistics_column_problem(&self, column: i32) -> Option<IndexProblemKind> {
        use crate::sem::problem::IndexProblemKind;
        let position = usize::try_from(column - 1).ok()?;
        if let Some(element) = self.key_columns.0.get(position) {
            if element.element.is_expression() {
                None
            } else {
                Some(IndexProblemKind::non_expression_column())
            }
        } else if position < self.key_columns.0.len() + self.include_columns.0.len() {
            Some(IndexProblemKind::included_column())
        } else {
            Some(IndexProblemKind::invalid_column())
        }
    }

    pub(crate) const fn mark_constraint_owned(&mut self) {
        self.constraint_owned = true;
    }

    pub(crate) fn overlapping_include(&self) -> bool {
        let mut names: std::collections::HashSet<_> = self.key_column_names().collect();
        self.includes()
            .filter_map(|item| item.element.column_name())
            .any(|name| !names.insert(name))
    }

    pub(crate) fn key_column_names(&self) -> impl Iterator<Item = &ColumnName> {
        self.key_columns
            .0
            .iter()
            .filter_map(|key| key.element.column_name())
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
        self.key_column_names().count() != self.key_columns.0.len()
    }
}

#[cfg(test)]
mod metadata_tests {
    use crate::{
        names::{ColumnName, FullName, TableName},
        sem::{
            CreateIndex, IndexElement, IndexElementCollection, IndexElementWithOrder,
            ScalarConstExpr, SemScalarExpr, SortOrder,
        },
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
        assert!(index.is_unique());
        assert!(!index.is_partial());
        assert!(!index.has_expression_keys());
        assert_eq!(index.key_column_names().collect::<Vec<_>>(), [&key]);
        keys.push(IndexElementWithOrder::new(
            &IndexElement::from(&expression),
            SortOrder::Asc,
            &None,
        ));
        index = CreateIndex::new(&name, &table, &keys);
        index.set_predicate(Some(expression));
        assert!(index.is_partial());
        assert!(index.has_expression_keys());
    }
}

impl CreateIndex {
    pub(crate) const fn retain_deferrability(&mut self, deferrable: bool) {
        self.deferrable = deferrable;
    }

    pub(crate) const fn is_immediate(&self) -> bool {
        !self.deferrable
    }

    pub(crate) fn can_support_foreign_key(&self, columns: &[ColumnName]) -> bool {
        self.unique
            && self.access_method == "btree"
            && self.predicate.is_none()
            && !columns.is_empty()
            && self.key_columns.0.len() == columns.len()
            && columns.iter().enumerate().all(|(position, column)| {
                !columns[..position].contains(column)
                    && self.key_column_names().any(|name| name == column)
            })
    }

    /// Whether the catalog index is deferrable.
    pub const fn is_deferrable(&self) -> bool {
        self.deferrable
    }

    /// Retained key entries in index order.
    pub fn keys(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.key_columns.0.iter()
    }

    /// Retained INCLUDE entries in index order.
    pub fn includes(&self) -> impl Iterator<Item = &IndexElementWithOrder> {
        self.include_columns.0.iter()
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
        // Implicit key indexes are created with their owning constraint's name.
        if self.constraint_owned {
            Some(self.name.name().as_str())
        } else {
            None
        }
    }

    pub(crate) fn bind_pending_table(&mut self, context: &impl ParseContext) -> bool {
        self.target.bind_pending_table(context)
    }

    pub(crate) fn with_bound_table(mut self, id: TableId) -> Self {
        self.target.bind_table(id);
        self
    }

    pub(crate) fn contains_name(indexes: &[Self], name: &FullName) -> bool {
        indexes.iter().any(|index| index.name() == name)
    }
    pub(crate) fn with_name(mut self, name: &FullName) -> Self {
        self.name = name.clone();
        self
    }

    pub(crate) fn with_table_identity(mut self, table: &FullName) -> Self {
        self.target.move_pending_table(table);
        self.name = FullName::new(
            &table.catalog().cloned(),
            &table.schema().cloned(),
            self.name.name(),
        );
        self
    }

    /// Whether analyzed elements permit catalog application.
    pub const fn is_applicable(&self) -> bool {
        self.applicable
    }

    pub(crate) const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }

    pub(crate) fn set_predicate(&mut self, predicate: Option<SemScalarExpr>) {
        self.predicate = predicate;
    }

    /// Completed lookup of the indexed relation.
    pub const fn target(&self) -> &IndexTargetBinding {
        &self.target
    }

    pub(crate) fn belongs_to(&self, context: &impl ParseContext, table: &TableName) -> bool {
        self.target.table_id().is_some()
            && self.target.current_name(context) == Some(table.full_name())
    }

    pub(crate) fn from_resolved(
        name: &FullName,
        target: &IndexTargetBinding,
        keys: &IndexElementCollection,
        includes: &IndexElementCollection,
        unique: bool,
    ) -> Self {
        Self {
            if_not_exists: false,
            partition_parent: None,
            id: IndexId::next(),
            access_method: "btree".to_owned(),
            tablespace: None,
            resolved_tablespace: None,
            storage_parameters: std::collections::BTreeMap::new(),
            statistics: std::collections::BTreeMap::new(),
            name: name.clone(),
            target: target.clone(),
            key_columns: keys.clone(),
            include_columns: includes.clone(),
            unique,
            constraint_owned: false,
            deferrable: false,
            applicable: target.is_resolved(),
            predicate: None,
            nondefault_key_modifiers: false,
            nulls_not_distinct: false,
            creation_location: None,
            applied_alter_locations: Vec::new(),
            alter_history_complete: false,
        }
    }
    /// Create an index with its qualified catalog identity and resolved target table.
    #[must_use]
    pub fn new(name: &FullName, table: &TableName, key_columns: &IndexElementCollection) -> Self {
        Self::with_id(name, table, key_columns, IndexId::next())
    }

    pub(super) fn with_id(
        name: &FullName,
        table: &TableName,
        key_columns: &IndexElementCollection,
        id: IndexId,
    ) -> Self {
        Self {
            if_not_exists: false,
            partition_parent: None,
            id,
            access_method: "btree".to_owned(),
            tablespace: None,
            resolved_tablespace: None,
            storage_parameters: std::collections::BTreeMap::new(),
            statistics: std::collections::BTreeMap::new(),
            name: name.clone(),
            target: IndexTargetBinding::table(table, false),
            key_columns: key_columns.clone(),
            include_columns: IndexElementCollection::default(),
            unique: true,
            constraint_owned: false,
            deferrable: false,
            applicable: true,
            predicate: None,
            nondefault_key_modifiers: false,
            nulls_not_distinct: false,
            creation_location: None,
            applied_alter_locations: Vec::new(),
            alter_history_complete: false,
        }
    }
}

#[cfg(test)]
mod test_new {
    use crate::{
        names::{ColumnName, FullName, TableName},
        sem::create_index::{CreateIndex, IndexElementCollection},
    };

    #[test]
    fn new_sets_defaults_and_clones_fields() {
        let table = TableName::from(FullName::with_schema("public", "items"));
        let key_columns =
            IndexElementCollection::from_column_names(&vec![ColumnName::from("id")].into());

        let index = CreateIndex::new(
            &FullName::with_schema("public", "idx_items_id"),
            &table,
            &key_columns,
        );

        assert_eq!(index.name, FullName::with_schema("public", "idx_items_id"));
        assert!(index.target().table_id().is_none());
        assert_eq!(index.key_columns.0.len(), 1);
        assert_eq!(index.include_columns.0.len(), 0);
        assert!(index.unique);
    }
}

impl CreateIndex {
    /// Create a qualified index with `include_columns`
    #[must_use]
    pub fn new_with_include_column(
        name: &FullName,
        table: &TableName,
        key_columns: &IndexElementCollection,
        include_columns: &IndexElementCollection,
    ) -> Self {
        Self {
            if_not_exists: false,
            partition_parent: None,
            id: IndexId::next(),
            access_method: "btree".to_owned(),
            tablespace: None,
            resolved_tablespace: None,
            storage_parameters: std::collections::BTreeMap::new(),
            statistics: std::collections::BTreeMap::new(),
            name: name.clone(),
            target: IndexTargetBinding::table(table, false),
            key_columns: key_columns.clone(),
            include_columns: include_columns.clone(),
            unique: true,
            constraint_owned: false,
            deferrable: false,
            applicable: true,
            predicate: None,
            nondefault_key_modifiers: false,
            nulls_not_distinct: false,
            creation_location: None,
            applied_alter_locations: Vec::new(),
            alter_history_complete: false,
        }
    }
}

#[cfg(test)]
mod test_new_with_include_column {
    use crate::{
        names::{ColumnName, FullName, TableName},
        sem::create_index::{CreateIndex, IndexElementCollection},
    };

    #[test]
    fn new_with_include_column_preserves_include_columns() {
        let table = TableName::from(FullName::with_schema("public", "items"));
        let key_columns =
            IndexElementCollection::from_column_names(&vec![ColumnName::from("id")].into());
        let include_columns =
            IndexElementCollection::from_column_names(&vec![ColumnName::from("metadata")].into());

        let index = CreateIndex::new_with_include_column(
            &FullName::with_schema("public", "idx_items_id"),
            &table,
            &key_columns,
            &include_columns,
        );

        assert_eq!(index.key_columns.0.len(), 1);
        assert_eq!(index.include_columns.0.len(), 1);
        assert!(index.unique);
    }
}

impl CreateIndex {
    /// Return the qualified catalog identity, including the target table schema.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

impl CreateIndex {
    pub(crate) fn depends_on_column(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
    ) -> Result<bool, AnalysisError> {
        if !self.belongs_to(context, change.table()) {
            return Ok(false);
        }
        let mut affected = false;
        for element in self
            .key_columns
            .0
            .iter()
            .chain(self.include_columns.0.iter())
        {
            affected |= element.element.depends_on_column(context, change)?;
        }
        if let Some(predicate) = &self.predicate {
            affected |= change.expression_dependency(context, predicate)?;
        }
        Ok(affected)
    }
}
impl IndexElement {
    fn depends_on_column(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
    ) -> Result<bool, AnalysisError> {
        match self {
            Self::ColumnName(name) => Ok(change.matches_name(context, name)),
            Self::BoundColumn(binding) => Ok(binding
                .index_column_name()
                .is_some_and(|name| change.matches_name(context, name))),
            Self::Expr(expression) => change.expression_dependency(context, expression),
        }
    }
}
