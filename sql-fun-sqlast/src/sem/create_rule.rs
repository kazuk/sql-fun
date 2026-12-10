mod ast;

use crate::{
    context::BaseParseContext,
    names::{FullName, LocalName, TableName},
    sem::{
        ActivationMode, AnalysisError, AnalysisProblem, ColumnRename, ParseContext,
        SelectStatement, SemAst, SemScalarExpr, SourcePathWithSpan, ViewColumnLineage,
        problem::RuleProblem,
        traversal::{ColumnRenamer, RelationRenamer, SemanticVisitor, SemanticVisitorMut},
        view_write::WriteEvent,
    },
};

/// PostgreSQL rule identity: a rule name in one resolved relation's namespace.
#[derive(Debug, Clone)]
pub struct RuleIdentity {
    target: FullName,
    name: FullName,
    view: Option<crate::sem::ViewId>,
}
impl RuleIdentity {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if self.view.is_none() && &self.target == old.full_name() {
            self.target = new.full_name().clone();
        }
    }

    /// Construct from a resolved target and the logical local rule name.
    pub fn new(target: &FullName, name: &str) -> Self {
        Self {
            target: target.clone(),
            view: None,
            name: FullName::new(
                &target.catalog().cloned(),
                &target.schema().cloned(),
                &LocalName::from(name),
            ),
        }
    }
    pub(crate) fn bind(mut self, catalog: &impl crate::context::ViewInfoRead) -> Self {
        if self.view.is_none() {
            self.view = catalog
                .get_view_impl(&self.target)
                .map(crate::sem::ViewLike::id);
        }
        self
    }

    pub(crate) const fn view_id(&self) -> Option<crate::sem::ViewId> {
        self.view
    }

    pub(crate) fn current_target<'a>(
        &'a self,
        catalog: &'a impl crate::context::ViewInfoRead,
    ) -> Option<&'a FullName> {
        match self.view {
            Some(id) => Some(catalog.get_view_by_id(id)?.0),
            None => Some(&self.target),
        }
    }

    /// Relation name recorded when the rule identity was constructed.
    pub const fn target(&self) -> &FullName {
        &self.target
    }
    /// Qualified definition name; the target also participates in identity.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

impl PartialEq for RuleIdentity {
    fn eq(&self, other: &Self) -> bool {
        match (self.view, other.view) {
            (Some(left), Some(right)) => left == right && self.name.name() == other.name.name(),
            (None, None) => self.target == other.target && self.name == other.name,
            _ => false,
        }
    }
}

impl Eq for RuleIdentity {}

impl std::hash::Hash for RuleIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.view.hash(state);
        if self.view.is_some() {
            self.name.name().hash(state);
        } else {
            self.target.hash(state);
            self.name.hash(state);
        }
    }
}

impl std::fmt::Display for RuleIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} on {}", self.name, self.target)
    }
}

#[cfg(test)]
mod identity_display_tests {
    use crate::{names::FullName, sem::RuleIdentity};

    #[test]
    fn includes_relation_namespace_and_escaped_name() {
        let target: FullName = r#"public."line.items""#.parse().unwrap();
        let identity = RuleIdentity::new(&target, "rule\"name");
        assert_eq!(
            identity.to_string(),
            r#"public."rule""name" on public."line.items""#
        );
    }
}

/// Target-owned links to rule definitions in the effective context.
#[derive(Debug, Clone, Default)]
pub struct RuleReferences(Vec<RuleIdentity>);
impl RuleReferences {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for identity in &mut self.0 {
            identity.rename_relation(old, new);
        }
    }

    /// Exact linked definition identities, including any masked historical link.
    pub fn identities(&self) -> &[RuleIdentity] {
        &self.0
    }
    /// Currently effective analyzed definitions, in attachment order.
    /// Tombstones are excluded, and replacement uses the current definition.
    pub fn resolve<'a>(&self, context: &'a impl BaseParseContext) -> Vec<&'a CreateRule> {
        self.0
            .iter()
            .filter_map(|identity| context.rule(identity))
            .collect()
    }
    pub(crate) fn associate(&mut self, identity: &RuleIdentity) {
        if !self.0.contains(identity) {
            self.0.push(identity.clone());
        }
    }
    pub(crate) fn dissociate(&mut self, identity: &RuleIdentity) {
        self.0.retain(|existing| existing != identity);
    }
}

/// Operation to which a PostgreSQL rule applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleEvent {
    /// View read definition.
    Select,
    /// Insertion.
    Insert,
    /// Update.
    Update,
    /// Deletion.
    Delete,
}
impl RuleEvent {
    /// SELECT event.
    pub const fn select() -> Self {
        Self::Select
    }
    /// INSERT event.
    pub const fn insert() -> Self {
        Self::Insert
    }
    /// UPDATE event.
    pub const fn update() -> Self {
        Self::Update
    }
    /// DELETE event.
    pub const fn delete() -> Self {
        Self::Delete
    }

    pub(crate) const fn write_event(self) -> Option<WriteEvent> {
        match self {
            Self::Select => None,
            Self::Insert => Some(WriteEvent::insert()),
            Self::Update => Some(WriteEvent::update()),
            Self::Delete => Some(WriteEvent::delete()),
        }
    }
    pub(crate) fn permits_row(self, alias: &str) -> bool {
        matches!(
            (self, alias),
            (Self::Insert | Self::Update, "new") | (Self::Update | Self::Delete, "old")
        )
    }
}

/// Completed CREATE RULE semantics, independent of applying or executing it.
#[derive(Debug, Clone)]
pub struct CreateRule {
    activation: ActivationMode,
    identity: RuleIdentity,
    event: RuleEvent,
    replace: bool,
    instead: bool,
    predicate: Option<SemScalarExpr>,
    actions: Vec<SemAst>,
    dependencies: RuleDependencies,
    source: Option<SourcePathWithSpan>,
    select_lineage: Option<ViewColumnLineage>,
}
impl CreateRule {
    /// Effective PostgreSQL activation state.
    pub const fn activation(&self) -> ActivationMode {
        self.activation
    }

    pub(crate) const fn set_activation(&mut self, mode: ActivationMode) {
        self.activation = mode;
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.identity.view_id() {
            visitor.schema_view(id)?;
        } else {
            visitor.schema_relation_identity(self.target())?;
        }
        if let Some(predicate) = &self.predicate {
            predicate.visit(visitor)?;
        }
        for statement in &self.actions {
            statement.visit_references(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        if let Some(lineage) = &mut self.select_lineage
            && let Some(action) = self.actions.first()
            && let Some(query) = action.select_statement()
        {
            lineage.rename_column(rename, query)?;
        }
        self.walk(&mut ColumnRenamer::new(rename))?;
        self.retain_dependencies()
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.identity.rename_relation(old, new);
        self.walk(&mut RelationRenamer::new(old, new))?;
        self.retain_dependencies()
    }

    pub(crate) fn new(
        identity: &RuleIdentity,
        event: RuleEvent,
        replace: bool,
        instead: bool,
        predicate: &Option<SemScalarExpr>,
        actions: &[SemAst],
        context: &impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut definition = Self {
            activation: ActivationMode::default(),
            identity: identity.clone().bind(context),
            event,
            replace,
            instead,
            predicate: predicate.clone(),
            actions: actions.to_vec(),
            dependencies: RuleDependencies::default(),
            source: context.get_source_path_with_span().cloned(),
            select_lineage: None,
        };
        definition.retain_dependencies()?;
        Ok(definition)
    }
    pub(crate) fn replace_view_definition(
        context: &impl ParseContext,
        target: &FullName,
        query: &SelectStatement,
    ) -> Result<Option<Self>, AnalysisError> {
        let identity = RuleIdentity::new(target, "_RETURN");
        if context.rule(&identity).is_none() {
            return Ok(None);
        }
        Self::new(
            &identity,
            RuleEvent::select(),
            true,
            true,
            &None,
            &[SemAst::select(query)],
            context,
        )
        .map(Some)
    }
    pub(crate) fn retain_select_lineage(&mut self, lineage: &ViewColumnLineage) {
        self.select_lineage = Some(lineage.clone());
    }
    /// Registered object identity.
    pub const fn identity(&self) -> &RuleIdentity {
        &self.identity
    }
    /// Owning view binding, when the rule is declared on a view.
    pub const fn view_target(&self) -> Option<crate::sem::ViewId> {
        self.identity.view_id()
    }

    /// Name in the rule's registration namespace.
    pub const fn target(&self) -> &FullName {
        self.identity.target()
    }
    /// Rule event.
    pub const fn event(&self) -> RuleEvent {
        self.event
    }
    /// Whether OR REPLACE was requested.
    pub const fn replaces(&self) -> bool {
        self.replace
    }
    /// Whether actions replace the triggering operation (otherwise ALSO).
    pub const fn instead(&self) -> bool {
        self.instead
    }
    /// Analyzed condition, absent for an unconditional rule.
    pub const fn predicate(&self) -> Option<&SemScalarExpr> {
        self.predicate.as_ref()
    }
    /// Analyzed actions in source order. An empty slice means DO NOTHING.
    pub fn actions(&self) -> &[SemAst] {
        &self.actions
    }
    /// Bound dependencies without repeating name lookup.
    pub const fn dependencies(&self) -> &RuleDependencies {
        &self.dependencies
    }
    /// Source location, when provided by the caller.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
    pub(crate) const fn replaces_unconditionally(&self) -> bool {
        self.instead && self.predicate.is_none()
    }
    // PostgreSQL checks INSERT rule product queries and the presence of UPDATE
    // rules on explicit rule/trigger paths. DO NOTHING produces no action query.
    pub(crate) fn blocks_insert_on_conflict(&self) -> bool {
        self.event == RuleEvent::update()
            || (self.event == RuleEvent::insert() && !self.actions.is_empty())
    }
    pub(crate) fn has_returning(&self) -> bool {
        self.actions
            .iter()
            .filter_map(SemAst::rule_returning)
            .any(|columns| !columns.is_empty())
    }
    fn retain_dependencies(&mut self) -> Result<(), AnalysisError> {
        let mut dependencies = RuleDependencies::default();
        self.walk(&mut dependencies)?;
        self.dependencies = dependencies;
        Ok(())
    }
}

#[cfg(test)]
mod test_retains_bound_actions_and_dependencies {
    use crate::{
        names::FullName,
        test_helpers::{rule as test_helpers, statements},
    };

    #[test]
    fn retains_bound_actions_and_dependencies() -> testresult::TestResult {
        let mut context = test_helpers::catalog();
        let statement = statements::resolve_postgres(
            "CREATE RULE r AS ON UPDATE TO items DO (SELECT OLD.id; INSERT INTO sink VALUES(NEW.id))",
            &mut context,
        )?;
        let rule = statement.rule().unwrap();
        let query = rule.actions()[0].select_statement().unwrap();
        let reference = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap()
            .table_column_reference()
            .unwrap();
        assert_eq!(
            reference.relation(),
            &FullName::with_schema("public", "items")
        );
        assert_eq!(reference.alias().as_str(), "old");
        assert!(
            rule.dependencies()
                .relations()
                .contains(&FullName::with_schema("public", "sink"))
        );
        Ok(())
    }

    #[test]
    fn retains_nested_cte_write_dependencies() -> testresult::TestResult {
        let mut context = test_helpers::catalog();
        let statement = statements::resolve_postgres(
            "CREATE RULE r AS ON UPDATE TO items DO WITH x AS (INSERT INTO sink VALUES(1) RETURNING id) SELECT id FROM x",
            &mut context,
        )?;
        assert!(
            statement
                .rule()
                .unwrap()
                .dependencies()
                .relations()
                .contains(&FullName::with_schema("public", "sink"))
        );
        Ok(())
    }
}

impl CreateRule {
    pub(crate) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(id) = self.identity.view_id() {
            visitor.view_identity(id);
        } else {
            visitor.relation_identity(self.identity.target());
        }
        if let Some(predicate) = &mut self.predicate {
            predicate.walk(visitor)?;
        }
        for action in &mut self.actions {
            action.walk_nested_command(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn apply<C: ParseContext>(&self, mut context: C) -> Result<C, AnalysisError> {
        if !self.replace && context.rule(&self.identity).is_some() {
            context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::duplicate(
                &self.identity,
            )))?;
            return Ok(context);
        }
        let target = if let Some(id) = self.identity.view_id() {
            let Some((target, _)) = context.get_view_by_id(id) else {
                context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::target(
                    self.target(),
                )))?;
                return Ok(context);
            };
            target.clone()
        } else {
            if context.get_table_impl(self.target()).is_none() {
                context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::target(
                    self.target(),
                )))?;
                return Ok(context);
            }
            self.target().clone()
        };
        let mut context = context.associate_rule(&target, &self.identity)?;
        let context = if self.event == RuleEvent::select() {
            let Some(id) = self.identity.view_id() else {
                return AnalysisError::raise_unexpected_none("SELECT rule owning view");
            };
            let Some((_, view)) = context.get_view_by_id(id) else {
                context.report_analysis_problem(AnalysisProblem::rule(&RuleProblem::target(
                    &target,
                )))?;
                return Ok(context);
            };
            let query = self.actions[0]
                .select_statement()
                .expect("validated SELECT rule action");
            let view = view
                .with_rule_query(query)
                .expect("validated ordinary view");
            let view = if let Some(lineage) = &self.select_lineage {
                view.with_column_lineage(lineage)
            } else {
                view
            };
            let context = context.apply_create_view(&view)?;
            context.associate_rule(&target, &self.identity)?
        } else {
            context
        };
        let mut definition = self.clone();
        if let Some(existing) = context.rule(&self.identity) {
            definition.set_activation(existing.activation());
        }
        context.register_rule(&definition)
    }
}

#[cfg(test)]
mod test_replacement_updates_links_without_duplicates_and_rejected_analysis_preserves_parent {
    use crate::{
        context::{BaseParseContext, ParseContext, RuleInfoRead},
        names::{FullName, ViewName as NamesViewName},
        sem::RuleIdentity,
        test_helpers::{rule as test_helpers, statements},
    };

    #[test]
    fn replacement_updates_links_without_duplicates_and_rejected_analysis_preserves_parent()
    -> testresult::TestResult {
        let root = test_helpers::catalog().freeze();
        let parent = test_helpers::apply(
            "CREATE RULE r AS ON INSERT TO item_view DO INSTEAD NOTHING",
            test_helpers::layer(&root),
        )?
        .freeze();
        let identity = RuleIdentity::new(&FullName::with_schema("public", "item_view"), "r");
        let mut child = test_helpers::layer(&parent);
        assert!(
            statements::resolve_postgres(
                "CREATE OR REPLACE RULE r AS ON INSERT TO item_view DO SELECT OLD.id",
                &mut child
            )
            .is_ok_and(|ast| matches!(ast, crate::sem::SemAst::UnresolvedStatement))
        );
        assert!(child.rule(&identity).unwrap().instead());
        assert!(
            test_helpers::apply(
                "CREATE RULE r AS ON INSERT TO item_view DO NOTHING",
                test_helpers::layer(&parent)
            )
            .is_ok_and(|context| !context.problems().is_empty())
        );
        let child = test_helpers::apply(
            "CREATE OR REPLACE RULE r AS ON INSERT TO item_view DO SELECT NEW.id",
            test_helpers::layer(&parent),
        )?;
        let view = child
            .get_view(&NamesViewName::from_full_name(identity.target()))
            .unwrap();
        let active = view.rules().unwrap().resolve(&child);
        assert_eq!(active.len(), 1);
        assert!(!active[0].instead());
        assert!(std::ptr::eq(active[0], child.rule(&identity).unwrap()));
        assert!(parent.rule(&identity).unwrap().instead());
        Ok(())
    }

    #[test]
    fn select_rule_replacement_updates_the_target_query() -> testresult::TestResult {
        let root = test_helpers::catalog().freeze();
        let context = test_helpers::apply(
            r#"CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO item_view DO INSTEAD SELECT id FROM sink"#,
            test_helpers::layer(&root),
        )?;
        let identity = RuleIdentity::new(&FullName::with_schema("public", "item_view"), "_RETURN");
        assert_eq!(
            context
                .get_view(&crate::names::ViewName::from_full_name(identity.target()))
                .unwrap()
                .rules()
                .unwrap()
                .resolve(&context)
                .len(),
            1
        );
        assert!(
            context
                .rule(&identity)
                .unwrap()
                .dependencies()
                .relations()
                .contains(&FullName::with_schema("public", "sink")),
            "{:?}",
            context.rule(&identity).unwrap()
        );
        Ok(())
    }
}

/// Catalog dependencies retained by an analyzed rule.
#[derive(Debug, Clone, Default)]
pub struct RuleDependencies {
    relations: Vec<FullName>,
    views: Vec<crate::sem::ViewId>,
    functions: Vec<FullName>,
    types: Vec<FullName>,
}
impl RuleDependencies {
    /// Resolved relation identities.
    pub fn relations(&self) -> &[FullName] {
        &self.relations
    }
    /// Bound views referenced by the definition.
    pub fn views(&self) -> &[crate::sem::ViewId] {
        &self.views
    }
    /// Bound function identities.
    pub fn functions(&self) -> &[FullName] {
        &self.functions
    }
    /// Bound expression types.
    pub fn types(&self) -> &[FullName] {
        &self.types
    }
}
impl SemanticVisitorMut for RuleDependencies {
    fn view_identity(&mut self, id: crate::sem::ViewId) {
        if !self.views.contains(&id) {
            self.views.push(id);
        }
    }

    fn relation_identity(&mut self, name: &FullName) {
        if !self.relations.contains(name) {
            self.relations.push(name.clone());
        }
    }
    fn expression(&mut self, expression: &mut SemScalarExpr) -> Result<(), AnalysisError> {
        if let Some(name) = expression.function_dependency()
            && !self.functions.contains(name)
        {
            self.functions.push(name.clone());
        }
        if let Some(ty) = expression.get_type()
            && !ty.is_dynamic()
            && !self.types.contains(
                ty.full_name()
                    .expect("owned expression types are excluded above"),
            )
        {
            self.types.push(
                ty.full_name()
                    .expect("owned expression types are excluded above")
                    .clone(),
            );
        }
        Ok(())
    }
}
