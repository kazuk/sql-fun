mod ddl;
use crate::{
    ast::Dialect,
    context::dependency::DependencyIdentity,
    names::{ColumnName, ConstraintName, FullName as NamesFullName, TableName},
    sem::{
        AlterColumnType, AnalysisError, CatalogNameLookup, CheckConstraint,
        CollateColumnConstraint, ColumnConstraint, ColumnConstraintView, ColumnDrop,
        ColumnNullabilityConstraint, ColumnRename, ConstraintAction, ConstraintNames,
        DeclarationCollation, DefaultColumnConstraint, DependencyExpression, DropDependencyKind,
        ForeignKeyColumnConstraint, GeneratedColumnConstraint, IdentityColumnConstraint,
        ParseContext, SemScalarExpr, SemanticVisitor, SemanticVisitorMut, TableExpression, TableId,
        TypeReference, WithTypmod, traversal::ColumnRenamer,
    },
};

/// The retained source of an explicit column collation.
#[derive(Clone, Copy, Debug)]
pub enum ColumnCollation<'a> {
    /// A declaration with a catalog lookup result.
    Declaration(&'a CatalogNameLookup),
    /// An inline collation constraint.
    Inline(&'a CollateColumnConstraint),
}

impl<'a> ColumnCollation<'a> {
    const fn declaration(lookup: &'a CatalogNameLookup) -> Self {
        Self::Declaration(lookup)
    }

    const fn inline(constraint: &'a CollateColumnConstraint) -> Self {
        Self::Inline(constraint)
    }

    /// Retained catalog lookup for a declaration collation.
    pub const fn lookup(&self) -> Option<&'a CatalogNameLookup> {
        match self {
            Self::Declaration(lookup) => Some(lookup),
            Self::Inline(_) => None,
        }
    }

    /// Name retained by an inline COLLATE constraint.
    pub fn inline_name(&self) -> Option<&'a str> {
        match self {
            Self::Declaration(_) => None,
            Self::Inline(constraint) => Some(constraint.collation_name()),
        }
    }
}

/// column definitions
#[derive(Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColumnDefinition {
    name: Option<ColumnName>,
    type_ref: Option<TypeReference>,
    #[deprecated = "query from constraints"]
    is_not_null: Option<bool>,
    #[deprecated = "query from constraints"]
    default: Option<Box<TableExpression>>,
    constraints: Vec<ColumnConstraint>,
    #[serde(default, skip_serializing_if = "ColumnAttributes::is_empty")]
    attributes: ColumnAttributes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    declaration: Option<Box<ColumnDeclaration>>,
}

// Keep declaration-only metadata out of the inline size of every column binding.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct ColumnDeclaration {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    rejected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    nullability_conflict: bool,
    requested_type: Option<WithTypmod<TypeReference>>,
    collation: DeclarationCollation,
}

/// Persistent PostgreSQL per-column planning attributes.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct ColumnAttributes {
    statistics_target: Option<i32>,
    n_distinct: Option<String>,
    n_distinct_inherited: Option<String>,
}
impl ColumnAttributes {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

impl ColumnDefinition {
    pub(crate) fn explicit_not_null(&self) -> Option<&ColumnNullabilityConstraint> {
        self.constraints
            .iter()
            .filter_map(ColumnConstraint::as_nullability)
            .find(|constraint| constraint.is_not_null())
    }

    pub(super) fn dependency_expressions<'a>(
        &'a self,
        table: TableId,
        name: &ColumnName,
    ) -> Vec<DependencyExpression<'a>> {
        let mut expressions = Vec::new();
        if let Some(default) = self.retained_default() {
            expressions.push(DependencyExpression::new(
                DependencyIdentity::ColumnDefault(table, name.clone()),
                default,
            ));
        }
        if let Some(generated) = self.generated_constraint() {
            expressions.push(DependencyExpression::new(
                DependencyIdentity::GeneratedColumn(table, name.clone()),
                generated.retained_expression(),
            ));
        }
        let mut unnamed = 0;
        for check in self
            .constraints
            .iter()
            .filter_map(ColumnConstraint::as_check)
        {
            let dependent = if let Some(name) = check.name() {
                DependencyIdentity::Constraint(table, name.into())
            } else {
                let identity = DependencyIdentity::InlineCheck(table, name.clone(), unnamed);
                unnamed += 1;
                identity
            };
            if check.can_apply() {
                expressions.push(DependencyExpression::new(
                    dependent,
                    check.retained_expression(),
                ));
            }
        }
        expressions
    }

    pub(super) fn inline_checks(&self) -> impl Iterator<Item = CheckConstraint> {
        self.constraints
            .iter()
            .filter_map(ColumnConstraint::as_check)
            .map(CheckConstraint::from_foreign_inline)
    }

    pub(super) fn index_inline_constraints(
        &self,
        column: usize,
        locations: &mut std::collections::HashMap<ConstraintName, (usize, usize)>,
        slots: &mut std::collections::HashMap<usize, (usize, usize)>,
    ) {
        for (index, item) in self.constraints.iter().enumerate() {
            if let Some(key) = item.as_foreign_key()
                && let Some(slot) = key.catalog_slot()
            {
                slots.insert(slot, (column, index));
            }
            if let Some(name) = item.catalog_constraint_name() {
                locations.insert(name.into(), (column, index));
            }
        }
    }

    pub(super) fn inline_constraint_names(
        &self,
    ) -> impl Iterator<Item = (&str, &ColumnConstraint)> {
        self.constraints
            .iter()
            .filter_map(|constraint| Some((constraint.catalog_constraint_name()?, constraint)))
    }

    pub(super) fn find_inline_foreign_key(
        &self,
        name: Option<&str>,
        slot: Option<usize>,
    ) -> Option<&ColumnConstraint> {
        ColumnConstraintView::new(&self.constraints).find_inline_foreign_key(name, slot)
    }

    pub(super) fn survives_as_non_generated(
        &self,
        context: &impl ParseContext,
        change: &ColumnDrop,
    ) -> bool {
        !self.has_generation()
            && self
                .name()
                .as_ref()
                .is_some_and(|name| !change.matches_name(context, name))
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(reference) = &self.type_ref {
            visitor.schema_type(reference)?;
        }
        for constraint in &self.constraints {
            constraint.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn reserve_check_names(&self, names: &mut ConstraintNames) {
        for constraint in &self.constraints {
            if let Some(check) = constraint.as_check() {
                names.reserve(check.name().unwrap_or_default());
            }
        }
    }

    #[expect(deprecated)]
    pub(crate) fn replace_default(&mut self, default: Option<DefaultColumnConstraint>) {
        self.default = None;
        self.constraints
            .retain(|constraint| constraint.as_default().is_none());
        if let Some(default) = default {
            self.push_constraint(ColumnConstraint::default(default));
        }
    }

    #[expect(deprecated)]
    pub(super) fn expressions_mut(&mut self) -> impl Iterator<Item = &mut TableExpression> {
        self.constraints
            .iter_mut()
            .filter_map(ColumnConstraint::retained_expression_mut)
            .chain(self.default.as_deref_mut())
    }

    /// Mutates a staged column in place; discard it if the visitor fails.
    pub(crate) fn walk_expressions(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        for expression in self.expressions_mut() {
            expression.edit().walk(visitor)?;
        }
        Ok(())
    }

    /// Effective retained default expression.
    pub fn default_expression(&self) -> Option<&SemScalarExpr> {
        self.retained_default().map(TableExpression::expression)
    }

    #[expect(deprecated)]
    pub(crate) fn retained_default(&self) -> Option<&TableExpression> {
        self.constraints
            .iter()
            .find_map(|constraint| {
                constraint
                    .as_default()
                    .map(DefaultColumnConstraint::retained_expression)
            })
            .or(self.default.as_deref())
    }

    pub(crate) fn set_projection_name(&mut self, name: &ColumnName) {
        self.name = Some(name.clone());
    }
    pub(crate) fn rename_column_name(&mut self, rename: &ColumnRename) {
        self.rename_constraint_columns(rename, true);
        if let Some(name) = &mut self.name {
            rename.rename_name(name);
        }
    }
    pub(crate) fn rename_column_dependencies(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        self.rename_constraint_columns(rename, owned);
        self.rename_expressions(&mut ColumnRenamer::new(rename))
    }
    fn rename_constraint_columns(&mut self, rename: &ColumnRename, owned: bool) {
        for constraint in &mut self.constraints {
            constraint.rename_column(rename, owned);
        }
    }

    /// Requested declaration type and modifiers, separate from canonical identity.
    pub fn requested_type(&self) -> Option<&WithTypmod<TypeReference>> {
        self.declaration.as_ref()?.requested_type.as_ref()
    }

    pub(crate) fn apply_type_change(&mut self, change: &AlterColumnType) {
        self.type_ref = change.value().target().cloned();
        self.retain_requested_type(change.requested());
        self.declaration.get_or_insert_default().collation = change.collation().clone();
    }

    pub(crate) fn retain_requested_type(&mut self, value: &WithTypmod<TypeReference>) {
        let declaration = self.declaration.get_or_insert_default();
        declaration.requested_type = Some(value.clone());
    }

    pub(crate) fn retain_declaration_collation(&mut self, collation: &DeclarationCollation) {
        self.declaration.get_or_insert_default().collation = collation.clone();
    }

    /// Retained explicit declaration collation analysis.
    pub fn declaration_collation(&self) -> &DeclarationCollation {
        if let Some(declaration) = &self.declaration {
            &declaration.collation
        } else {
            DeclarationCollation::omitted()
        }
    }

    pub(crate) fn validate_collation(
        &mut self,
        context: &mut impl ParseContext,
        lookup: Option<&CatalogNameLookup>,
    ) -> Result<(), AnalysisError> {
        let declaration = self.declaration.get_or_insert_default();
        declaration.collation =
            DeclarationCollation::validate(context, self.type_ref.as_ref(), lookup);
        declaration
            .collation
            .report(context, self.type_ref.as_ref())
    }

    /// Whether explicit declarations have conflicting nullability.
    pub fn has_nullability_conflict(&self) -> bool {
        self.declaration
            .as_ref()
            .is_some_and(|d| d.nullability_conflict)
    }

    pub(crate) fn reject_nullability(&mut self) {
        let declaration = self.declaration.get_or_insert_default();
        declaration.nullability_conflict = true;
    }

    pub(crate) fn reject_declaration(&mut self) {
        self.declaration.get_or_insert_default().rejected = true;
    }

    pub(crate) fn named_not_null(&self) -> Option<&ColumnNullabilityConstraint> {
        self.constraints
            .iter()
            .filter_map(ColumnConstraint::as_nullability)
            .find(|constraint| constraint.is_not_null() && constraint.name().is_some())
    }

    pub(crate) fn has_inheritable_not_null(&self) -> bool {
        self.is_not_null() == Some(true)
            && !self
                .constraints
                .iter()
                .filter_map(ColumnConstraint::as_nullability)
                .any(|constraint| constraint.no_inherit())
    }

    pub(crate) fn has_unnamed_not_null(&self) -> bool {
        self.constraints
            .iter()
            .filter_map(ColumnConstraint::as_nullability)
            .any(|constraint| constraint.is_not_null() && constraint.name().is_none())
    }

    pub(crate) fn name_unnamed_not_null(&mut self, name: &str) {
        for constraint in &mut self.constraints {
            if let ColumnConstraint::Nullability(value) = constraint
                && value.is_not_null()
                && value.name().is_none()
            {
                value.retain_declaration(Some(name), value.no_inherit());
                break;
            }
        }
    }

    pub(crate) fn has_check_name(&self, name: &str) -> bool {
        self.constraints.iter().any(|constraint| {
            constraint
                .as_check()
                .is_some_and(|check| check.name() == Some(name))
        })
    }

    pub(crate) fn declaration_can_apply(&self) -> bool {
        if self.constraints.iter().any(|constraint| {
            constraint
                .as_check()
                .is_some_and(|check| !check.can_apply())
                || constraint
                    .as_foreign_key()
                    .is_some_and(|key| !key.references_can_apply())
        }) {
            return false;
        }
        let Some(declaration) = &self.declaration else {
            return true;
        };
        // An absent type is not itself a failed declaration (SQLite permits
        // typeless columns, and query-derived columns may remain unknown).
        let type_resolved = declaration.requested_type.is_none() || self.type_ref.is_some();
        !declaration.rejected
            && !declaration.nullability_conflict
            && type_resolved
            && declaration.collation.can_apply()
    }

    pub(super) fn rename_expressions(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        for constraint in &mut self.constraints {
            constraint.rename_expression(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for constraint in &mut self.constraints {
            constraint.rename_relation(old, new);
        }
        if let Some(ty) = &mut self.type_ref {
            ty.rename_relation(old, new);
        }
    }

    /// Explicit statistics target; None uses PostgreSQL's configured default.
    pub const fn statistics_target(&self) -> Option<i32> {
        self.attributes.statistics_target
    }
    /// Explicit n_distinct estimate retained from ALTER COLUMN SET.
    pub fn distinct_estimate(&self) -> Option<f64> {
        if let Some(value) = &self.attributes.n_distinct {
            value.trim().parse().ok()
        } else {
            None
        }
    }
    /// Explicit n_distinct_inherited estimate retained from ALTER COLUMN SET.
    pub fn inherited_distinct_estimate(&self) -> Option<f64> {
        if let Some(value) = &self.attributes.n_distinct_inherited {
            value.trim().parse().ok()
        } else {
            None
        }
    }
    pub(crate) const fn apply_statistics_target(&mut self, value: Option<i32>) {
        self.attributes.statistics_target = value;
    }
    pub(crate) fn apply_distinct_option(&mut self, name: &str, value: Option<&str>) {
        match name {
            "n_distinct" => self.attributes.n_distinct = value.map(str::to_owned),
            "n_distinct_inherited" => {
                self.attributes.n_distinct_inherited = value.map(str::to_owned)
            }
            _ => unreachable!("only validated column options are applied"),
        }
    }
    pub(crate) fn drop_generation_expression(&mut self) {
        self.constraints
            .retain(|constraint| constraint.as_generated().is_none());
    }
    pub(super) fn clear_partition_nullability(&mut self) {
        self.constraints.retain(|c| c.as_nullability().is_none());
        self.set_not_null(Some(false));
    }
    pub(crate) fn exclude_required_children(&mut self) {
        for constraint in &mut self.constraints {
            if let ColumnConstraint::Nullability(value) = constraint
                && value.is_not_null()
            {
                value.exclude_children();
            }
        }
    }
    pub(crate) fn apply_attribute_nullability(&mut self, table: &TableName, value: bool) {
        if value
            && let Some(existing) =
                self.constraints
                    .iter_mut()
                    .find_map(|constraint| match constraint {
                        ColumnConstraint::Nullability(value) if value.is_not_null() => Some(value),
                        _ => None,
                    })
        {
            existing.mark_validated();
            self.set_not_null(Some(true));
            return;
        }
        self.constraints
            .retain(|constraint| constraint.as_nullability().is_none());
        if let Some(column) = &self.name {
            self.constraints.push(ColumnConstraint::nullability(
                ColumnNullabilityConstraint::new(table, column, value, None, None),
            ));
        }
        // Keep the existing query metadata accessor in sync with the constraint.
        self.set_not_null(Some(value));
    }
    pub(crate) fn has_identity(&self) -> bool {
        self.identity_constraint().is_some()
    }
    pub(crate) fn has_inline_primary_key(&self) -> bool {
        self.constraints
            .iter()
            .any(|constraint| constraint.as_primary_key().is_some())
    }
    pub(crate) fn has_generation(&self) -> bool {
        self.generated_constraint().is_some()
    }
    pub(crate) fn has_stored_generation(&self) -> bool {
        self.constraints.iter().any(|constraint| {
            constraint
                .as_generated()
                .is_some_and(GeneratedColumnConstraint::is_stored)
        })
    }
    pub(crate) fn has_virtual_generation(&self) -> bool {
        self.constraints.iter().any(|constraint| {
            constraint
                .as_generated()
                .is_some_and(GeneratedColumnConstraint::is_virtual)
        })
    }
}

impl ColumnDefinition {
    /// The last retained IDENTITY declaration in constraint order.
    pub fn identity_constraint(&self) -> Option<&IdentityColumnConstraint> {
        self.constraints
            .iter()
            .rev()
            .find_map(ColumnConstraint::as_identity)
    }

    /// The last retained generated-column declaration in constraint order.
    pub fn generated_constraint(&self) -> Option<&GeneratedColumnConstraint> {
        self.constraints
            .iter()
            .rev()
            .find_map(ColumnConstraint::as_generated)
    }

    /// The explicit collation lookup, or the first retained inline COLLATE constraint.
    pub fn explicit_collation(&self) -> Option<ColumnCollation<'_>> {
        if let Some(lookup) = self.declaration_collation().lookup() {
            return Some(ColumnCollation::declaration(lookup));
        }
        self.constraints
            .iter()
            .find_map(ColumnConstraint::as_collate)
            .map(ColumnCollation::inline)
    }
}

#[cfg(test)]
mod test_retained_declarations {
    use crate::{
        ast::{GeneratedColumnMode, IdentityColumnMode},
        names::{ColumnName, FullName},
        sem::{
            CatalogNameLookup, CollateColumnConstraint, ColumnConstraint, DeclarationCollation,
            GeneratedColumnConstraint, IdentityColumnConstraint, ScalarConstExpr, SemScalarExpr,
            create_table::column_def::{ColumnDeclaration, ColumnDefinition},
        },
        test_helpers,
    };

    #[test]
    fn selects_the_last_retained_identity_and_generation() {
        let table = test_helpers::table_name();
        let name = ColumnName::from("id");
        let mut column = ColumnDefinition::new(&Some(name.clone()), None, None, &[]);
        assert!(column.identity_constraint().is_none());
        assert!(column.generated_constraint().is_none());

        for mode in [IdentityColumnMode::Always, IdentityColumnMode::ByDefault] {
            column.push_constraint(ColumnConstraint::identity(IdentityColumnConstraint::new(
                &table, &name, mode,
            )));
        }
        let expression = SemScalarExpr::new_const(ScalarConstExpr::new_integer(2));
        column.push_constraint(ColumnConstraint::generated(GeneratedColumnConstraint::new(
            &table,
            &name,
            SemScalarExpr::new_const(ScalarConstExpr::new_integer(1)),
            None,
        )));
        assert!(column.generated_constraint().unwrap().mode().is_none());
        column.push_constraint(ColumnConstraint::generated(GeneratedColumnConstraint::new(
            &table,
            &name,
            expression.clone(),
            Some(GeneratedColumnMode::Stored),
        )));

        assert!(!column.identity_constraint().unwrap().is_always());
        let generated = column.generated_constraint().unwrap();
        assert_eq!(generated.mode(), Some(&GeneratedColumnMode::Stored));
        assert_eq!(generated.expression(), &expression);
    }

    #[test]
    fn prefers_a_retained_lookup_to_the_first_inline_collation() {
        let table = test_helpers::table_name();
        let name = ColumnName::from("label");
        let mut column = ColumnDefinition::new(&Some(name.clone()), None, None, &[]);
        assert!(column.explicit_collation().is_none());
        for collation in ["NOCASE", "BINARY"] {
            column.push_constraint(ColumnConstraint::collate(CollateColumnConstraint::new(
                &table, &name, collation,
            )));
        }
        let collation = column.explicit_collation().unwrap();
        assert_eq!(collation.inline_name(), Some("NOCASE"));
        assert!(collation.lookup().is_none());

        let requested = FullName::from_local_name("custom");
        let resolved = FullName::with_schema("public", "custom");
        let context = test_helpers::column_attributes_context("18");
        for lookup in [
            CatalogNameLookup::found(&requested, &resolved),
            CatalogNameLookup::missing(&requested),
        ] {
            column.declaration = Some(Box::new(ColumnDeclaration {
                collation: DeclarationCollation::validate(&context, None, Some(&lookup)),
                ..ColumnDeclaration::default()
            }));
            let collation = column.explicit_collation().unwrap();
            assert_eq!(collation.lookup(), Some(&lookup));
            assert!(collation.inline_name().is_none());
        }
    }
}

impl Clone for ColumnDefinition {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            type_ref: self.type_ref.clone(),
            #[expect(deprecated)]
            is_not_null: self.is_not_null,
            #[expect(deprecated)]
            default: self.default.clone(),
            constraints: self.constraints.clone(),
            attributes: self.attributes.clone(),
            declaration: self.declaration.clone(),
        }
    }
}

impl ColumnDefinition {
    pub(crate) fn replace_view_default(&mut self, view: &NamesFullName, value: &SemScalarExpr) {
        self.constraints
            .retain(|constraint| constraint.as_default().is_none());
        if let Some(name) = &self.name {
            self.constraints
                .push(ColumnConstraint::default(DefaultColumnConstraint::new(
                    &TableName::from(view.clone()),
                    name,
                    value.clone(),
                )));
        }
    }

    /// create instance
    #[must_use]
    pub fn new(
        name: &Option<ColumnName>,
        type_ref: Option<&TypeReference>,
        is_not_null: Option<bool>,
        constraints: &[ColumnConstraint],
    ) -> Self {
        Self {
            name: name.clone(),
            type_ref: type_ref.cloned(),
            #[expect(deprecated)]
            is_not_null,
            #[expect(deprecated)]
            default: Default::default(),
            constraints: constraints.to_vec(),
            attributes: ColumnAttributes::default(),
            declaration: None,
        }
    }
}

#[cfg(test)]
mod test_column_serialization {
    //! SQL-to-semantics and catalog-chain regressions; no external server is required.

    use crate::{sem::ColumnDefinition as SemColumnDefinition, test_helpers};

    #[test]
    fn legacy_column_json_shape_remains_readable() -> testresult::TestResult {
        let context = test_helpers::seed("CREATE TABLE t(a integer)", "17")?;
        let original = test_helpers::column(&context, "a");
        let json = ::serde_json::to_value(original)?;
        assert!(json.get("attributes").is_none());
        let restored: SemColumnDefinition = ::serde_json::from_value(json)?;
        assert_eq!(&restored, original);
        Ok(())
    }
}

impl ColumnDefinition {
    /// get name of column
    #[must_use]
    pub const fn name(&self) -> &Option<ColumnName> {
        &self.name
    }

    /// get [`TypeReference`]
    #[must_use]
    pub fn get_type_cloned(&self) -> Option<TypeReference> {
        self.type_ref.clone()
    }

    /// get [`TypeReference`]
    #[must_use]
    pub const fn get_type(&self) -> Option<&TypeReference> {
        self.type_ref.as_ref()
    }

    /// column nullability
    #[must_use]
    #[expect(deprecated)]
    pub const fn is_not_null(&self) -> Option<bool> {
        self.is_not_null
    }

    /// apply default expression to column
    #[expect(deprecated)]
    pub fn set_default(&mut self, scalar_expr: &SemScalarExpr) {
        self.default = Some(Box::new(scalar_expr.clone().into()));
    }

    /// apply not null constraint to column
    #[expect(deprecated)]
    pub const fn set_not_null(&mut self, not_null: Option<bool>) {
        self.is_not_null = not_null;
    }

    pub(super) fn inline_foreign_keys_mut(
        &mut self,
    ) -> impl Iterator<Item = &mut ForeignKeyColumnConstraint> {
        self.constraints
            .iter_mut()
            .filter_map(|constraint| match constraint {
                ColumnConstraint::ForeignKey(key) => Some(key),
                _ => None,
            })
    }

    pub(crate) fn apply_constraint_change(
        &mut self,
        target: &ColumnConstraint,
        action: &ConstraintAction,
    ) {
        let Some(index) = self.constraints.iter().position(|value| value == target) else {
            return;
        };
        if matches!(action, ConstraintAction::Drop(_)) {
            if matches!(
                self.constraints.remove(index),
                ColumnConstraint::Nullability(_)
            ) {
                self.set_not_null(Some(false));
            }
            return;
        }
        match (&mut self.constraints[index], action) {
            (ColumnConstraint::ForeignKey(key), ConstraintAction::Alter(Some(value))) => {
                key.set_deferrability(value);
            }
            (ColumnConstraint::ForeignKey(key), ConstraintAction::Validate) => key.mark_validated(),
            (ColumnConstraint::Nullability(value), ConstraintAction::Validate) => {
                value.mark_validated();
                self.set_not_null(Some(true));
            }
            _ => {}
        }
    }

    pub(crate) fn apply_primary_key_nullability(&mut self) {
        if self
            .constraints
            .iter()
            .any(|constraint| constraint.as_primary_key().is_some())
        {
            self.set_not_null(Some(true));
        }
    }

    pub(crate) fn retain_inline_keys(&mut self, primary: bool, unique: bool) {
        self.constraints.retain(|key| {
            (primary || key.as_primary_key().is_none()) && (unique || key.as_unique().is_none())
        });
    }

    pub(crate) fn has_unique_key(&self) -> bool {
        self.constraints.iter().any(|constraint| {
            constraint.as_primary_key().is_some() || constraint.as_unique().is_some()
        })
    }

    pub(crate) fn remove_unnamed_check(&mut self, ordinal: usize) {
        let index = self
            .constraints
            .iter()
            .enumerate()
            .filter_map(|(index, constraint)| {
                let check = constraint.as_check()?;
                if check.name().is_none() {
                    Some(index)
                } else {
                    None
                }
            })
            .nth(ordinal);
        if let Some(index) = index {
            self.constraints.remove(index);
        }
    }

    pub(crate) fn remove_named_check(&mut self, name: &str) {
        self.constraints.retain(|constraint| {
            !constraint
                .as_check()
                .is_some_and(|check| check.name() == Some(name))
        });
    }

    pub(super) fn constraint_mut(&mut self, index: usize) -> &mut ColumnConstraint {
        &mut self.constraints[index]
    }
    /// Constraints in declaration order.
    #[must_use]
    pub const fn constraints(&self) -> &[ColumnConstraint] {
        self.constraints.as_slice()
    }

    /// add column constraint
    pub fn push_constraint(&mut self, constraint: ColumnConstraint) {
        self.constraints.push(constraint)
    }

    pub(crate) fn insert_inline_check(&mut self, index: usize, check: &ColumnConstraint) {
        self.constraints.insert(index, check.clone());
    }
}

impl ColumnDefinition {
    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &NamesFullName,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        let sqlite = context.dialect() == Dialect::sqlite();
        let removed = owned
            && self
                .name()
                .as_ref()
                .is_some_and(|name| change.matches_name(context, name));
        let table_id = context.get_table_impl(owner).map(|table| table.id());
        let mut dependencies = ColumnDropDependencies {
            owner,
            owned,
            sqlite,
            table_id,
            column: self.name().as_ref(),
            unnamed: 0,
        };
        for (index, constraint) in self.constraints.iter().enumerate() {
            let anonymous = format!(
                "{}#{index}",
                dependencies.column.map_or("", ColumnName::as_str)
            );
            if removed {
                dependencies.removed_constraint(change, constraint, &anonymous);
                continue;
            }
            dependencies.expression_constraints(context, change, constraint, &anonymous)?;
            dependencies.referencing_key(context, change, constraint, &anonymous);
        }
        Ok(())
    }
}

struct ColumnDropDependencies<'a> {
    owner: &'a NamesFullName,
    owned: bool,
    sqlite: bool,
    table_id: Option<TableId>,
    column: Option<&'a ColumnName>,
    unnamed: usize,
}

impl ColumnDropDependencies<'_> {
    fn removed_constraint(
        &self,
        change: &mut ColumnDrop,
        constraint: &ColumnConstraint,
        anonymous: &str,
    ) {
        if (constraint.as_primary_key().is_some() || constraint.as_unique().is_some())
            && let (Some(id), Some(column)) = (self.table_id, self.column)
        {
            change.bound_constraint_dependency(
                self.owner.clone(),
                anonymous,
                DependencyIdentity::TableColumn(id, column.clone()),
                !self.sqlite,
            );
        }
        if !self.sqlite
            && let Some(key) = constraint.as_foreign_key()
            && let Some(id) = self.table_id
            && let Some(identity) = key.dependency_identity(id)
        {
            change.bound_constraint_dependency(self.owner.clone(), anonymous, identity, true);
        }
    }

    fn expression_constraints(
        &mut self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        constraint: &ColumnConstraint,
        anonymous: &str,
    ) -> Result<(), AnalysisError> {
        if let Some(check) = constraint.as_check() {
            if self.owned && change.expression_dependency(context, check.expr())? {
                if let Some(name) = check.name() {
                    change.dependency(
                        self.owner.clone(),
                        name,
                        DropDependencyKind::constraint(),
                        !self.sqlite,
                    );
                } else if let (Some(id), Some(column)) = (self.table_id, self.column) {
                    change.bound_constraint_dependency(
                        self.owner.clone(),
                        anonymous,
                        DependencyIdentity::InlineCheck(id, column.clone(), self.unnamed),
                        !self.sqlite,
                    );
                }
            }
            if check.name().is_none() {
                self.unnamed += 1;
            }
        }
        if let Some(generated) = constraint.as_generated()
            && self.owned
            && change.expression_dependency(context, generated.expression())?
        {
            change.dependency(
                self.owner.clone(),
                self.column.map_or("", ColumnName::as_str),
                DropDependencyKind::generated_column(),
                false,
            );
        }

        Ok(())
    }

    fn referencing_key(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        constraint: &ColumnConstraint,
        anonymous: &str,
    ) {
        if let Some(key) = constraint.as_foreign_key()
            && !self.sqlite
            && key.primary_key_table(context).as_ref() == Some(change.table())
            && key
                .primary_key_column()
                .is_some_and(|column| change.matches_name(context, column))
        {
            if let Some(id) = self.table_id
                && let Some(identity) = key.dependency_identity(id)
            {
                change.bound_constraint_dependency(
                    self.owner.clone(),
                    anonymous,
                    identity,
                    self.owned,
                );
            } else {
                change.dependency(
                    self.owner.clone(),
                    anonymous,
                    DropDependencyKind::constraint(),
                    self.owned,
                );
            }
        }
    }
}

impl ColumnDefinition {
    pub(crate) fn permits_foreign_declaration(&self) -> bool {
        let mut values = 0;
        for constraint in self.constraints() {
            match constraint {
                ColumnConstraint::PrimaryKey(_)
                | ColumnConstraint::Unique(_)
                | ColumnConstraint::ForeignKey(_)
                | ColumnConstraint::Exclusion(_) => return false,
                ColumnConstraint::Default(_)
                | ColumnConstraint::Generated(_)
                | ColumnConstraint::Identity(_) => values += 1,
                _ => {}
            }
        }
        values <= 1
    }
    pub(crate) fn merge_foreign_parent(
        &mut self,
        column: &Self,
        name: &ColumnName,
        overridden: bool,
    ) -> Option<String> {
        if self.get_type() != column.get_type()
            || self.declaration_collation() != column.declaration_collation()
            || self.has_generation() != column.has_generation()
        {
            return Some(format!("incompatible inherited column {name}"));
        }
        if column.is_not_null() == Some(true) {
            self.set_not_null(Some(true));
        }
        if !overridden && let Some(default) = column.default_expression() {
            if self
                .default_expression()
                .is_some_and(|prior| prior != default)
            {
                return Some(format!("conflicting defaults for {name}"));
            }
            if self.default_expression().is_none() {
                self.set_default(default);
            }
        }
        None
    }
    pub(super) fn merge_foreign_declaration(
        &mut self,
        mut local: Self,
        overrides: &[ColumnName],
    ) -> Option<String> {
        let name = local.name().as_ref()?;
        if self.get_type() != local.get_type()
            || self.declaration_collation() != local.declaration_collation()
        {
            return Some(format!("incompatible inherited column {name}"));
        }
        if overrides.contains(name) || local.default_expression().is_some() {
            self.replace_default(None);
        }
        if local.is_not_null() == Some(true) {
            self.set_not_null(Some(true));
        }
        if local.has_generation() {
            self.drop_generation_expression();
        }
        self.constraints.append(&mut local.constraints);
        None
    }
    pub(crate) fn foreign_copy(&self, options: Option<u32>) -> Self {
        let mask = options.unwrap_or(u32::MAX);
        let mut column = self.clone();
        column.attributes = ColumnAttributes::default();
        if options.is_none()
            && column
                .constraints()
                .iter()
                .any(|c| matches!(c,ColumnConstraint::Nullability(n) if n.no_inherit()))
        {
            column.set_not_null(Some(false));
        }
        column.constraints.retain(|c| match c {
            ColumnConstraint::Nullability(n) => options.is_some() || !n.no_inherit(),
            ColumnConstraint::Collate(_) => true,
            // CHECK constraints are merged with table-level declarations after rebinding.
            ColumnConstraint::Default(_) => mask & 8 != 0,
            ColumnConstraint::Generated(_) => mask & 16 != 0,
            _ => false,
        });
        if mask & 8 == 0 {
            column.replace_default(None);
        }
        column
    }
}
crate::sem::definition::definition_struct!(
    #[allow(deprecated)]
    ColumnDefinition {
        plain: [name, type_ref],
        nested: [declaration],
        analysis: [is_not_null, default, constraints, attributes],
    }
);
crate::sem::definition::definition_struct!(ColumnDeclaration {
    plain: [],
    nested: [requested_type, collation],
    analysis: [rejected, nullability_conflict],
});
