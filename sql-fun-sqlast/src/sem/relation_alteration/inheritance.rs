//! Plan traditional inheritance changes in parent-first order.
use crate::{
    ast::{
        AlterCommand, AlterDefinition, AlterOperation, AlterRelation, PostgresAlterCommand,
        TableConstraint,
    },
    context::{
        AlterTableApplicationError, BaseParseContext, ParseContext, SchemaFileContext,
        TableInfoRead, dependency::DependencyIdentity,
    },
    names::{ColumnName, ConstraintName, FullName},
    sem::{
        AlterForeignTable, AlterTable, AnalysisError, AnalysisProblem, CheckConstraint,
        InheritedDeclarations, SemAst, SourcePathWithSpan,
        create_table::InheritanceSource,
        relation_alteration::{RelationAlteration, TableAlterRequest},
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::collections::{HashMap, HashSet, VecDeque};

impl RelationAlteration {
    pub(crate) fn local_not_null(
        ast: &AlterRelation,
        context: &impl ParseContext,
        root: &DependencyIdentity,
    ) -> bool {
        ast.only()
            && context.postgres_version().is_some_and(|v| v.major() >= 18)
            && !context.inheritance_children(root).is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum DescendantChange {
    Ordinary(Box<AlterTable>),
    Foreign(Box<AlterForeignTable>),
    Origins(DependencyIdentity, Box<InheritedDeclarations>),
    Cause(DependencyIdentity, SourcePathWithSpan),
}

impl DescendantChange {
    fn stage(
        id: &DependencyIdentity,
        child: &AlterRelation,
        name: FullName,
        request: &TableAlterRequest<'_>,
        context: &mut SchemaFileContext,
    ) -> Result<Self, AlterTableApplicationError> {
        match id {
            DependencyIdentity::Table(_) => Self::ordinary(child, request, context),
            DependencyIdentity::ForeignTable(_) => Self::foreign(child, name, context),
            _ => unreachable!("inheritance relation"),
        }
    }

    fn ordinary(
        child: &AlterRelation,
        request: &TableAlterRequest<'_>,
        context: &mut SchemaFileContext,
    ) -> Result<Self, AlterTableApplicationError> {
        let SemAst::AlterTable(table) =
            RelationAlteration::analyze_pass(child, context, request.source)?
        else {
            return Err(AlterTableApplicationError::Rejected);
        };
        context.validate_alter_pass(&table)?;
        Ok(Self::Ordinary(Box::new(table)))
    }

    fn foreign(
        child: &AlterRelation,
        name: FullName,
        context: &mut SchemaFileContext,
    ) -> Result<Self, AlterTableApplicationError> {
        let change = AlterForeignTable::stage_bound(child, context, name)?;
        let AlterForeignTable::Apply(table, actions) = &change else {
            return Err(AlterTableApplicationError::Rejected);
        };
        context.publish_foreign_table(table.id(), actions)?;
        Ok(Self::Foreign(Box::new(change)))
    }
}

// Count only edges inside the reachable graph. Outside parents still contribute
// declarations but never schedule a second visit to a shared descendant.
fn descendants(context: &impl ParseContext, root: &DependencyIdentity) -> Vec<DependencyIdentity> {
    let mut pending = VecDeque::from([root.clone()]);
    let mut incoming = HashMap::new();
    while let Some(parent) = pending.pop_front() {
        for child in context.inheritance_children(&parent) {
            let count = incoming.entry(child.clone()).or_insert(0usize);
            if *count == 0 {
                pending.push_back(child.clone());
            }
            *count += 1;
        }
    }
    pending.push_back(root.clone());
    let mut result = Vec::new();
    while let Some(parent) = pending.pop_front() {
        for child in context.inheritance_children(&parent) {
            let count = incoming.get_mut(child).expect("reachable child");
            *count -= 1;
            if *count == 0 {
                pending.push_back(child.clone());
                result.push(child.clone());
            }
        }
    }
    result
}

#[derive(Clone)]
enum Action {
    Add(ColumnName),
    Drop(ColumnName),
    Rename(ColumnName),
    Default,
    Required(ColumnName, bool),
    AddCheck(ConstraintName),
    DropCheck(ConstraintName),
    Validate,
    Type(ColumnName),
}

impl Action {
    fn from_command(command: &AlterCommand, row: &InheritanceSource<'_>) -> Option<Self> {
        match command {
            AlterCommand::RenameColumn(old, _) => Some(Self::Rename(old.as_str().into())),
            AlterCommand::AddColumn(c) => Some(Self::Add(c.name().as_str().into())),
            AlterCommand::DropColumn(name) => Some(Self::Drop(name.as_str().into())),
            AlterCommand::Default(..) => Some(Self::Default),
            AlterCommand::Constraint(c) => Self::check_addition(c),
            AlterCommand::Postgres(c) => Self::postgres(c, row),
            _ => None,
        }
    }

    fn check_addition(check: &TableConstraint) -> Option<Self> {
        if !check.is_check() || check.extras().no_inherit() {
            return None;
        }
        Some(Self::AddCheck(ConstraintName::from(
            check.name().as_deref().unwrap_or_default(),
        )))
    }

    fn postgres(c: &PostgresAlterCommand, row: &InheritanceSource<'_>) -> Option<Self> {
        let column = || ColumnName::from(c.name().as_str());
        match c.operation() {
            AlterOperation::AddColumn => Some(Self::Add(
                c.definition().as_column()?.name().as_str().into(),
            )),
            AlterOperation::DropColumn => Some(Self::Drop(column())),
            AlterOperation::ColumnDefault => Some(Self::Default),
            AlterOperation::SetNotNull => Some(Self::Required(column(), true)),
            AlterOperation::DropNotNull => Some(Self::Required(column(), false)),
            AlterOperation::AlterColumnType => Some(Self::Type(column())),
            AlterOperation::AddConstraint => Self::added_constraint(c.definition()),
            AlterOperation::DropConstraint => row
                .check(&ConstraintName::from(c.name().as_str()))
                .map(|_| Self::DropCheck(c.name().as_str().into())),
            AlterOperation::ValidateConstraint => row
                .check(&ConstraintName::from(c.name().as_str()))
                .map(|_| Self::Validate),
            _ => None,
        }
    }

    fn added_constraint(definition: &AlterDefinition) -> Option<Self> {
        let AlterDefinition::Constraint(check) = definition else {
            return None;
        };
        Self::check_addition(check)
    }

    fn applies(&self, row: &InheritanceSource<'_>) -> bool {
        match self {
            Self::Add(name) => !row.columns().has_column(name),
            Self::Drop(name) => row.columns().has_column(name),
            _ => true,
        }
    }

    const fn only_allowed(&self) -> bool {
        matches!(
            self,
            Self::Drop(_) | Self::DropCheck(_) | Self::Default | Self::Required(..)
        )
    }
}

struct Transition<'a> {
    row: &'a InheritanceSource<'a>,
    id: &'a DependencyIdentity,
    source: &'a InheritanceSource<'a>,
    only: bool,
    sources: &'a HashSet<DependencyIdentity>,
    context: &'a SchemaFileContext,
}

impl Transition<'_> {
    fn command(
        &self,
        action: &Action,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> Result<Option<AlterCommand>, &'static str> {
        match action {
            Action::Add(name) => self.add(name, command, origins),
            Action::Drop(name) => Ok(self.drop_column(name, command, origins)),
            Action::Rename(name) => self.rename_or_type(name, false, command),
            Action::Type(name) => self.rename_or_type(name, true, command),
            Action::Required(name, set) => Ok(self.nullability(name, *set, command, origins)),
            Action::DropCheck(name) => Ok(self.drop_check(name, command, origins)),
            Action::AddCheck(name) => Ok(Some(Self::add_check(name, command, origins))),
            Action::Default if self.only => Ok(None),
            _ => Ok(Some(command.clone())),
        }
    }

    fn modern(&self) -> bool {
        self.context
            .postgres_version()
            .is_some_and(|v| v.major() >= 18)
    }

    fn parents(&self) -> impl Iterator<Item = InheritanceSource<'_>> {
        self.row
            .parents()
            .iter()
            .filter_map(|p| InheritanceSource::get(self.context, p))
    }

    fn add(
        &self,
        name: &ColumnName,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> Result<Option<AlterCommand>, &'static str> {
        let Some(column) = self.source.columns().get_column_def(name) else {
            return Ok(None);
        };
        if let Some(existing) = self.row.columns().get_column_def(name) {
            if !InheritanceSource::can_merge_inherited(existing, column, self.context) {
                return Err("incompatible inherited column");
            }
            if self.modern() && self.source.required(name) && !self.row.required(name) {
                origins.inherit_required(name);
                return Ok(Some(AlterCommand::inherited_not_null(name.as_str())));
            }
            return Ok(None);
        }
        origins.inherit_column(name);
        if self.source.required(name) {
            origins.inherit_required(name);
        }
        Ok(Some(command.inherited_addition()))
    }

    fn drop_column(
        &self,
        name: &ColumnName,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> Option<AlterCommand> {
        if self.only {
            origins.localize(name);
            return None;
        }
        if !origins.inherited_column(name) || self.parents().any(|p| p.columns().has_column(name)) {
            return None;
        }
        origins.remove(name);
        Some(command.clone())
    }

    fn rename_or_type(
        &self,
        name: &ColumnName,
        change_type: bool,
        command: &AlterCommand,
    ) -> Result<Option<AlterCommand>, &'static str> {
        if self.row.parents().iter().any(|p| {
            !self.sources.contains(p)
                && InheritanceSource::get(self.context, p)
                    .is_some_and(|r| r.columns().has_column(name))
        }) {
            return Err("cannot change a column inherited from another parent");
        }
        if change_type && matches!(self.id, DependencyIdentity::Table(_)) {
            return Err("ordinary descendant type changes are unsupported (#1057)");
        }
        Ok(Some(command.clone()))
    }

    fn nullability(
        &self,
        name: &ColumnName,
        set: bool,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> Option<AlterCommand> {
        if self.only {
            if self.modern() && !set && !self.parents().any(|p| p.required(name)) {
                origins.localize_required(name);
            }
            return None;
        }
        if !self.modern() {
            return Some(command.clone());
        }
        if set {
            if !self.row.required(name) {
                origins.inherit_required(name);
            }
        } else {
            if !origins.inherited_required(name) || self.parents().any(|p| p.required(name)) {
                return None;
            }
            origins.localize_required(name);
        }
        Some(command.clone())
    }

    fn merge_check(
        &self,
        name: &ConstraintName,
        existing: &CheckConstraint,
    ) -> Result<bool, &'static str> {
        let Some(parent) = self.source.check(name) else {
            return Ok(false);
        };
        let bound = InheritanceSource::bind_inherited(parent, self.id, self.context)
            .map_err(|_| "cannot bind inherited CHECK constraint")?;
        if !bound.same_inherited_check(existing) || bound.validated() && !existing.validated() {
            return Err("conflicting inherited CHECK constraint");
        }
        Ok(false)
    }

    fn add_check(
        name: &ConstraintName,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> AlterCommand {
        origins.inherit_check(name);
        command.clone()
    }

    fn drop_check(
        &self,
        name: &ConstraintName,
        command: &AlterCommand,
        origins: &mut InheritedDeclarations,
    ) -> Option<AlterCommand> {
        // Before PostgreSQL 18, ONLY made the check local even with other parents.
        if self.only && !self.modern() {
            origins.release_check(name);
            return None;
        }
        if self.parents().any(|p| p.check(name).is_some()) {
            return None;
        }
        if !origins.release_check(name) || self.only {
            return None;
        }
        Some(command.clone())
    }
}

pub(super) struct Propagation {
    root: DependencyIdentity,
    actions: Vec<(Action, AlterCommand)>,
    inherited_target: bool,
    conflicting_required: bool,
}

impl Propagation {
    pub(super) fn new(
        ast: &AlterRelation,
        root: DependencyIdentity,
        context: &impl ParseContext,
    ) -> Option<Self> {
        let row = InheritanceSource::get(context, &root)?;
        if row.parents().is_empty() && context.inheritance_children(&root).is_empty() {
            return None;
        }
        let actions = ast
            .commands()
            .iter()
            .filter_map(|c| {
                let action = Action::from_command(c, &row)?;
                if action.applies(&row) {
                    Some((action, c.clone()))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if actions.is_empty() {
            return None;
        }
        let inherited_target = row
            .parents()
            .iter()
            .filter_map(|id| InheritanceSource::get(context, id))
            .any(|parent| {
                actions.iter().any(|(action, _)| match action {
                    Action::Drop(name) | Action::Rename(name) | Action::Type(name) => {
                        parent.columns().has_column(name)
                    }
                    Action::DropCheck(name) => parent.check(name).is_some(),
                    Action::Required(name, false)
                        if context.postgres_version().is_some_and(|v| v.major() >= 18) =>
                    {
                        row.required(name) && parent.required(name)
                    }
                    _ => false,
                })
            });
        let conflicting_required = context.postgres_version().is_some_and(|v| v.major() >= 18)
            && !ast.only()
            && actions.iter().any(|(action, _)| {
                let Action::Required(name, true) = action else {
                    return false;
                };
                row.columns().get_column_def(name).is_some_and(|column| {
                    column.is_not_null() == Some(true) && !column.has_inheritable_not_null()
                })
            });
        Some(Self {
            conflicting_required,
            root,
            actions,
            inherited_target,
        })
    }

    fn reject<T>(
        context: &mut SchemaFileContext,
        message: &str,
    ) -> Result<T, AlterTableApplicationError> {
        context.report_analysis_problem(AnalysisProblem::query_analysis(
            QueryAnalysisStage::Analysis,
            message,
        ))?;
        Err(AlterTableApplicationError::Rejected)
    }

    pub(super) fn stage(
        self,
        request: &TableAlterRequest<'_>,
        context: &mut SchemaFileContext,
        changes: &mut Vec<DescendantChange>,
    ) -> Result<(), AlterTableApplicationError> {
        if self.inherited_target {
            return Self::reject(context, "cannot change an inherited declaration directly");
        }
        if self.conflicting_required {
            return Self::reject(
                context,
                "cannot change NO INHERIT status of NOT NULL constraint",
            );
        }
        self.localize_required(context, changes)?;
        if context.inheritance_children(&self.root).is_empty() {
            return Ok(());
        }
        if request.ast.only()
            && self
                .actions
                .iter()
                .any(|(action, _)| !action.only_allowed())
        {
            return Self::reject(
                context,
                "inherited definition must also change in child tables",
            );
        }
        let mut active = vec![HashSet::from([self.root.clone()]); self.actions.len()];
        for id in descendants(context, &self.root) {
            let plan = self.plan_child(&id, request.ast.only(), context, &mut active)?;
            plan.apply(id, request, context, changes)?;
        }
        Ok(())
    }

    fn localize_required(
        &self,
        context: &mut SchemaFileContext,
        changes: &mut Vec<DescendantChange>,
    ) -> Result<(), AnalysisError> {
        if let Some(root) = InheritanceSource::get(context, &self.root)
            && let Some(origins) = root.origins()
        {
            let mut updated = origins.clone();
            for (action, _) in &self.actions {
                if let Action::Required(name, _) = action {
                    updated.localize_required(name);
                }
            }
            if updated != *origins {
                let update = DescendantChange::Origins(self.root.clone(), Box::new(updated));
                context.publish_descendants(std::slice::from_ref(&update), None)?;
                changes.push(update);
            }
        }
        Ok(())
    }

    fn plan_child(
        &self,
        id: &DependencyIdentity,
        only: bool,
        context: &mut SchemaFileContext,
        active: &mut [HashSet<DependencyIdentity>],
    ) -> Result<ChildPlan, AlterTableApplicationError> {
        let row = InheritanceSource::get(context, id)
            .ok_or_else(|| AnalysisError::unexpected_input_error("inheritance child"))?;
        let mut plan = ChildPlan::new(&row);
        for ((action, command), sources) in self.actions.iter().zip(active) {
            let Some(parent) = row.parents().iter().find(|p| sources.contains(*p)) else {
                continue;
            };
            let source = InheritanceSource::get(context, parent).expect("visible parent");
            let transition = Transition {
                row: &row,
                id,
                source: &source,
                only,
                sources,
                context,
            };
            match plan.include(&transition, action, command) {
                Ok(true) => {
                    sources.insert(id.clone());
                }
                Ok(false) => {}
                Err(message) => return Self::reject(context, message),
            }
        }
        plan.metadata_changed = row.origins().is_some_and(|old| old != &plan.origins);
        Ok(plan)
    }
}

struct ChildPlan {
    name: FullName,
    commands: Vec<AlterCommand>,
    origins: InheritedDeclarations,
    metadata_changed: bool,
    affected: bool,
}

impl ChildPlan {
    fn new(row: &InheritanceSource<'_>) -> Self {
        Self {
            name: row.name().clone(),
            commands: Vec::new(),
            origins: row.origins().cloned().unwrap_or_default(),
            metadata_changed: false,
            affected: false,
        }
    }

    fn include(
        &mut self,
        transition: &Transition<'_>,
        action: &Action,
        command: &AlterCommand,
    ) -> Result<bool, &'static str> {
        if matches!(
            action,
            Action::Add(_) | Action::Drop(_) | Action::AddCheck(_) | Action::DropCheck(_)
        ) {
            self.affected = true;
        }
        if let Action::AddCheck(name) = action
            && !name.is_empty()
            && let Some(existing) = transition.row.check(name)
        {
            return transition.merge_check(name, existing);
        }
        let Some(next) = transition.command(action, command, &mut self.origins)? else {
            return Ok(false);
        };
        self.commands.push(next);
        Ok(true)
    }

    fn apply(
        self,
        id: DependencyIdentity,
        request: &TableAlterRequest<'_>,
        context: &mut SchemaFileContext,
        changes: &mut Vec<DescendantChange>,
    ) -> Result<(), AlterTableApplicationError> {
        if !self.affected && self.commands.is_empty() && !self.metadata_changed {
            return Ok(());
        }
        if !self.commands.is_empty() {
            let child = request.ast.descendant(&self.name, self.commands);
            changes.push(DescendantChange::stage(
                &id, &child, self.name, request, context,
            )?);
        }
        if self.metadata_changed {
            let update = DescendantChange::Origins(id.clone(), Box::new(self.origins));
            context.publish_descendants(std::slice::from_ref(&update), None)?;
            changes.push(update);
        }
        if let Some(source) = request.source {
            changes.push(DescendantChange::Cause(id, source.clone()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, dependency::DependencyIdentity},
        names::ColumnName,
        test_helpers::{
            apply_located_ownership_sql, apply_ownership_sql, child, foreign_schema, name,
            set_search_path as configure_search_path,
        },
    };

    #[test]
    fn inherited_checks_and_defaults_follow_parent_changes() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE TABLE p(a integer);
             CREATE FOREIGN TABLE c(a integer DEFAULT 2) INHERITS(p) SERVER srv;
             CREATE TABLE d() INHERITS(c);
             ALTER TABLE p ALTER a SET DEFAULT 1;
             ALTER TABLE p ADD CONSTRAINT k CHECK (a IS NOT NULL) NOT VALID;
             ALTER TABLE p VALIDATE CONSTRAINT k;
             ALTER TABLE ONLY p ALTER a DROP DEFAULT;
             ALTER TABLE ONLY p DROP CONSTRAINT k;",
        )?;
        let leaf = context.as_catalog().get_table_impl(&name("d")).unwrap();
        let check = leaf.checks().find(|check| check.name() == "k").unwrap();
        assert!(check.validated());
        assert_eq!(check.table_id(), Some(leaf.id()));
        let column = ColumnName::from("a");
        assert!(
            leaf.declared_columns()
                .get_column_def(&column)
                .unwrap()
                .default_expression()
                .is_some()
        );
        let context =
            apply_ownership_sql(context, "ALTER FOREIGN TABLE c DROP CONSTRAINT k")?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(
            context
                .as_catalog()
                .get_table_impl(&name("d"))
                .unwrap()
                .checks()
                .count(),
            0
        );
        Ok(())
    }

    #[test]
    fn descendant_history_records_the_parent_once() -> testresult::TestResult {
        let context = foreign_schema(
            "CREATE TABLE p(a int);
            CREATE TABLE c() INHERITS(p);
            CREATE FOREIGN TABLE f() INHERITS(p) SERVER srv;
            CREATE TABLE d() INHERITS(f);",
        )?;
        let sql = "ALTER TABLE p ADD b integer, ALTER b SET NOT NULL";
        let context = apply_located_ownership_sql(context, sql, sql)?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let parent = context.as_catalog().get_table_impl(&name("p")).unwrap();
        let cause = parent.alter_statements()[0].source_span();
        for key in [name("c"), name("d")] {
            let history = context
                .as_catalog()
                .get_table_impl(&key)
                .unwrap()
                .alter_statements();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].table_id(), Some(parent.id()));
            assert_eq!(history[0].source_span().span(), cause.span());
        }
        let history = context
            .as_catalog()
            .foreign_table(&name("f"))
            .unwrap()
            .inherited_alter_sources();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].source_path(), cause.source_path());
        assert_eq!(history[0].span(), cause.span());
        let inherited_source = history[0].clone();
        let sql = "ALTER FOREIGN TABLE f ADD extra text";
        let context = apply_located_ownership_sql(context, sql, sql)?;
        let history = context
            .as_catalog()
            .foreign_table(&name("f"))
            .unwrap()
            .inherited_alter_sources();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].source_path(), inherited_source.source_path());
        assert_eq!(history[0].span(), inherited_source.span());
        let leaf = context.as_catalog().get_table_impl(&name("d")).unwrap();
        assert_eq!(leaf.alter_statements().len(), 1);
        assert_eq!(leaf.foreign_alter_sources().len(), 1);
        Ok(())
    }

    #[test]
    fn merged_foreign_check_survives_last_parent_drop() -> testresult::TestResult {
        use crate::sem::{ColumnReferenceExpr, SemScalarExpr};

        let context = foreign_schema(
            "CREATE TABLE p(a int);
             ALTER TABLE p ADD CONSTRAINT k CHECK (a IS NOT NULL) NOT VALID;
             CREATE TABLE q(a int, CONSTRAINT k CHECK (a IS NOT NULL));
             CREATE FOREIGN TABLE local_child(CONSTRAINT k CHECK (a IS NOT NULL))
                 INHERITS (p, q) SERVER srv;
             CREATE FOREIGN TABLE inherited_child() INHERITS (p, q) SERVER srv;",
        )?;
        let local = name("local_child");
        let inherited = name("inherited_child");
        let child = context.as_catalog().foreign_table(&local).unwrap();
        let id = child.id();
        let [check] = child.checks() else {
            panic!("expected one merged CHECK");
        };
        assert!(check.validated());
        let SemScalarExpr::NullTest(predicate) = check.expression() else {
            panic!("expected a null test");
        };
        assert!(matches!(
            predicate.argument(),
            SemScalarExpr::ColumnRef(ColumnReferenceExpr::ForeignColumn(table, _)) if *table == id
        ));
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&inherited)
                .unwrap()
                .checks()
                .len(),
            1
        );

        let context =
            apply_ownership_sql(context, "ALTER TABLE p DROP CONSTRAINT k")?.into_context();
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&local)
                .unwrap()
                .checks()
                .len(),
            1
        );
        assert_eq!(
            context
                .as_catalog()
                .foreign_table(&inherited)
                .unwrap()
                .checks()
                .len(),
            1
        );

        let context =
            apply_ownership_sql(context, "ALTER TABLE q DROP CONSTRAINT k")?.into_context();
        let [check] = context.as_catalog().foreign_table(&local).unwrap().checks() else {
            panic!("expected the local CHECK to remain");
        };
        assert_eq!(check.name(), "k");
        assert!(
            context
                .as_catalog()
                .foreign_table(&inherited)
                .unwrap()
                .checks()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn foreign_only_not_null_remains_local() -> testresult::TestResult {
        use crate::{
            context::{BaseParseContext, SchemaFileContext},
            names::FullName,
            sem::PgBuiltInType,
            test_helpers::{TestParseContext, schema_postgres},
        };

        let mut inventory = TestParseContext::default().with_postgres_version("18");
        configure_search_path(&mut inventory, &["public"]);
        inventory.setup_type(PgBuiltInType::int4());
        let base = inventory.freeze();
        let context = SchemaFileContext::new(
            std::path::Path::new("schema.sql"),
            &base,
            base.get_args(),
            base.catalog().metadata(),
        );
        let context = schema_postgres(
            "CREATE FOREIGN DATA WRAPPER w; CREATE SERVER srv FOREIGN DATA WRAPPER w;
             CREATE FOREIGN TABLE f(i integer) SERVER srv;
             CREATE TABLE child() INHERITS(f);
             ALTER FOREIGN TABLE ONLY f ALTER COLUMN i SET NOT NULL;",
            context,
        )?;
        let parent = context
            .as_catalog()
            .foreign_table(&FullName::with_schema("public", "f"))
            .unwrap();
        let column = parent
            .columns()
            .get_column_def(&ColumnName::from("i"))
            .unwrap();
        assert_eq!(column.is_not_null(), Some(true));
        assert!(!column.has_inheritable_not_null());
        let child = context.as_catalog().get_table_impl(&name("child")).unwrap();
        assert_ne!(
            child
                .declared_columns()
                .get_column_def(&ColumnName::from("i"))
                .unwrap()
                .is_not_null(),
            Some(true)
        );
        Ok(())
    }

    #[test]
    fn rejected_late_pass_preserves_edges_and_origins() -> testresult::TestResult {
        let base = foreign_schema(
            "CREATE TABLE p(a int, old int);
            CREATE FOREIGN TABLE f() INHERITS(p) SERVER srv;
            CREATE TABLE d(b text) INHERITS(p);",
        )?
        .freeze();
        let sibling = child(&base);
        let failed = apply_ownership_sql(child(&base), "ALTER TABLE p DROP old, ADD b integer")?
            .into_context();
        assert!(!failed.problems().is_empty());
        let original = base.catalog().foreign_table(&name("f")).unwrap();
        let id = DependencyIdentity::ForeignTable(original.id());
        let parent =
            DependencyIdentity::Table(base.catalog().get_table_impl(&name("p")).unwrap().id());
        let old = ColumnName::from("old");
        assert!(base.catalog().dependency_targets(&id).contains(&parent));
        assert!(original.origins().inherited_column(&old));
        for layer in [&failed, &sibling] {
            let table = layer.as_catalog().foreign_table(&name("f")).unwrap();
            assert_eq!(table.origins(), original.origins());
            assert_eq!(table.columns().names(), original.columns().names());
            assert!(table.inherited_alter_sources().is_empty());
            assert_eq!(
                layer.as_catalog().dependency_targets(&id),
                base.catalog().dependency_targets(&id)
            );
            assert_eq!(
                layer.as_catalog().inheritance_children(&parent),
                base.catalog().inheritance_children(&parent)
            );
            assert!(
                layer
                    .as_catalog()
                    .registered_dependents(&parent)
                    .iter()
                    .any(|edge| edge.dependent() == &id)
            );
            let root = layer.as_catalog().get_table_impl(&name("p")).unwrap();
            assert!(root.declared_columns().has_column(&old));
            assert!(root.alter_statements().is_empty());
        }
        Ok(())
    }

    #[test]
    fn late_failure_isolated_from_frozen_parent() -> testresult::TestResult {
        let base = foreign_schema(
            "CREATE TABLE p(a integer);
            CREATE TABLE c() INHERITS (p);
            CREATE TABLE d(b text) INHERITS (p);",
        )?
        .freeze();
        let failed =
            apply_ownership_sql(child(&base), "ALTER TABLE p ADD b integer")?.into_context();
        assert!(!failed.problems().is_empty());
        let changed = apply_ownership_sql(child(&base), "ALTER TABLE p ADD b text")?.into_context();
        assert!(changed.problems().is_empty(), "{:?}", changed.problems());
        let b = ColumnName::from("b");
        for key in [name("p"), name("c")] {
            assert!(
                !base
                    .catalog()
                    .get_table_impl(&key)
                    .unwrap()
                    .declared_columns()
                    .has_column(&b)
            );
            let unchanged = failed.as_catalog().get_table_impl(&key).unwrap();
            assert!(!unchanged.declared_columns().has_column(&b));
            assert!(unchanged.alter_statements().is_empty());
            assert!(
                changed
                    .as_catalog()
                    .get_table_impl(&key)
                    .unwrap()
                    .declared_columns()
                    .has_column(&b)
            );
        }
        Ok(())
    }
}
