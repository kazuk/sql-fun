//! Creation-time foreign-key bindings, independent of subsequent search paths.

use crate::{
    ast::Dialect,
    catalog_objects::Index,
    context::ParseContext,
    names::{ColumnName, FullName as NamesFullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CreateIndex, ForeignKeyColumnConstraint,
        ForeignKeyConstraint, IndexId, TableDeclaration, TableId, TypeReference,
        alter_table::IndexAdoptions, search_path::expand_relation_search_path,
    },
};

pub(crate) enum ForeignKeyRef<'a> {
    Table(&'a ForeignKeyConstraint),
    Inline(&'a ForeignKeyColumnConstraint),
}

impl<'a> ForeignKeyRef<'a> {
    pub(crate) fn arity(&self) -> usize {
        match self {
            Self::Table(key) => key.source_columns().len(),
            Self::Inline(_) => 1,
        }
    }

    pub(crate) fn target_columns(&self) -> Option<&'a [ColumnName]> {
        match self {
            Self::Table(key) => key.target_columns(),
            Self::Inline(key) => key.primary_key_column().map(std::slice::from_ref),
        }
    }
}

#[derive(Debug, Clone, Default, Eq, Hash, PartialEq)]
pub(crate) enum SupportingIndex {
    #[default]
    Unresolved,
    // SQLite tracks the parent table without PostgreSQL index selection.
    TableOnly,
    UnmodeledTemporalKey,
    Rejected,
    Bound(Box<NamesFullName>, IndexId),
    Ambiguous(Box<NamesFullName>, IndexId),
}

impl SupportingIndex {
    pub(crate) fn rename(&mut self, old: &NamesFullName, new: &NamesFullName) {
        if let Self::Bound(index, _) | Self::Ambiguous(index, _) = self
            && index.as_ref() == old
        {
            **index = new.clone();
        }
    }

    pub(crate) const fn id(&self) -> Option<IndexId> {
        match self {
            Self::Bound(_, id) | Self::Ambiguous(_, id) => Some(*id),
            _ => None,
        }
    }

    pub(crate) fn selected(&self) -> Option<&NamesFullName> {
        match self {
            Self::Bound(index, _) | Self::Ambiguous(index, _) => {
                if index.name().as_str().starts_with('\0') {
                    None
                } else {
                    Some(index.as_ref())
                }
            }
            Self::Unresolved | Self::TableOnly | Self::UnmodeledTemporalKey | Self::Rejected => {
                None
            }
        }
    }

    pub(crate) const fn can_apply(&self) -> bool {
        !matches!(self, Self::Rejected | Self::Unresolved)
    }
}

#[cfg(test)]
mod test_rename_supporting_index {
    use crate::{
        names::FullName,
        sem::{IndexId, foreign_key_target::SupportingIndex},
    };

    #[rstest::rstest]
    #[case::bound(SupportingIndex::Bound)]
    #[case::ambiguous(SupportingIndex::Ambiguous)]
    fn preserves_the_state_of_matching_and_nonmatching_bindings(
        #[case] state: fn(Box<FullName>, IndexId) -> SupportingIndex,
    ) {
        let id = IndexId::next();
        let state = |name| state(name, id);
        let old = FullName::with_schema("public", "key");
        let new = FullName::with_schema("public", "renamed");
        let other = FullName::with_schema("other", "key");
        let mut reference = state(Box::new(other.clone()));
        reference.rename(&old, &new);
        assert_eq!(reference, state(Box::new(other)));

        let mut reference = state(Box::new(old.clone()));
        reference.rename(&old, &new);
        assert_eq!(reference, state(Box::new(new)));
    }
}

pub(crate) struct ForeignKeyIndexScope<'a> {
    table: &'a NamesFullName,
    table_id: Option<TableId>,
    primary_key: Option<&'a str>,
    indexes: &'a [CreateIndex],
    adoptions: Option<&'a IndexAdoptions>,
}

impl<'a> ForeignKeyIndexScope<'a> {
    pub(crate) const fn new(
        table: &'a NamesFullName,
        table_id: Option<TableId>,
        primary_key: Option<&'a str>,
        indexes: &'a [CreateIndex],
    ) -> Self {
        Self {
            table,
            table_id,
            primary_key,
            indexes,
            adoptions: None,
        }
    }

    pub(crate) const fn with_adoptions(mut self, adoptions: &'a IndexAdoptions) -> Self {
        self.adoptions = Some(adoptions);
        self
    }

    fn replaces_index(&self, index: &Index) -> bool {
        CreateIndex::contains_name(self.indexes, index.name())
            || self
                .adoptions
                .is_some_and(|adoptions| adoptions.contains_source(index.id()))
    }
}

/// Completed relation lookup for a foreign-key declaration.
#[derive(Debug, Clone, Default, Eq, Hash, PartialEq)]
pub(crate) enum ForeignKeyTarget {
    #[default]
    Unresolved,
    PendingSqlite(Box<NamesFullName>),
    Bound(TableId),
}

impl ForeignKeyTarget {
    pub(crate) fn new(id: Option<TableId>) -> Self {
        id.map_or(Self::Unresolved, Self::Bound)
    }

    pub(crate) const fn id(&self) -> Option<TableId> {
        match self {
            Self::Bound(id) => Some(*id),
            Self::Unresolved | Self::PendingSqlite(_) => None,
        }
    }

    pub(crate) fn pending_sqlite_name(&self) -> Option<&NamesFullName> {
        match self {
            Self::PendingSqlite(name) => Some(name),
            _ => None,
        }
    }

    pub(crate) fn bind_pending_sqlite(&mut self, name: &NamesFullName, id: TableId) -> bool {
        if self.pending_sqlite_name() != Some(name) {
            return false;
        }
        *self = Self::Bound(id);
        true
    }

    fn sqlite_lookup(
        owner: &NamesFullName,
        requested: &TableName,
    ) -> Result<NamesFullName, AnalysisError> {
        let Some(schema) = owner.schema() else {
            AnalysisError::raise_unexpected_none("SQLite creation schema")?;
            AnalysisError::never();
        };
        Ok(requested.full_name().replace_schema(schema))
    }

    fn from_sqlite_lookup(id: Option<TableId>, lookup: &NamesFullName) -> Self {
        id.map_or_else(
            || Self::PendingSqlite(Box::new(lookup.sqlite_identity())),
            Self::Bound,
        )
    }

    pub(crate) fn relation(&self, context: &impl ParseContext) -> Option<TableName> {
        Some(TableName::from(
            context.get_table_by_id(self.id()?)?.0.clone(),
        ))
    }

    fn resolve(context: &impl ParseContext, requested: &TableName) -> Self {
        let Some(name) = context.resolve_table_name(requested) else {
            return Self::default();
        };
        Self::new(
            context
                .get_table_impl(name.full_name())
                .map(|table| table.id()),
        )
    }

    pub(crate) fn resolve_relation(
        context: &mut impl ParseContext,
        requested: &TableName,
    ) -> Result<Self, AnalysisError> {
        let target = Self::resolve(context, requested);
        if target.id().is_none() {
            context.report_analysis_problem(AnalysisProblem::relation_not_found(requested))?;
        }
        Ok(target)
    }

    pub(crate) fn resolve_declared_reference(
        context: &mut impl ParseContext,
        requested: &TableName,
        explicit: Option<&[ColumnName]>,
        pending: &impl TableDeclaration,
        inline: bool,
    ) -> Result<(Self, Option<Vec<ColumnName>>, bool), AnalysisError> {
        let identity = context.creation_name(pending.name().full_name(), pending.temporary())?;
        let lookup = if context.dialect() == Dialect::sqlite() {
            Self::sqlite_lookup(&identity, requested)?
        } else {
            requested.full_name().clone()
        };
        let id = expand_relation_search_path(context, &lookup, |key| {
            let matches = if context.dialect() == Dialect::sqlite() {
                key.sqlite_eq(&identity)
            } else {
                key == &identity
            };
            if matches {
                Some(pending.id())
            } else {
                Self::resolve(context, &TableName::from(key.clone())).id()
            }
        });
        let target = if context.dialect() == Dialect::sqlite() {
            Self::from_sqlite_lookup(id, &lookup)
        } else {
            Self::new(id)
        };
        if target.id().is_none() && context.dialect() == Dialect::postgres() {
            let problem = if inline {
                AnalysisProblem::table_not_found(requested)
            } else {
                AnalysisProblem::relation_not_found(requested)
            };
            context.report_analysis_problem(problem)?;
        }
        let (columns, valid) = if target.id() == Some(pending.id()) {
            let (columns, valid) =
                pending.resolve_reference_columns(context, requested, explicit)?;
            (Some(columns), valid)
        } else {
            target.referenced_columns(context, requested, explicit)?
        };
        Ok((target, columns, valid))
    }

    pub(crate) fn resolve_column(
        context: &mut impl ParseContext,
        owner: &TableName,
        requested: &TableName,
        column: &ColumnName,
    ) -> Result<(Self, Option<TypeReference>), AnalysisError> {
        let target = if context.dialect() == Dialect::sqlite() {
            let owner = context.creation_name(owner.full_name(), false)?;
            let lookup = Self::sqlite_lookup(&owner, requested)?;
            let id = Self::resolve(context, &TableName::from(lookup.clone())).id();
            Self::from_sqlite_lookup(id, &lookup)
        } else {
            Self::resolve(context, requested)
        };
        let Some(id) = target.id() else {
            if context.dialect() != Dialect::sqlite() {
                context.report_analysis_problem(AnalysisProblem::table_not_found(requested))?;
            }
            return Ok((target, None));
        };
        let definition = context.get_table_by_id(id).map(|(_, table)| table);
        let column_type = if let Some(table) = definition
            && let Some(column) = table.get_column_def(column)
        {
            column.get_type_cloned()
        } else {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                requested, column,
            ))?;
            None
        };
        Ok((target, column_type))
    }

    pub(crate) fn referenced_columns(
        &self,
        context: &mut impl ParseContext,
        requested: &TableName,
        explicit: Option<&[ColumnName]>,
    ) -> Result<(Option<Vec<ColumnName>>, bool), AnalysisError> {
        if let Some(id) = self.id()
            && let Some((_, definition)) = context.get_table_by_id(id)
        {
            let definition = definition.clone();
            let (columns, valid) = TableDeclaration::resolve_reference_columns(
                &definition,
                context,
                requested,
                explicit,
            )?;
            Ok((Some(columns), valid))
        } else {
            Ok((
                explicit.map(<[ColumnName]>::to_vec),
                context.dialect() == Dialect::sqlite(),
            ))
        }
    }

    pub(crate) fn select_supporting_index(
        &self,
        context: &mut impl ParseContext,
        columns: &[ColumnName],
        omitted: bool,
        scope: &ForeignKeyIndexScope<'_>,
    ) -> Result<SupportingIndex, AnalysisError> {
        let Some(id) = self.id() else {
            return Ok(SupportingIndex::Rejected);
        };
        let local = scope.table_id == Some(id);
        let bound = if local {
            Some((scope.table, scope.primary_key))
        } else {
            context
                .get_table_by_id(id)
                .map(|(name, table)| (name, table.retained_primary_key_identity()))
        };
        let Some((name, primary_key)) = bound else {
            return Ok(SupportingIndex::Rejected);
        };
        let table = TableName::from(name.clone());
        let primary = if omitted {
            let Some(name) = primary_key else {
                context.report_analysis_problem(AnalysisProblem::foreign_key_target_not_unique(
                    &table,
                ))?;
                return Ok(SupportingIndex::Rejected);
            };
            Some(name)
        } else {
            None
        };
        let existing = context.indexes_for_table_id(id);
        let candidates = existing
            .into_iter()
            .filter(|index| !local || !scope.replaces_index(index))
            .filter_map(|index| index.foreign_key_candidate(columns, primary))
            .chain(
                scope
                    .adoptions
                    .filter(|_| local)
                    .into_iter()
                    .flat_map(|adoptions| {
                        adoptions.foreign_key_candidates(context, columns, primary)
                    }),
            )
            .chain(
                scope
                    .indexes
                    .iter()
                    .filter(|_| local)
                    .filter_map(|index| index.foreign_key_candidate(columns, primary)),
            );
        let mut non_immediate = false;
        let mut eligible = candidates.filter(|index| {
            non_immediate |= !index.is_immediate();
            index.is_immediate()
        });
        let first = eligible.next();
        let second = eligible.next();
        let selected = first
            .into_iter()
            .chain(second)
            .chain(eligible)
            .min_by_key(|index| index.id());
        let Some(selected) = selected else {
            if non_immediate {
                context.report_analysis_problem(
                    AnalysisProblem::foreign_key_target_not_immediate(&table),
                )?;
                return Ok(SupportingIndex::Rejected);
            }
            context
                .report_analysis_problem(AnalysisProblem::foreign_key_target_not_unique(&table))?;
            return Ok(SupportingIndex::Rejected);
        };
        let name = Box::new(selected.name().clone());
        let selected_id = selected.id();
        if !omitted && second.is_some() {
            context.report_analysis_problem(
                AnalysisProblem::foreign_key_supporting_index_ambiguous(&table),
            )?;
            Ok(SupportingIndex::Ambiguous(name, selected_id))
        } else {
            Ok(SupportingIndex::Bound(name, selected_id))
        }
    }
}

#[cfg(test)]
mod test_foreign_key_bindings {
    use crate::{
        AstAndContextPair,
        ast::StatementNode,
        context::{
            AlterTableApplicationError, ParseContext, SchemaFileContext, TableInfoRead,
            TableInfoWrite,
        },
        names::{ColumnName, FullName},
        sem::{AlterObjSubCommand, AnalysisProblem, Constraint, CreateTable, SemAst},
        test_helpers,
        test_helpers::{apply_ownership_sql, ownership_statement, source_span},
    };

    #[rstest::rstest]
    fn search_path_changes_do_not_rebind_existing_foreign_keys(
        #[values(
            test_helpers::Declaration::inline(),
            test_helpers::Declaration::create(),
            test_helpers::Declaration::alter()
        )]
        declaration: test_helpers::Declaration,
    ) {
        let mut context = declaration.bind(test_helpers::parents(), "child", "parent(id)");
        assert!(context.problems().is_empty());
        assert_eq!(
            declaration.target(&context, "child"),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        test_helpers::reversed_path(&mut context);
        let context = declaration.bind(context, "later", "parent(id)");
        assert_eq!(
            declaration.target(&context, "later"),
            Some(test_helpers::foreign_keys_name("b", "parent"))
        );
        let parent = context.freeze();
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_child(&parent),
            "ALTER TABLE b.parent RENAME TO other",
        );
        assert_eq!(
            declaration.target(&context, "child"),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert_eq!(
            declaration.target(&context, "later"),
            Some(test_helpers::foreign_keys_name("b", "other"))
        );
        let context =
            test_helpers::foreign_keys_apply(context, "ALTER TABLE a.parent RENAME TO renamed");
        assert_eq!(
            declaration.target(&context, "child"),
            Some(test_helpers::foreign_keys_name("a", "renamed"))
        );
        assert_eq!(
            declaration.target(&test_helpers::foreign_keys_child(&parent), "child"),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert_eq!(
            declaration.target(&test_helpers::foreign_keys_child(&parent), "later"),
            Some(test_helpers::foreign_keys_name("b", "parent"))
        );
        assert!(context.problems().is_empty());
        let context = test_helpers::foreign_keys_apply(context, "SELECT id FROM a.child");
        assert!(context.problems().is_empty());
    }

    #[rstest::rstest]
    #[case::qualified("a.parent(id)", "a", "parent")]
    #[case::quoted(r#"a."Parent"(id)"#, "a", "Parent")]
    fn explicit_and_quoted_targets_remain_exact(
        #[case] reference: &str,
        #[case] schema: &str,
        #[case] local: &str,
        #[values(
            test_helpers::Declaration::inline(),
            test_helpers::Declaration::create(),
            test_helpers::Declaration::alter()
        )]
        declaration: test_helpers::Declaration,
    ) {
        let mut context = test_helpers::foreign_keys_apply(
            test_helpers::parents(),
            r#"CREATE TABLE a."Parent"(id integer PRIMARY KEY)"#,
        );
        test_helpers::reversed_path(&mut context);
        let context = declaration.bind(context, "child", reference);
        assert!(context.problems().is_empty());
        assert_eq!(
            declaration.target(&context, "child"),
            Some(test_helpers::foreign_keys_name(schema, local))
        );
    }

    #[rstest::rstest]
    fn binding_uses_the_catalog_key_not_the_stored_declaration(
        #[values(
            test_helpers::Declaration::inline(),
            test_helpers::Declaration::create(),
            test_helpers::Declaration::alter()
        )]
        declaration: test_helpers::Declaration,
    ) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE parent(id integer PRIMARY KEY)",
        );
        let definition = context
            .get_table_impl(&FullName::with_schema("a", "parent"))
            .unwrap();
        assert!(definition.name().full_name().schema().is_none());
        let context = declaration.bind(context, "child", "parent(id)");
        assert_eq!(
            declaration.target(&context, "child"),
            Some(test_helpers::foreign_keys_name("a", "parent"))
        );
        assert!(context.problems().is_empty());
    }

    #[rstest::rstest]
    #[case::nonunique(
        "nonunique(id)",
        Some("nonunique"),
        "foreign_key_target_not_unique",
        "foreign_key_target_not_unique"
    )]
    #[case::missing_relation("missing(id)", None, "table_not_found", "relation_not_found")]
    #[case::missing_column(
        "parent(absent)",
        Some("parent"),
        "column_not_found_in_table",
        "column_not_found_in_table"
    )]
    fn failed_reference_is_retained_without_publishing(
        #[case] reference: &str,
        #[case] resolved: Option<&str>,
        #[case] inline_code: &str,
        #[case] table_code: &str,
        #[values("inline", "table", "alter", "add-column")] declaration: &str,
        #[values(false, true)] suppress: bool,
    ) -> testresult::TestResult {
        let (context, sql) = failed_reference_sql(declaration, reference);
        let (result, suppressed) = if suppress {
            analyze_suppressed(context, &sql)?
        } else {
            (apply_ownership_sql(context, &sql)?, Vec::new())
        };
        assert_retained_reference(&result, declaration, resolved);
        let context = result.into_context();
        let expected = if declaration == "inline" {
            inline_code
        } else {
            table_code
        };
        if suppress {
            assert_eq!(suppressed.len(), 1, "{suppressed:?}");
            assert_eq!(suppressed[0].code(), expected);
            assert!(context.problems().is_empty());
        } else {
            assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
            assert_eq!(context.problems()[0].code(), expected);
        }
        assert_unpublished_then_retry(context, declaration);
        Ok(())
    }

    fn failed_reference_sql(declaration: &str, reference: &str) -> (SchemaFileContext, String) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::parents(),
            "CREATE TABLE a.nonunique(id integer)",
        );
        match declaration {
            "inline" => (
                context,
                format!("CREATE TABLE a.child(id integer REFERENCES {reference})"),
            ),
            "table" => (
                context,
                format!(
                    "CREATE TABLE a.child(id integer, CONSTRAINT fk FOREIGN KEY(id) REFERENCES {reference})"
                ),
            ),
            "alter" => (
                test_helpers::foreign_keys_apply(context, "CREATE TABLE a.child(id integer)"),
                format!(
                    "ALTER TABLE a.child ADD CONSTRAINT fk FOREIGN KEY(id) REFERENCES {reference}"
                ),
            ),
            _ => (
                test_helpers::foreign_keys_apply(context, "CREATE TABLE a.child(id integer)"),
                format!(
                    "ALTER TABLE a.child ADD COLUMN added integer CONSTRAINT fk REFERENCES {reference}"
                ),
            ),
        }
    }

    fn analyze_suppressed(
        mut context: SchemaFileContext,
        sql: &str,
    ) -> testresult::TestResult<(AstAndContextPair<SchemaFileContext>, Vec<AnalysisProblem>)> {
        let source = source_span();
        let analyzed = match ownership_statement(sql)? {
            StatementNode::Table(table) => {
                context.begin_parameter_type_analysis();
                let mut names = CreateTable::constraint_names_from_ast(&table, &context);
                SemAst::create_table(&CreateTable::from_ast_inner(
                    &table,
                    &mut context,
                    &source,
                    &mut names,
                )?)
            }
            StatementNode::AlterRelation(alteration) => {
                test_helpers::analyze_alter(&mut context, &alteration)?
            }
            _ => panic!("foreign key declaration"),
        };
        let suppressed = if analyzed.as_create_table().is_some() {
            context.analysis_state_mut().take_problems()
        } else {
            context.discard_diagnostics()
        };
        let context = if let Some(table) = analyzed.as_create_table() {
            if let Some(creation) = table.prepare_creation(&mut context)? {
                context.apply_create_table(&creation)?
            } else {
                context
            }
        } else {
            assert!(matches!(
                context.apply_alter_table(analyzed.alter_table_statement().unwrap()),
                Err(AlterTableApplicationError::Rejected)
            ));
            context
        };
        Ok((AstAndContextPair::new(analyzed, context), suppressed))
    }

    fn assert_retained_reference(
        result: &AstAndContextPair<SchemaFileContext>,
        declaration: &str,
        resolved: Option<&str>,
    ) {
        let canonical = resolved.map(|name| test_helpers::foreign_keys_name("a", name));
        if let Some(table) = result.ast().as_create_table() {
            assert!(!table.declarations_can_apply());
            if declaration == "inline" {
                let key = table
                    .declared_columns()
                    .inline_foreign_keys()
                    .next()
                    .expect("retained inline FK");
                assert_eq!(key.primary_key_table(result.context()), canonical);
                assert!(!key.references_can_apply());
            } else {
                let key = table.foreign_keys().next().expect("retained table FK");
                assert_eq!(key.target_table(result.context()), canonical);
                assert!(!key.can_publish_to_postgres_catalog());
            }
        } else {
            let statement = result
                .ast()
                .alter_table_statement()
                .expect("retained ALTER");
            assert!(statement.validate_analysis().is_err());
            let key = statement
                .commands()
                .iter()
                .find_map(|command| match command {
                    AlterObjSubCommand::AddConstraint(constraint) => constraint.as_foreign_key(),
                    AlterObjSubCommand::AddColumn(addition) => addition
                        .constraints()
                        .iter()
                        .find_map(Constraint::as_foreign_key),
                    _ => None,
                })
                .expect("retained ALTER foreign key");
            assert_eq!(key.target_table(result.context()), canonical);
            assert!(!key.can_publish_to_postgres_catalog());
        }
    }

    fn assert_unpublished_then_retry(mut context: SchemaFileContext, declaration: &str) {
        let name = test_helpers::foreign_keys_name("a", "child");
        if declaration == "alter" || declaration == "add-column" {
            let table = context
                .get_table_impl(name.full_name())
                .expect("original child");
            assert!(table.constraint("fk").is_none());
            assert!(table.get_column_def(&ColumnName::from("added")).is_none());
            assert!(table.alter_statements().is_empty());
        } else {
            assert!(context.get_table_impl(name.full_name()).is_none());
            context = test_helpers::foreign_keys_apply(context, "CREATE TABLE a.child(id integer)");
        }
        context = test_helpers::foreign_keys_apply(
            context,
            "ALTER TABLE a.child ADD CONSTRAINT fk FOREIGN KEY(id) REFERENCES a.parent(id)",
        );
        let key = context
            .get_table_impl(name.full_name())
            .unwrap()
            .constraint("fk")
            .unwrap()
            .as_foreign_key()
            .unwrap();
        assert_eq!(
            key.supporting_index(),
            Some(&FullName::with_schema("a", "parent_pk")),
        );
        assert!(key.can_publish_to_postgres_catalog());
    }

    #[rstest::rstest]
    #[case::inline_primary("id integer PRIMARY KEY", "parent")]
    #[case::table_primary("id integer, PRIMARY KEY(id)", "parent")]
    #[case::inline_unique("id integer UNIQUE", "parent(id)")]
    #[case::table_unique("id integer, UNIQUE(id)", "parent(id)")]
    fn binds_unnamed_keys_without_exposing_a_sql_name(
        #[case] declaration: &str,
        #[case] reference: &str,
    ) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            &format!("CREATE TABLE a.parent({declaration})"),
        );
        let context = test_helpers::foreign_keys_apply(
            context,
            &format!("CREATE TABLE a.child(id integer REFERENCES {reference})"),
        );
        let key = test_helpers::inline(&context, &FullName::with_schema("a", "child"));
        assert!(key.references_can_apply());
        assert!(key.supporting_index().is_none());
        assert!(key.supporting_index_id().is_some());
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    #[rstest::rstest]
    fn relation_shadowing_does_not_bind_a_table_in_a_later_schema(
        #[values(
            test_helpers::Declaration::inline(),
            test_helpers::Declaration::alter()
        )]
        declaration: test_helpers::Declaration,
    ) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE b.parent(id integer PRIMARY KEY)",
        );
        let context =
            test_helpers::foreign_keys_apply(context, "CREATE VIEW a.parent AS SELECT 1 AS id");
        let context = declaration.bind(context, "child", "parent(id)");
        let child =
            context.get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name());
        if declaration.is_table() {
            assert!(child.unwrap().constraint("fk").is_none());
        } else {
            assert!(child.is_none());
        }
        assert_eq!(context.problems().len(), 1);
    }

    #[cfg(feature = "sqlite")]
    #[test]
    fn sqlite_target_identity_follows_case_insensitive_table_rename() -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply_sqlite(
            test_helpers::foreign_keys_sqlite_context(),
            "CREATE TABLE Parent(id PRIMARY KEY)",
        );
        let context = test_helpers::foreign_keys_apply_sqlite(
            context,
            "CREATE TABLE child(id REFERENCES PARENT(id))",
        );
        let constraint = test_helpers::inline(&context, &FullName::with_schema("main", "child"));
        assert_eq!(
            constraint.primary_key_table(&context),
            Some(test_helpers::foreign_keys_name("main", "parent"))
        );
        let parent = context.freeze();
        let context = test_helpers::foreign_keys_apply_sqlite(
            test_helpers::foreign_keys_child(&parent),
            "ALTER TABLE pArEnT RENAME TO renamed",
        );
        let constraint = test_helpers::inline(&context, &FullName::with_schema("main", "child"));
        assert_eq!(
            constraint.primary_key_table(&context),
            Some(test_helpers::foreign_keys_name("main", "renamed"))
        );
        assert!(context.problems().is_empty());
        assert_eq!(
            test_helpers::inline(&parent, &FullName::with_schema("main", "child"))
                .primary_key_table(&test_helpers::foreign_keys_child(&parent)),
            Some(test_helpers::foreign_keys_name("main", "parent"))
        );
        let oracle = ::rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch("CREATE TABLE Parent(id PRIMARY KEY); CREATE TABLE child(id REFERENCES PARENT(id)); ALTER TABLE pArEnT RENAME TO renamed;")?;
        let target: String = oracle.query_row(
            r#"SELECT "table" FROM pragma_foreign_key_list('child')"#,
            [],
            |row| row.get(0),
        )?;
        assert_eq!(target, "renamed");
        Ok(())
    }

    #[rstest::rstest]
    #[case::explicit("a.child(id)")]
    #[case::unqualified("child(id)")]
    #[case::omitted_columns("child")]
    fn create_table_self_reference_uses_in_progress_keys(#[case] reference: &str) {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            &format!(
                "CREATE TABLE a.child(id integer, parent_id integer, CONSTRAINT fk FOREIGN KEY(parent_id) REFERENCES {reference}, PRIMARY KEY(id))"
            ),
        );
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("a", "child").full_name())
            .unwrap();
        let constraint = child.constraint("fk").unwrap().as_foreign_key().unwrap();
        assert_eq!(
            constraint.target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "child"))
        );
        assert_eq!(
            constraint.target_columns(),
            Some([ColumnName::from("id")].as_slice())
        );
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    #[test]
    fn in_progress_self_reference_respects_an_earlier_search_path_relation() {
        let context = test_helpers::foreign_keys_apply(
            test_helpers::foreign_keys_context(),
            "CREATE TABLE a.child(id integer PRIMARY KEY)",
        );
        let context = test_helpers::foreign_keys_apply(
            context,
            "CREATE TABLE b.child(id integer PRIMARY KEY, parent_id integer, CONSTRAINT fk FOREIGN KEY(parent_id) REFERENCES child(id))",
        );
        let child = context
            .get_table_impl(test_helpers::foreign_keys_name("b", "child").full_name())
            .unwrap();
        assert_eq!(
            child
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .target_table(&context),
            Some(test_helpers::foreign_keys_name("a", "child"))
        );
        assert!(context.problems().is_empty(), "{:?}", context.problems());
    }

    #[cfg(feature = "sqlite")]
    #[rstest::rstest]
    #[case::main("main", "temp")]
    #[case::temporary("temp", "main")]
    fn sqlite_foreign_key_uses_its_own_database(
        #[case] own: &str,
        #[case] other: &str,
    ) -> testresult::TestResult {
        let context = test_helpers::foreign_keys_apply_sqlite(
            test_helpers::foreign_keys_sqlite_context(),
            "CREATE TABLE main.parent(id PRIMARY KEY)",
        );
        let context = test_helpers::foreign_keys_apply_sqlite(
            context,
            "CREATE TEMP TABLE parent(id PRIMARY KEY)",
        );
        let sql = format!(
            "CREATE TABLE {own}.child(id, CONSTRAINT fk FOREIGN KEY(id) REFERENCES parent(id))"
        );
        let context = test_helpers::foreign_keys_apply_sqlite(context, &sql);
        let child_name = test_helpers::foreign_keys_name(own, "child");
        let child = context.get_table_impl(child_name.full_name()).unwrap();
        assert_eq!(
            child
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .target_table(&context),
            Some(test_helpers::foreign_keys_name(own, "parent"))
        );
        let rename = format!("ALTER TABLE {other}.parent RENAME TO unrelated");
        let context = test_helpers::foreign_keys_apply_sqlite(context, &rename);
        let child = context.get_table_impl(child_name.full_name()).unwrap();
        assert_eq!(
            child
                .constraint("fk")
                .unwrap()
                .as_foreign_key()
                .unwrap()
                .target_table(&context),
            Some(test_helpers::foreign_keys_name(own, "parent"))
        );
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let oracle = ::rusqlite::Connection::open_in_memory()?;
        oracle.execute_batch(
            "CREATE TABLE main.parent(id PRIMARY KEY); CREATE TEMP TABLE parent(id PRIMARY KEY)",
        )?;
        oracle.execute_batch(&sql)?;
        oracle.execute_batch(&rename)?;
        let target: String = oracle.query_row(
            r#"SELECT "table" FROM pragma_foreign_key_list('child', ?1)"#,
            [own],
            |row| row.get(0),
        )?;
        assert_eq!(target, "parent");
        Ok(())
    }
}
