//! Shared-reference and mutable semantic-tree traversal without name resolution.

use crate::catalog_objects::CollationId;

use crate::{
    context::TypeId,
    names::{ColumnName, FullName, TableName},
    sem::{
        AccessKind, AliasSpec, AnalysisError, ArraySubqueryExpr, ColumnCollection,
        ColumnDefinition, ColumnReferenceExpr, ColumnRename, ForeignTableId, IndexId, InsertTarget,
        MembershipExpr, OperatorIdentity, OverloadVariant, OwnershipIdentity, QueryName,
        QueryOrder, QueryWindow, ResolvedOperator, ResultColumnCollection, SemScalarExpr,
        SequenceId, SetOperationQuery, TableId, TableSampleSource, TextSearchConfigurationId,
        TextSearchDictionaryId, TypeReference, ViewId, XmlOperand, data_source::JoinExprDataSource,
    },
};

#[derive(Default)]
pub(crate) struct TypeReferences(Vec<TypeReference>);

impl TypeReferences {
    pub(crate) fn into_types(self) -> Vec<TypeReference> {
        self.0
    }
}

impl SemanticVisitor for TypeReferences {
    fn schema_type(&mut self, reference: &TypeReference) -> Result<(), AnalysisError> {
        if !reference.is_dynamic() && !self.0.contains(reference) {
            self.0.push(reference.clone());
        }
        Ok(())
    }
}

/// How the semantic tree acquired a column reference.
#[derive(Clone, Copy)]
pub(crate) enum ColumnReferenceKind {
    Expression,
    Wildcard,
    /// A field retained to represent the shape of a nominal whole-row value.
    WholeRowField,
    /// The field named by a member selection on a nominal whole-row value.
    SelectedRowField,
    Assignment,
    /// A catalog destination synthesized for INSERT DEFAULT VALUES.
    DefaultInsert,
}

impl ColumnReferenceKind {
    pub const fn is_dependency_reference(self) -> bool {
        !matches!(self, Self::WholeRowField | Self::DefaultInsert)
    }
}

/// Observe completed semantic bindings through shared references only.
/// Visitor state can change; semantic nodes and their retained metadata cannot.
pub(crate) trait SemanticVisitor {
    fn cte_dependency_order(&self) -> bool {
        false
    }

    /// Canonical collation bound by a stored expression.
    fn schema_collation(&mut self, _name: &FullName, _id: Option<CollationId>) {}

    /// Namespace bound by a catalog-object reference.
    fn schema_namespace(&mut self, _name: &FullName) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Role bound by a catalog-object reference.
    fn catalog_role(&mut self, _name: &FullName) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Database bound by a catalog-object reference.
    fn catalog_database(&mut self, _name: &FullName) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Text search configuration bound by a catalog-object reference.
    fn schema_text_search_configuration(
        &mut self,
        _id: TextSearchConfigurationId,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Text search dictionary bound by a catalog-object reference.
    fn schema_text_search_dictionary(
        &mut self,
        _id: TextSearchDictionaryId,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Backing relation of a standalone composite, keyed by its owning declaration.
    fn schema_composite_relation(&mut self, _id: TypeId) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Index declaration bound by an expression.
    fn schema_index(&mut self, _id: IndexId) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Sequence declaration bound by an expression.
    fn schema_sequence(&mut self, _id: SequenceId) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Exact routine identity retained by a catalog-object reference.
    fn schema_routine(&mut self, _identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Exact declaration selected for a routine invocation.
    fn routine_call(&mut self, _identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Canonical relation binding in the shared table/view namespace.
    fn schema_relation_identity(&mut self, _name: &FullName) -> Result<(), AnalysisError> {
        Ok(())
    }

    /// Observe column references even when their catalog binding is incomplete.
    fn column_reference(&mut self, _reference: &ColumnReferenceExpr) -> Result<(), AnalysisError> {
        Ok(())
    }

    // The base row already visits its fields through the legacy callbacks.
    fn bound_view_column(
        &mut self,
        id: ViewId,
        column: &ColumnName,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if matches!(kind, ColumnReferenceKind::SelectedRowField) {
            return Ok(());
        }
        self.schema_view_column(id, column)
    }

    fn bound_table_column(
        &mut self,
        id: TableId,
        column: &ColumnName,
        kind: ColumnReferenceKind,
    ) -> Result<(), AnalysisError> {
        if matches!(kind, ColumnReferenceKind::SelectedRowField) {
            return Ok(());
        }
        self.schema_table_column(id, column)
    }

    fn schema_view_column(
        &mut self,
        _id: ViewId,
        _column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn schema_table_column(
        &mut self,
        _id: TableId,
        _column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn schema_table(&mut self, _id: TableId) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn schema_foreign_column(
        &mut self,
        id: ForeignTableId,
        _column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        self.schema_foreign_table(id)
    }
    fn schema_foreign_table(&mut self, _id: ForeignTableId) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn schema_view(&mut self, _id: ViewId) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn schema_relation(&mut self, _name: &FullName, _view: bool) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn schema_relation_column(
        &mut self,
        relation: Option<(&FullName, bool)>,
        table: Option<TableId>,
        column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = table {
            self.schema_table_column(id, column)
        } else if let Some((name, view)) = relation {
            self.schema_column(name, view, column)
        } else {
            Ok(())
        }
    }
    fn schema_column(
        &mut self,
        _name: &FullName,
        _view: bool,
        _column: &ColumnName,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn schema_function(&mut self, _name: &FullName) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn composite_member(&mut self, _base: &TypeReference, _member: &str) {}
    fn schema_type(&mut self, _reference: &TypeReference) -> Result<(), AnalysisError> {
        Ok(())
    }

    fn enter_rows_functions(&mut self) {}
    fn leave_rows_functions(&mut self, _alias: &AliasSpec, _ordinality: bool) {}
    fn access_purpose(&mut self, _kind: AccessKind) {}
    fn access_join(&mut self, _join: &JoinExprDataSource) {}
    fn leave_access_join(&mut self) {}
    fn access_table_action(&mut self, _id: TableId, _kind: AccessKind) {}

    fn access_view_action(&mut self, _id: ViewId, _kind: AccessKind) {}

    fn access_action(&mut self, _name: &FullName, _kind: AccessKind) {}
    /// Exact operator declaration selected by semantic analysis.
    fn operator_overload(&mut self, _operator: &OperatorIdentity) {}
    fn function_overload(&mut self, _name: &FullName, _overload: &OverloadVariant) {}

    fn function_binding(&mut self, _name: &FullName, _alias: &AliasSpec, _columns: &[ColumnName]) {}

    // Placement validators inspect written operands, not definitions behind bindings.
    fn walk_source_column_values(&self) -> bool {
        true
    }
    fn walk_whole_row_fields(&self) -> bool {
        true
    }
    fn enter_join(&mut self) {}
    fn join_right(&mut self) {}
    fn leave_join(&mut self, _using: &[ColumnName], _natural: bool, _alias: Option<&AliasSpec>) {}
    fn source_outputs(&mut self, _columns: &[ColumnName]) {}
    fn assignment_target(&mut self, _target: &SemScalarExpr) {}
    fn enter_cte(&mut self, _name: &str, _columns: &[ColumnName]) {}
    /// A generated CTE result with inputs identified by regular output positions.
    fn generated_cte_output(
        &mut self,
        _name: &ColumnName,
        _key_positions: impl Iterator<Item = usize>,
    ) {
    }
    fn cte_columns(&mut self, _name: &str, _columns: &[ColumnName]) {}
    fn cte_source(&mut self, _name: &str, _alias: &AliasSpec) {}
    fn table_binding(&mut self, _name: &TableName) {}

    fn relation_identity(&mut self, _name: &FullName) {}
    // Observe the node before its already-analyzed children.
    fn enter_expression(&mut self, _expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn expression(&mut self, _expression: &SemScalarExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn sampling_input(&mut self, _value: &SemScalarExpr, _target: &TypeReference) {}
    fn table_sample(&mut self, _sample: &TableSampleSource) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn assignment(
        &mut self,
        _value: &SemScalarExpr,
        _target: &InsertTarget,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn assignment_value(
        &mut self,
        _value: &SemScalarExpr,
        _target: &TypeReference,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn dml_returning(&mut self, columns: &ResultColumnCollection) -> Result<(), AnalysisError>
    where
        Self: Sized,
    {
        columns.visit(self)
    }
    fn array_subquery(&mut self, _value: &ArraySubqueryExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn membership(&mut self, _value: &MembershipExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn subscript(&mut self, _value: &SemScalarExpr) {}
    // UPDATE/DELETE finalize subquery projections before surrounding uses.
    // INSERT SELECT instead receives destination assignment context.
    fn enter_dml(&mut self) {}
    fn leave_dml(&mut self) {}
    fn enter_query(&mut self) {}
    fn enter_set_operation(&mut self) {}
    fn leave_set_operation(&mut self) {}
    fn set_output(&mut self, _index: usize, name: &str, value: &SemScalarExpr) {
        self.output(name, value);
    }
    fn enter_set_operand(&mut self) {}
    fn leave_set_operand(&mut self) {}
    fn leave_query(&mut self) {}
    fn cte(&mut self, _name: &str) {}
    fn relation(&mut self, _name: Option<&str>, _alias: &str, _columns: &[String]) {}
    fn derived(&mut self, _alias: &str, _columns: &[String]) {}
    fn output(&mut self, _name: &str, _value: &SemScalarExpr) {}
    /// Every VALUES row contributes to its output positions.
    fn values_output(&mut self, _index: usize, name: &str, value: &SemScalarExpr) {
        self.output(name, value);
    }
    /// Plain DISTINCT compares all completed SELECT output positions.
    fn distinct_outputs(&mut self) {}
    fn join_sensitive_star(&mut self) {}
    fn projection(
        &mut self,
        _name: &Option<ColumnName>,
        _explicit: bool,
        _expanded: bool,
        _value: &SemScalarExpr,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn result_name(&mut self, _name: &Option<ColumnName>, _explicit: bool, _value: &SemScalarExpr) {
    }
    fn bound_definition(&mut self, _column: &ColumnDefinition, _destination: &SemScalarExpr) {}
    fn derived_binding(&mut self, _alias: &AliasSpec, _columns: &[ColumnName]) {}
    fn table_identity(&mut self, _id: TableId) {}

    fn view_identity(&mut self, _id: ViewId) {}

    fn view_binding(&mut self, id: ViewId, _alias: &AliasSpec) {
        self.view_identity(id);
    }

    fn table_source(&mut self, id: TableId, _alias: &AliasSpec) {
        self.table_identity(id);
    }

    fn predicate(&mut self, _value: &SemScalarExpr) {}
    fn order_operator(
        &mut self,
        _value: &SemScalarExpr,
        _operator: &ResolvedOperator,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn row_count(&mut self, _value: &SemScalarExpr) {}
    fn window_definition(&mut self, _window: &QueryWindow) {}
    fn frame_offset(
        &mut self,
        _value: &SemScalarExpr,
        _mode: &str,
        _order: &[QueryOrder],
        _reference: Option<&QueryName>,
    ) {
    }
    fn set_operation(&mut self, _query: &SetOperationQuery) -> Result<(), AnalysisError> {
        Ok(())
    }
}

/// Rewrite semantic nodes and refresh metadata through mutable references.
pub(crate) trait SemanticVisitorMut {
    fn finalize_order(&mut self, _order: &mut QueryOrder) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn invalid_recursive_cte(&mut self) {}
    fn table_function(
        &mut self,
        _expression: &mut SemScalarExpr,
        _alias: &AliasSpec,
        _columns: &mut ColumnCollection,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    /// An operand used as a SQL boolean, independently of its surrounding result.
    fn boolean_input(&mut self, _value: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        Ok(())
    }

    // Placement validators inspect written operands, not definitions behind bindings.
    fn walk_source_column_values(&self) -> bool {
        true
    }
    fn enter_join(&mut self) {}
    fn join_right(&mut self) {}
    fn leave_join(&mut self, _using: &[ColumnName], _natural: bool, _alias: Option<&AliasSpec>) {}
    fn source_outputs(&mut self, _columns: &[ColumnName]) {}
    fn assignment_target(&mut self, _target: &mut SemScalarExpr) {}
    fn cte_columns(&mut self, _name: &str, _columns: &[ColumnName]) {}
    fn cte_dependency_order(&self) -> bool {
        false
    }
    fn recursive_anchor(
        &mut self,
        _name: &str,
        _aliases: &[String],
        _columns: &ResultColumnCollection,
    ) {
    }
    fn cte_source(&mut self, _name: &str, _alias: &AliasSpec) {}
    fn table_binding(&mut self, _name: &mut TableName) {}

    fn relation_identity(&mut self, _name: &FullName) {}
    // Normalize context-free expressions before walking their newly analyzed children.
    fn enter_expression(&mut self, _expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn expression(&mut self, _expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn sampling_input(&mut self, _value: &SemScalarExpr, _target: &TypeReference) {}
    fn xml_operand(&mut self, _operand: &mut XmlOperand) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn table_sample(&mut self, _sample: &mut TableSampleSource) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn assignment(
        &mut self,
        _value: &mut SemScalarExpr,
        _target: &InsertTarget,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn assignment_value(
        &mut self,
        _value: &mut SemScalarExpr,
        _target: &TypeReference,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn dml_returning(&mut self, columns: &mut ResultColumnCollection) -> Result<(), AnalysisError>
    where
        Self: Sized,
    {
        columns.walk(self)
    }
    fn array_subquery(&mut self, _value: &mut ArraySubqueryExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn membership(&mut self, _value: &mut MembershipExpr) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn subscript(&mut self, _value: &SemScalarExpr) {}
    // UPDATE/DELETE finalize subquery projections before surrounding uses.
    // INSERT SELECT instead receives destination assignment context.
    fn enter_dml(&mut self) {}
    fn leave_dml(&mut self) {}
    fn enter_query(&mut self) {}
    fn enter_set_operand(&mut self) {}
    fn leave_set_operand(&mut self) {}
    fn leave_query(&mut self) {}
    fn cte(&mut self, _name: &str) {}
    fn relation(&mut self, _name: Option<&str>, _alias: &str, _columns: &[String]) {}
    fn derived(&mut self, _alias: &str, _columns: &[String]) {}
    fn output(&mut self, _name: &str, _value: &mut SemScalarExpr) {}
    fn join_sensitive_star(&mut self) {}
    fn projection(
        &mut self,
        _name: &mut Option<ColumnName>,
        _explicit: bool,
        _expanded: bool,
        _value: &mut SemScalarExpr,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn result_name(
        &mut self,
        _name: &mut Option<ColumnName>,
        _explicit: bool,
        _value: &SemScalarExpr,
    ) {
    }
    fn bound_definition(&mut self, _column: &mut ColumnDefinition, _destination: &SemScalarExpr) {}
    fn derived_binding(&mut self, _alias: &AliasSpec, _columns: &[ColumnName]) {}
    fn table_identity(&mut self, _id: TableId) {}

    fn view_identity(&mut self, _id: ViewId) {}

    fn view_binding(&mut self, id: ViewId, _alias: &AliasSpec) {
        self.view_identity(id);
    }

    fn table_source(&mut self, id: TableId, _alias: &AliasSpec) {
        self.table_identity(id);
    }

    fn predicate(&mut self, _value: &SemScalarExpr) {}
    /// MERGE ON is a predicate without a required Boolean type.
    fn merge_on(&mut self, value: &SemScalarExpr) {
        self.predicate(value);
    }
    fn order_operator(
        &mut self,
        _value: &SemScalarExpr,
        _operator: &ResolvedOperator,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
    fn row_count(&mut self, _value: &SemScalarExpr) {}
    fn window_definition(&mut self, _window: &QueryWindow) {}
    fn frame_offset(
        &mut self,
        _value: &SemScalarExpr,
        _mode: &str,
        _order: &[QueryOrder],
        _reference: Option<&QueryName>,
    ) {
    }
    fn set_operation(&mut self, _query: &mut SetOperationQuery) -> Result<(), AnalysisError> {
        Ok(())
    }
}

pub(crate) fn optional<V: SemanticVisitorMut>(
    value: &mut Option<SemScalarExpr>,
    visitor: &mut V,
) -> Result<(), AnalysisError> {
    if let Some(value) = value {
        value.walk(visitor)?;
    }
    Ok(())
}

pub(crate) fn visit_optional<V: SemanticVisitor>(
    value: &Option<SemScalarExpr>,
    visitor: &mut V,
) -> Result<(), AnalysisError> {
    if let Some(value) = value {
        value.visit(visitor)?;
    }
    Ok(())
}

/// Rebind exact analyzed identities while preserving SQL aliases and spelling.
pub(crate) struct RelationRenamer<'a> {
    old: &'a TableName,
    new: &'a TableName,
}
impl<'a> RelationRenamer<'a> {
    pub(crate) const fn new(old: &'a TableName, new: &'a TableName) -> Self {
        Self { old, new }
    }
}
impl SemanticVisitorMut for RelationRenamer<'_> {
    fn table_binding(&mut self, name: &mut TableName) {
        name.rename_reference(self.old, self.new);
    }
    fn expression(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        expression.rename_bound_relation(self.old, self.new);
        Ok(())
    }
}

/// Changes bound source columns without changing independently named query outputs.
pub(crate) struct ColumnRenamer<'a> {
    rename: &'a ColumnRename,
    assignment_changed: bool,
}
impl<'a> ColumnRenamer<'a> {
    pub(crate) const fn new(rename: &'a ColumnRename) -> Self {
        Self {
            rename,
            assignment_changed: false,
        }
    }
}
impl SemanticVisitorMut for ColumnRenamer<'_> {
    fn assignment_target(&mut self, target: &mut SemScalarExpr) {
        self.assignment_changed |= target.matches_column(self.rename);
        target.rename_bound_column(self.rename);
    }
    fn bound_definition(&mut self, column: &mut ColumnDefinition, _destination: &SemScalarExpr) {
        if std::mem::take(&mut self.assignment_changed) {
            column.rename_column_name(self.rename);
        }
    }

    fn result_name(
        &mut self,
        name: &mut Option<ColumnName>,
        explicit: bool,
        value: &SemScalarExpr,
    ) {
        if self.rename.rewrites_outputs()
            && !explicit
            && let Some(output) = value.renamed_column_output(self.rename)
        {
            *name = Some(output.clone());
        }
    }

    fn expression(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        expression.rename_bound_column(self.rename);
        Ok(())
    }
}
