mod check;
mod ddl;
mod exclusion;
mod foreign;
mod partition;
mod primary;
mod table;
mod unique;

pub use self::{
    check::CheckConstraint,
    exclusion::{ExclusionConstraint, ExclusionOperator},
    foreign::ForeignKeyConstraint,
    primary::PrimaryKeyConstraint,
    unique::UniqueConstraint,
};
pub(crate) use self::{
    foreign::{InlineForeignKey, PendingForeignKey, TableForeignKey},
    partition::PartitionConstraints,
    table::{TableConstraintView, TableConstraints},
};
use crate::{
    ast::{Column as AstColumn, ColumnConstraint as AstColumnConstraint, Dialect},
    catalog_objects::Table,
    names::{ColumnName, ConstraintName, FullName, TableName},
    sem::{
        AnalysisError, ColumnCollection, ColumnConstraintTrait, ColumnDefinition, ColumnDrop,
        ColumnNullabilityConstraint, ColumnRename, CreateIndex, DropDependencyKind, ForeignKeyRef,
        ImplicitChange, IndexId, ParseContext, SemanticVisitor, SemanticVisitorMut,
        TableExpression, TableId,
    },
};
use std::collections::HashMap;

/// Analyzed table constraint.
#[derive(Debug, Clone)]
pub enum Constraint {
    /// Table CHECK expression and applicability.
    Check(CheckConstraint),
    /// Named table-level NOT NULL and its applicability.
    NotNull(ColumnNullabilityConstraint, bool),
    /// primary key constraint
    PrimaryKey(PrimaryKeyConstraint),
    /// Exclusion constraint and its supporting index.
    Exclusion(Box<ExclusionConstraint>),
    /// unique constraint
    Unique(UniqueConstraint),
    /// foreign key constraint
    Foreign(ForeignKeyConstraint),
}

impl Constraint {
    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Exclusion(value) => value.visit(visitor),
            Self::Check(value) => value.expression().visit(visitor),
            Self::Foreign(value) => value.visit_references(visitor),
            _ => Ok(()),
        }
    }

    pub(crate) fn check(value: &CheckConstraint) -> Self {
        Self::Check(value.clone())
    }

    pub(crate) fn validate_added_column_types(
        &mut self,
        context: &mut impl ParseContext,
        pending: &Table,
    ) -> Result<(), AnalysisError> {
        if let Self::Foreign(key) = self {
            key.validate_added_column_types(context, pending)?;
        }
        Ok(())
    }
    pub(crate) fn first_key(&self) -> Option<&ColumnName> {
        if let Self::PrimaryKey(key) = self {
            key.keys().next()
        } else {
            None
        }
    }
    pub(crate) fn bind_key_collations<'a>(
        &mut self,
        collations: impl Iterator<Item = Option<&'a str>>,
        context: &impl ParseContext,
    ) {
        match self {
            Self::PrimaryKey(key) => key.bind_key_collations(collations, context),
            Self::Unique(key) => key.bind_key_collations(collations, context),
            _ => {}
        }
    }

    fn supports_sqlite_foreign_key(
        &self,
        fk: &ForeignKeyRef<'_>,
        parent: &ColumnCollection,
    ) -> bool {
        match self {
            Self::PrimaryKey(key) => key.supports_sqlite_foreign_key(fk, parent),
            Self::Unique(key) => key.supports_sqlite_foreign_key(fk, parent),
            _ => false,
        }
    }

    pub(crate) fn bind_index(&mut self, table: &ColumnCollection, context: &impl ParseContext) {
        if context.dialect() == Dialect::postgres() {
            match self {
                Self::PrimaryKey(key) => key.bind_index(table, context),
                Self::Unique(key) => key.bind_index(table, context),
                _ => {}
            }
        }
    }

    pub(crate) fn catalog_indexes(
        &self,
        name: &FullName,
        id: TableId,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        if !self.is_index_backed() {
            return Ok(Vec::new());
        }
        Ok(self
            .implicit_changes(&TableName::from(name.clone()))?
            .into_iter()
            .map(|change| {
                change
                    .into_index()
                    .with_table_identity(name)
                    .with_bound_table(id)
            })
            .collect())
    }

    pub(crate) fn addition_indexes(
        &self,
        target: &TableName,
    ) -> Result<Vec<CreateIndex>, AnalysisError> {
        Ok(self
            .implicit_changes(target)?
            .into_iter()
            .map(ImplicitChange::into_index)
            .collect())
    }
    pub(crate) fn matches_temporal_key(&self, columns: &[ColumnName], primary_only: bool) -> bool {
        if (primary_only && !self.is_primary_key_constraint())
            || self.period_column().is_none()
            || self.period_column() != columns.last()
        {
            return false;
        }
        let key_columns = self.unique_key_columns();
        key_columns.len() == columns.len()
            && key_columns.iter().all(|column| columns.contains(column))
    }

    /// Inspect a table CHECK, including a rejected definition's retained expression.
    pub const fn as_check(&self) -> Option<&CheckConstraint> {
        if let Self::Check(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn retained_check_mut(&mut self) -> Option<&mut TableExpression> {
        match self {
            Self::Check(check) if check.can_apply() => Some(check.retained_expression_mut()),
            _ => None,
        }
    }

    pub(crate) fn walk_check(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        if let Self::Check(value) = self {
            value.walk(visitor)?;
        }
        Ok(())
    }
}

impl Constraint {
    pub(crate) const fn declaration_validation_passed(&self) -> bool {
        if let Self::Check(value) = self {
            value.can_apply()
        } else if let Self::Foreign(value) = self {
            value.reference_validation_passed()
        } else {
            match self {
                Self::NotNull(_, applicable) => *applicable,
                Self::PrimaryKey(key) => key.can_apply(),
                Self::Exclusion(value) => value.valid(),
                Self::Unique(key) => key.can_apply(),
                _ => true,
            }
        }
    }

    pub(crate) const fn restrict_reference_application(&mut self, valid: bool) {
        if let Self::Foreign(value) = self {
            value.restrict_reference_application(valid);
        }
    }

    pub(crate) fn set_foreign_key_delete_columns(&mut self, columns: &[ColumnName]) {
        if let Self::Foreign(value) = self {
            value.set_delete_columns(columns);
        }
    }

    pub(crate) fn rename_column(
        &mut self,
        rename: &ColumnRename,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Check(value) => value.rename_column(rename)?,
            Self::NotNull(value, _) => value.rename_column(rename, owned),
            Self::PrimaryKey(value) => value.rename_column(rename, owned),
            Self::Exclusion(value) => value.rename_column(rename)?,
            Self::Unique(value) => value.rename_column(rename, owned),
            Self::Foreign(value) => value.rename_column(rename, owned),
        }
        Ok(())
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        match self {
            Self::NotNull(value, _) => value.rename_relation(old, new),
            Self::Exclusion(_)
            | Self::PrimaryKey(_)
            | Self::Unique(_)
            | Self::Foreign(_)
            | Self::Check(_) => (),
        }
    }

    pub(crate) fn unique_key_columns(&self) -> Vec<ColumnName> {
        match self {
            Self::PrimaryKey(key) => key.keys().cloned().collect(),
            Self::Unique(key) => key.key_columns(),
            Self::Exclusion(_) | Self::Foreign(_) | Self::Check(_) | Self::NotNull(..) => {
                Vec::new()
            }
        }
    }

    pub(crate) const fn mark_inline_key(&mut self) {
        match self {
            Self::PrimaryKey(key) => key.mark_inline(),
            Self::Unique(key) => key.mark_inline(),
            _ => {}
        }
    }

    pub(crate) const fn is_inline_key(&self) -> bool {
        match self {
            Self::PrimaryKey(key) => key.is_inline(),
            Self::Unique(key) => key.is_inline(),
            _ => false,
        }
    }

    pub(crate) const fn is_index_backed(&self) -> bool {
        matches!(
            self,
            Self::PrimaryKey(_) | Self::Unique(_) | Self::Exclusion(_)
        )
    }

    pub(crate) fn key_identity(&self) -> Option<String> {
        match self {
            Self::PrimaryKey(key) => Some(key.catalog_identity()),
            Self::Exclusion(value) => Some(value.identity()),
            Self::Unique(key) => Some(key.catalog_identity()),
            _ => None,
        }
    }

    pub(crate) fn retain_key_tablespace(&mut self, name: Option<&str>) {
        match self {
            Self::PrimaryKey(key) => key.retain_tablespace(name),
            Self::Unique(key) => key.retain_tablespace(name),
            _ => {}
        }
    }

    pub(crate) const fn retain_key_deferrability(&mut self, deferrable: bool) {
        match self {
            Self::PrimaryKey(key) => key.retain_deferrability(deferrable),
            Self::Unique(key) => key.retain_deferrability(deferrable),
            _ => {}
        }
    }

    pub(crate) const fn mark_temporal_key(&mut self, valid: bool) {
        match self {
            Self::PrimaryKey(key) => key.mark_temporal(valid),
            Self::Unique(key) => key.mark_temporal(valid),
            _ => {}
        }
    }

    /// The final column of a WITHOUT OVERLAPS key.
    pub fn period_column(&self) -> Option<&ColumnName> {
        match self {
            Self::PrimaryKey(key) => key.period_column(),
            Self::Unique(key) => key.period_column(),
            _ => None,
        }
    }

    pub(crate) fn matches_unique_columns(&self, columns: &[ColumnName]) -> bool {
        if self.period_column().is_some() {
            return false;
        }
        match self {
            Self::PrimaryKey(key) => {
                key.keys().count() == columns.len() && key.keys().all(|name| columns.contains(name))
            }
            Self::Unique(key) => key.matches_columns(columns),
            Self::Exclusion(_) | Self::Foreign(_) | Self::Check(_) | Self::NotNull(..) => false,
        }
    }

    pub(crate) fn primary_key(value: &PrimaryKeyConstraint) -> Self {
        Self::PrimaryKey(value.clone())
    }
    pub(crate) fn unique(value: &UniqueConstraint) -> Self {
        Self::Unique(value.clone())
    }
    pub(crate) fn foreign(value: &ForeignKeyConstraint) -> Self {
        Self::Foreign(value.clone())
    }
    /// Inspect the analyzed foreign-key constraint, including its target binding.
    pub const fn as_foreign_key(&self) -> Option<&ForeignKeyConstraint> {
        if let Self::Foreign(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

impl Constraint {
    pub(crate) fn rename_unindexed(&mut self, name: &ConstraintName) -> Result<(), AnalysisError> {
        match self {
            Self::Check(c) => c.rename_constraint(name),
            Self::Foreign(k) => k.rename_constraint(name),
            Self::NotNull(n, _) => n.rename_constraint(name),
            _ => return AnalysisError::raise_unexpected_input("index-backed constraint rename"),
        }
        Ok(())
    }

    pub(crate) fn bind_partition_index(
        &mut self,
        name: &str,
        id: IndexId,
        parent: IndexId,
    ) -> bool {
        if !self.set_partition_index_attachment(id, Some(parent)) {
            return false;
        }
        self.rename_index_backed_constraint(name)
    }

    pub(crate) const fn set_partition_index_attachment(
        &mut self,
        id: IndexId,
        parent: Option<IndexId>,
    ) -> bool {
        match self {
            Self::PrimaryKey(key) => key.bind_partition_index(id, parent),
            Self::Unique(key) => key.bind_partition_index(id, parent),
            _ => return false,
        }
        true
    }

    pub(crate) fn rename_index_backed_constraint(&mut self, name: &str) -> bool {
        match self {
            Self::PrimaryKey(key) => key.rename(name),
            Self::Exclusion(value) => value.rename(name),
            Self::Unique(key) => key.rename(name),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod test_rename_index_backed_constraint {
    use crate::{
        names::{ColumnName, FullName, TableName},
        sem::constraint::{Constraint, PrimaryKeyConstraint, UniqueConstraint},
    };

    #[rstest::rstest]
    #[case::primary_key(true)]
    #[case::unique(false)]
    fn preserves_kind_and_renames_the_backing_index(
        #[case] primary: bool,
    ) -> testresult::TestResult {
        let table = TableName::from(FullName::with_schema("public", "items"));
        let keys = [ColumnName::from("id")];
        let mut constraint = if primary {
            Constraint::PrimaryKey(PrimaryKeyConstraint::new("old", &keys))
        } else {
            Constraint::Unique(UniqueConstraint::new("old", &keys))
        };

        assert!(constraint.rename_index_backed_constraint("new"));
        assert_eq!(constraint.name(), "new");
        assert_eq!(constraint.is_primary_key_constraint(), primary);
        let indexes = constraint.addition_indexes(&table)?;
        let [index] = indexes.as_slice() else {
            panic!("expected one backing index");
        };
        assert_eq!(index.name(), &FullName::with_schema("public", "new"));
        assert_eq!(
            index.key_column_names().collect::<Vec<_>>(),
            keys.iter().collect::<Vec<_>>()
        );
        Ok(())
    }
}

impl Constraint {
    /// get constraint name
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Check(check) => check.name(),
            Self::NotNull(value, _) => value.name().unwrap_or_default(),
            Self::PrimaryKey(pk) => pk.name(),
            Self::Exclusion(value) => value.name(),
            Self::Unique(u) => u.name(),
            Self::Foreign(f) => f.name(),
        }
    }

    /// get constraint derive index definition
    pub fn implicit_changes(
        &self,
        table: &TableName,
    ) -> Result<Vec<ImplicitChange>, AnalysisError> {
        match self {
            Self::Check(_) | Self::NotNull(..) => Ok(Vec::new()),
            Self::PrimaryKey(pk) => pk.implicit_changes(table),
            Self::Exclusion(value) => Ok(vec![ImplicitChange::from(value.backing_index(table))]),
            Self::Unique(u) => u.implicit_changes(table),
            Self::Foreign(f) => f.implicit_changes(),
        }
    }

    /// return true if constraint is primary key
    #[must_use]
    pub const fn is_primary_key_constraint(&self) -> bool {
        matches!(self, Self::PrimaryKey(_))
    }

    /// get primary key reference
    #[must_use]
    pub const fn as_primary_key_constraint(&self) -> Option<&PrimaryKeyConstraint> {
        match self {
            Self::PrimaryKey(p) => Some(p),
            _ => None,
        }
    }
}

// The shared namespace for explicitly named relation constraints.

#[derive(Default)]
pub(crate) struct ConstraintNames {
    occurrences: HashMap<ConstraintName, ConstraintOccurrence>,
    first_duplicate: Option<ConstraintName>,
}

struct ConstraintOccurrence {
    count: usize,
    first_position: Option<usize>,
}

impl ConstraintNames {
    /// Reserve a catalog name. Unnamed constraints never conflict.
    pub(crate) fn reserve(&mut self, name: &str) -> bool {
        self.record_duplicate(name, None).is_none()
    }

    /// Reserve a catalog name and return its original position on a collision.
    ///
    /// The first reservation of this name must also use this method.
    pub(crate) fn reserve_at(&mut self, name: &str, position: usize) -> Option<usize> {
        let duplicate = self.record_duplicate(name, Some(position))?;
        Some(
            duplicate
                .first_position
                .expect("bug found! positional reservation requires an original position"),
        )
    }

    fn record_duplicate(
        &mut self,
        name: &str,
        position: Option<usize>,
    ) -> Option<&ConstraintOccurrence> {
        if name.is_empty() {
            return None;
        }
        let occurrence = self
            .occurrences
            .entry(name.into())
            .or_insert(ConstraintOccurrence {
                count: 0,
                first_position: position,
            });
        occurrence.count += 1;
        if occurrence.count == 1 {
            return None;
        }
        if self.first_duplicate.is_none() {
            self.first_duplicate = Some(name.into());
        }
        Some(occurrence)
    }

    pub(crate) fn is_duplicate(&self, name: &str) -> bool {
        self.occurrences
            .get(name)
            .is_some_and(|entry| entry.count > 1)
    }

    pub(crate) fn first_duplicate(&self) -> Option<&str> {
        self.first_duplicate.as_deref()
    }
}

#[cfg(test)]
mod test_constraint_names {
    use crate::sem::ConstraintNames;

    #[test]
    #[should_panic(expected = "positional reservation requires an original position")]
    fn positional_reservation_detects_an_existing_name_without_a_position() {
        let mut names = ConstraintNames::default();
        assert!(names.reserve("check_name"));
        names.reserve_at("check_name", 1);
    }
}

// Analysis owned by the semantic definitions in this module.

impl ConstraintNames {
    pub(crate) fn ast_constraint_has_catalog_name(
        ast: &AstColumnConstraint,
        context: &impl ParseContext,
    ) -> bool {
        match ast {
            AstColumnConstraint::PrimaryKey(..)
            | AstColumnConstraint::Unique(_)
            | AstColumnConstraint::Check(_)
            | AstColumnConstraint::ForeignKey(_)
            | AstColumnConstraint::Exclusion => true,
            AstColumnConstraint::Nullability(true, ..) => Self::supports_named_not_null(context),
            _ => false,
        }
    }

    pub(crate) fn supports_named_not_null(context: &impl ParseContext) -> bool {
        context
            .postgres_version()
            .is_some_and(|version| version.major() >= 18)
    }
}

impl ConstraintNames {
    pub(crate) fn reserve_ast_column(
        ast: &AstColumn,
        context: &impl ParseContext,
        names: &mut Self,
    ) {
        for definition in ast.constraints() {
            if !definition.is_check()
                && Self::ast_constraint_has_catalog_name(definition.constraint(), context)
            {
                names.reserve(definition.name().as_deref().unwrap_or_default());
            }
        }
    }
}

impl Constraint {
    pub(crate) fn collect_drop_dependencies(
        &self,
        context: &impl ParseContext,
        change: &mut ColumnDrop,
        owner: &FullName,
        identity: &str,
        owned: bool,
    ) -> Result<(), AnalysisError> {
        let sqlite = context.dialect() == Dialect::sqlite();
        let affected = match self {
            Self::Check(check) => {
                owned && change.expression_dependency(context, check.expression())?
            }
            Self::NotNull(value, _) => owned && change.matches_name(context, value.column_name()),
            Self::PrimaryKey(key) => {
                owned && key.keys().any(|name| change.matches_name(context, name))
            }
            Self::Exclusion(value) => {
                owned && value.declared_index().depends_on_column(context, change)?
            }
            Self::Unique(key) => {
                owned
                    && key
                        .key_columns()
                        .iter()
                        .any(|name| change.matches_name(context, name))
            }
            Self::Foreign(key) => {
                (owned
                    && key
                        .source_columns()
                        .iter()
                        .any(|name| change.matches_name(context, name)))
                    || (!sqlite
                        && key.target_table(context).as_ref() == Some(change.table())
                        && key.target_columns().is_some_and(|columns| {
                            columns
                                .iter()
                                .any(|name| change.matches_name(context, name))
                        }))
            }
        };
        if affected {
            change.dependency(
                owner.clone(),
                identity,
                DropDependencyKind::constraint(),
                owned && !sqlite,
            );
        }
        Ok(())
    }
}

impl Constraint {
    pub(crate) fn record_declaration(
        constraints: &mut HashMap<ConstraintName, Self>,
        constraint: &Self,
    ) -> Result<(), AnalysisError> {
        let key = if let Some(identity) = constraint.key_identity() {
            identity
        } else if constraint.name().is_empty() {
            // An internal map slot identifies an unnamed declaration; it is never
            // exposed as a fabricated SQL constraint/index name.
            let mut slot = constraints.len();
            loop {
                let candidate = format!("<unnamed:{slot}>");
                if !constraints.contains_key(candidate.as_str()) {
                    break candidate;
                }
                slot += 1;
            }
        } else {
            constraint.name().to_owned()
        };
        let key = if constraints.contains_key(key.as_str())
            && constraint
                .as_check()
                .is_some_and(|check| !check.can_apply())
        {
            format!("<rejected-check:{}>", constraints.len())
        } else {
            key
        };
        if constraints.contains_key(key.as_str()) {
            return Err(AnalysisError::unexpected_input_error(
                "duplicate constraint name",
            ));
        }
        constraints.insert(key.into(), constraint.clone());
        Ok(())
    }
}

impl ConstraintNames {
    pub(crate) fn available_column_constraint_name(
        context: &impl ParseContext,
        identity: &FullName,
        column: &ColumnName,
        base: &str,
        occupied: impl Fn(&str) -> bool,
    ) -> String {
        let table_name = identity.local_name();
        let column_name = column.as_str();
        for pass in 0.. {
            let label = if pass == 0 {
                base.to_owned()
            } else {
                format!("{base}{pass}")
            };
            let mut table_len = table_name.len();
            let mut column_len = column_name.len();
            let available = 63 - label.len() - 2;
            while table_len + column_len > available {
                if table_len > column_len {
                    table_len -= 1;
                } else {
                    column_len -= 1;
                }
            }
            let table = &table_name[..table_name.floor_char_boundary(table_len)];
            let column = &column_name[..column_name.floor_char_boundary(column_len)];
            let candidate = format!("{table}_{column}_{label}");
            if !occupied(&candidate)
                && !context.constraint_name_exists_in_namespace(identity, &candidate)
            {
                return candidate;
            }
        }
        unreachable!()
    }
}

impl ConstraintNames {
    pub(crate) fn retain_primary_key_not_null_names(
        context: &impl ParseContext,
        identity: &FullName,
        table: &TableName,
        columns: &mut ColumnCollection,
        constraints: &mut HashMap<ConstraintName, Constraint>,
        keys: &[ColumnName],
    ) -> Result<(), AnalysisError> {
        for column in keys {
            if Self::named_not_null(columns, constraints, column).is_some() {
                continue;
            }
            let name = Self::available_column_constraint_name(
                context,
                identity,
                column,
                "not_null",
                |name| Self::has_stored_name(columns, constraints, name),
            );
            let mut value = ColumnNullabilityConstraint::new(table, column, true, None, None);
            value.retain_declaration(Some(&name), false);
            let constraint = Constraint::NotNull(value, true);
            columns.apply_not_null_constraint(&constraint);
            Constraint::record_declaration(constraints, &constraint)?;
        }
        Ok(())
    }

    pub(crate) fn name_explicit_not_null_constraints(
        context: &impl ParseContext,
        identity: &FullName,
        columns: &mut ColumnCollection,
        constraints: &mut HashMap<ConstraintName, Constraint>,
    ) -> bool {
        if !Self::supports_named_not_null(context) {
            return false;
        }
        let unnamed_table_constraints: HashMap<_, _> = constraints
            .iter()
            .filter_map(|(key, constraint)| match constraint {
                Constraint::NotNull(value, true) if value.name().is_none() => {
                    Some((value.column_name().clone(), key.clone()))
                }
                _ => None,
            })
            .collect();
        let mut inline_changed = false;
        for column in columns.names() {
            let unnamed_inline = columns
                .get_column_def(&column)
                .is_some_and(ColumnDefinition::has_unnamed_not_null);
            let unnamed_table_key = unnamed_table_constraints.get(&column);
            if (!unnamed_inline && unnamed_table_key.is_none())
                || Self::named_not_null(columns, constraints, &column).is_some()
            {
                continue;
            }
            if unnamed_inline {
                let name = Self::available_column_constraint_name(
                    context,
                    identity,
                    &column,
                    "not_null",
                    |name| Self::has_stored_name(columns, constraints, name),
                );
                if let Some(definition) = columns.get_column_mut(&column) {
                    inline_changed = true;
                    definition.name_unnamed_not_null(&name);
                }
            } else if let Some(key) = unnamed_table_key {
                let name = Self::available_column_constraint_name(
                    context,
                    identity,
                    &column,
                    "not_null",
                    |name| Self::has_stored_name(columns, constraints, name),
                );
                if let Some(Constraint::NotNull(mut value, applicable)) = constraints.remove(key) {
                    value.retain_declaration(Some(&name), value.no_inherit());
                    constraints.insert(name.into(), Constraint::NotNull(value, applicable));
                }
            }
        }
        inline_changed
    }

    pub(crate) fn named_not_null<'a>(
        columns: &'a ColumnCollection,
        constraints: &'a HashMap<ConstraintName, Constraint>,
        column: &ColumnName,
    ) -> Option<&'a ColumnNullabilityConstraint> {
        if let Some(definition) = columns.get_column_def(column)
            && let Some(constraint) = definition.named_not_null()
        {
            return Some(constraint);
        }
        constraints
            .values()
            .find_map(|constraint| match constraint {
                Constraint::NotNull(value, true)
                    if value.column_name() == column && value.name().is_some() =>
                {
                    Some(value)
                }
                _ => None,
            })
    }

    pub(crate) fn has_stored_name(
        columns: &ColumnCollection,
        constraints: &HashMap<ConstraintName, Constraint>,
        name: &str,
    ) -> bool {
        constraints
            .get(name)
            .is_some_and(|constraint| constraint.name() == name)
            || columns
                .columns()
                .flat_map(ColumnDefinition::constraints)
                .any(|constraint| constraint.catalog_constraint_name() == Some(name))
    }
}
