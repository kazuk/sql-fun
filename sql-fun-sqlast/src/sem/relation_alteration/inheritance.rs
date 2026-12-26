//! Plan traditional inheritance changes in parent-first order.
use crate::{
    ast::{AlterCommand, AlterDefinition, AlterOperation, AlterRelation},
    context::{
        AlterTableApplicationError, BaseParseContext, ParseContext, SchemaFileContext,
        TableInfoRead, dependency::DependencyIdentity,
    },
    names::{ColumnName, FullName},
    sem::{
        AlterForeignTable, AlterTable, AnalysisError, AnalysisProblem, CheckConstraint,
        ColumnCollection, InheritedDeclarations, SemAst,
        relation_alteration::{RelationAlteration, TableAlterRequest},
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::collections::{HashMap, HashSet, VecDeque};

impl AlterRelation {
    pub(crate) fn local_not_null(
        &self,
        context: &impl ParseContext,
        root: &DependencyIdentity,
    ) -> bool {
        self.only()
            && context.postgres_version().is_some_and(|v| v.major() >= 18)
            && !context.inheritance_children(root).is_empty()
    }
}

#[derive(Debug, Clone)]
pub(crate) enum DescendantChange {
    Ordinary(Box<AlterTable>),
    Foreign(Box<AlterForeignTable>),
    Origins(DependencyIdentity, Box<InheritedDeclarations>),
}

impl DescendantChange {
    fn stage(
        id: &DependencyIdentity,
        child: &AlterRelation,
        name: FullName,
        request: &TableAlterRequest<'_>,
        context: &mut SchemaFileContext,
    ) -> Result<Self, AlterTableApplicationError> {
        let change = match id {
            DependencyIdentity::Table(_) => {
                let SemAst::AlterTable(table) =
                    RelationAlteration::analyze_pass(child, context, request.source)?
                else {
                    return Err(AlterTableApplicationError::Rejected);
                };
                context.validate_alter_pass(&table)?;
                Self::Ordinary(Box::new(table))
            }
            _ => {
                let change = AlterForeignTable::stage_bound(child, context, name)?;
                let AlterForeignTable::Apply(table, actions) = &change else {
                    return Err(AlterTableApplicationError::Rejected);
                };
                actions.publish(table, context)?;
                Self::Foreign(Box::new(change))
            }
        };
        Ok(change)
    }
}

struct Row<'a> {
    name: &'a FullName,
    parents: &'a [DependencyIdentity],
    columns: &'a ColumnCollection,
    checks: Vec<&'a CheckConstraint>,
    origins: Option<&'a InheritedDeclarations>,
}

impl<'a> Row<'a> {
    fn get(context: &'a impl ParseContext, id: &DependencyIdentity) -> Option<Self> {
        match id {
            DependencyIdentity::Table(id) => {
                let (name, table) = context.get_table_by_id(*id)?;
                Some(Self {
                    name,
                    parents: if table.partition_parent().is_some() {
                        &[]
                    } else {
                        table.parents()
                    },
                    columns: table.declared_columns(),
                    checks: table.checks().collect(),
                    origins: table.definition().origins(),
                })
            }
            DependencyIdentity::ForeignTable(id) => {
                let binding = context.foreign_table_binding(*id)?;
                let table = binding.definition();
                Some(Self {
                    name: binding.name(),
                    parents: table.parents(),
                    columns: table.columns(),
                    checks: table.checks().iter().collect(),
                    origins: Some(table.origins()),
                })
            }
            _ => None,
        }
    }

    fn check(&self, name: &str) -> Option<&CheckConstraint> {
        self.checks
            .iter()
            .copied()
            .find(|c| c.name() == name && !c.no_inherit())
    }

    fn required(&self, name: &ColumnName) -> bool {
        self.columns
            .get_column_def(name)
            .is_some_and(|c| c.has_inheritable_not_null())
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
    AddCheck(String),
    DropCheck(String),
    Validate,
    Type(ColumnName),
}

impl Action {
    fn from_command(command: &AlterCommand, row: &Row<'_>) -> Option<Self> {
        match command {
            AlterCommand::RenameColumn(old, _) => Some(Self::Rename(old.as_str().into())),
            AlterCommand::AddColumn(c) => Some(Self::Add(c.name().as_str().into())),
            AlterCommand::DropColumn(name) => Some(Self::Drop(name.as_str().into())),
            AlterCommand::Default(..) => Some(Self::Default),
            AlterCommand::Constraint(c) if c.is_check() && !c.extras().no_inherit() => {
                Some(Self::AddCheck(c.name().clone().unwrap_or_default()))
            }
            AlterCommand::Postgres(c) => {
                let name = ColumnName::from(c.name().as_str());
                match c.operation() {
                    AlterOperation::AddColumn => Some(Self::Add(
                        c.definition().as_column()?.name().as_str().into(),
                    )),
                    AlterOperation::DropColumn => Some(Self::Drop(name)),
                    AlterOperation::ColumnDefault => Some(Self::Default),
                    AlterOperation::SetNotNull => Some(Self::Required(name, true)),
                    AlterOperation::DropNotNull => Some(Self::Required(name, false)),
                    AlterOperation::AlterColumnType => Some(Self::Type(name)),
                    AlterOperation::AddConstraint => {
                        let AlterDefinition::Constraint(check) = c.definition() else {
                            return None;
                        };
                        if check.is_check() && !check.extras().no_inherit() {
                            Some(Self::AddCheck(check.name().clone().unwrap_or_default()))
                        } else {
                            None
                        }
                    }
                    AlterOperation::DropConstraint => row
                        .check(c.name())
                        .map(|_| Self::DropCheck(c.name().clone())),
                    AlterOperation::ValidateConstraint => {
                        row.check(c.name()).map(|_| Self::Validate)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn applies(&self, row: &Row<'_>) -> bool {
        match self {
            Self::Add(name) => !row.columns.has_column(name),
            Self::Drop(name) => row.columns.has_column(name),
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
    row: &'a Row<'a>,
    id: &'a DependencyIdentity,
    source: &'a Row<'a>,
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
        let Self {
            row,
            id,
            source,
            sources,
            context,
            ..
        } = *self;
        let parents = row.parents.iter().filter_map(|p| Row::get(context, p));
        let only = self.only;
        let modern = context.postgres_version().is_some_and(|v| v.major() >= 18);
        match action {
            Action::Add(name) => {
                let Some(column) = source.columns.get_column_def(name) else {
                    return Ok(None);
                };
                if let Some(existing) = row.columns.get_column_def(name) {
                    if !existing.can_merge_inherited(column, context) {
                        return Err("incompatible inherited column");
                    }
                    if modern && source.required(name) && !row.required(name) {
                        origins.inherit_required(name);
                        return Ok(Some(AlterCommand::inherited_not_null(name.as_str())));
                    }
                    return Ok(None);
                }
                origins.inherit_column(name);
                if source.required(name) {
                    origins.inherit_required(name);
                }
            }
            Action::Drop(name) => {
                if only {
                    origins.localize(name);
                    return Ok(None);
                }
                if !origins.inherited_column(name)
                    || parents.clone().any(|p| p.columns.has_column(name))
                {
                    return Ok(None);
                }
                origins.remove(name);
            }
            Action::Rename(name) | Action::Type(name) => {
                if row.parents.iter().any(|p| {
                    !sources.contains(p)
                        && Row::get(context, p).is_some_and(|r| r.columns.has_column(name))
                }) {
                    return Err("cannot change a column inherited from another parent");
                }
                if matches!(action, Action::Type(_)) && matches!(id, DependencyIdentity::Table(_)) {
                    return Err("ordinary descendant type changes are unsupported (#1057)");
                }
            }
            Action::Default if only => return Ok(None),
            Action::Required(name, set) if modern => {
                if only {
                    if !set && !parents.clone().any(|p| p.required(name)) {
                        origins.localize_required(name);
                    }
                    return Ok(None);
                }
                if *set {
                    if !row.required(name) {
                        origins.inherit_required(name);
                    }
                } else if !origins.inherited_required(name)
                    || parents.clone().any(|p| p.required(name))
                {
                    return Ok(None);
                } else {
                    origins.localize_required(name);
                }
            }
            Action::Required(..) if only => return Ok(None),
            Action::AddCheck(name) => {
                origins.inherit_check(name);
            }
            Action::DropCheck(name) => {
                if parents.clone().any(|p| p.check(name).is_some()) {
                    return Ok(None);
                }
                if !origins.release_check(name) || only {
                    return Ok(None);
                }
            }
            _ => {}
        }
        Ok(Some(command.clone()))
    }
}

pub(super) struct Propagation {
    root: DependencyIdentity,
    actions: Vec<(Action, AlterCommand)>,
    inherited_target: bool,
}

impl Propagation {
    pub(super) fn new(
        ast: &AlterRelation,
        root: DependencyIdentity,
        context: &impl ParseContext,
    ) -> Option<Self> {
        let row = Row::get(context, &root)?;
        if row.parents.is_empty() && context.inheritance_children(&root).is_empty() {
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
            .parents
            .iter()
            .filter_map(|id| Row::get(context, id))
            .any(|parent| {
                actions.iter().any(|(action, _)| match action {
                    Action::Drop(name) | Action::Rename(name) | Action::Type(name) => {
                        parent.columns.has_column(name)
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
        Some(Self {
            root,
            actions,
            inherited_target,
        })
    }

    fn reject(
        context: &mut SchemaFileContext,
        message: &str,
    ) -> Result<(), AlterTableApplicationError> {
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
        if let Some(root) = Row::get(context, &self.root)
            && let Some(origins) = root.origins
        {
            let mut updated = origins.clone();
            for (action, _) in &self.actions {
                if let Action::Required(name, _) = action {
                    updated.localize_required(name);
                }
            }
            if updated != *origins {
                let update = DescendantChange::Origins(self.root.clone(), Box::new(updated));
                context.publish_descendants(std::slice::from_ref(&update))?;
                changes.push(update);
            }
        }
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
            let row = Row::get(context, &id)
                .ok_or_else(|| AnalysisError::unexpected_input_error("inheritance child"))?;
            let mut origins = row.origins.cloned().unwrap_or_default();
            let mut commands = Vec::new();
            for ((action, command), sources) in self.actions.iter().zip(&mut active) {
                let Some(parent) = row.parents.iter().find(|p| sources.contains(*p)) else {
                    continue;
                };
                let source = Row::get(context, parent).expect("visible parent");
                if let Action::AddCheck(name) = action
                    && !name.is_empty()
                    && let Some(existing) = row.check(name)
                {
                    let Some(parent_check) = source.check(name) else {
                        continue;
                    };
                    let bound = parent_check.bind_inherited(&id, context)?;
                    if !bound.same_inherited_check(existing)
                        || bound.validated() && !existing.validated()
                    {
                        return Self::reject(context, "conflicting inherited CHECK constraint");
                    }
                    continue;
                }
                let transition = Transition {
                    row: &row,
                    id: &id,
                    source: &source,
                    only: request.ast.only(),
                    sources,
                    context,
                };
                match transition.command(action, command, &mut origins) {
                    Ok(Some(next)) => {
                        sources.insert(id.clone());
                        commands.push(next);
                    }
                    Ok(None) => {}
                    Err(message) => return Self::reject(context, message),
                }
            }
            let name = row.name.clone();
            let metadata = row.origins != Some(&origins)
                && !(row.origins.is_none() && origins == InheritedDeclarations::default());
            if !commands.is_empty() {
                let child = request.ast.descendant(&name, commands);
                let change = DescendantChange::stage(&id, &child, name, request, context)?;
                changes.push(change);
            }
            if metadata {
                let update = DescendantChange::Origins(id, Box::new(origins));
                context.publish_descendants(std::slice::from_ref(&update))?;
                changes.push(update);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, TableInfoRead},
        names::ColumnName,
        test_helpers::{apply_ownership_sql, child, foreign_schema, name},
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
        let leaf = context.get_table_impl(&name("d")).unwrap();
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
            context.get_table_impl(&name("d")).unwrap().checks().count(),
            0
        );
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
                    .get_table_impl(&key)
                    .unwrap()
                    .declared_columns()
                    .has_column(&b)
            );
            let unchanged = failed.get_table_impl(&key).unwrap();
            assert!(!unchanged.declared_columns().has_column(&b));
            assert!(unchanged.alter_statements().is_empty());
            assert!(
                changed
                    .get_table_impl(&key)
                    .unwrap()
                    .declared_columns()
                    .has_column(&b)
            );
        }
        Ok(())
    }
}
