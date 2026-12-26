mod ast;

use crate::{
    context::dependency::DependencyIdentity,
    names::{FullName, LocalName, TableName},
    sem::{
        ActivationMode, AnalysisError, AnalysisProblem, ColumnRename, ParseContext,
        SelectStatement, SemAst, SemScalarExpr, SemanticVisitor, SemanticVisitorMut,
        SourcePathWithSpan, TableId, TypeReference, ViewColumnLineage, ViewId,
        problem::RuleProblem,
        traversal::{ColumnRenamer, RelationRenamer},
        view_write::WriteEvent,
    },
};

/// PostgreSQL rule identity: a rule name in one resolved relation's namespace.
#[derive(Debug, Clone)]
pub struct RuleIdentity {
    target: RuleTarget,
    name: FullName,
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum RuleTarget {
    Named(FullName),
    Table(TableId),
    View(ViewId),
}

impl RuleIdentity {
    /// Construct from a resolved target and the logical local rule name.
    pub fn new(target: &FullName, name: &str) -> Self {
        Self {
            target: RuleTarget::Named(target.clone()),
            name: FullName::new(
                &target.catalog().cloned(),
                &target.schema().cloned(),
                &LocalName::from(name),
            ),
        }
    }
    pub(crate) fn bind(self, context: &impl ParseContext) -> Self {
        self.bind_in_catalog(context)
    }

    pub(crate) fn with_bound_view(mut self, id: ViewId) -> Self {
        self.target = RuleTarget::View(id);
        self
    }

    pub(crate) fn with_bound_table(mut self, id: TableId) -> Self {
        self.target = RuleTarget::Table(id);
        self
    }

    pub(crate) const fn dependency_owner(&self) -> Option<DependencyIdentity> {
        match self.target {
            RuleTarget::Table(id) => Some(DependencyIdentity::table(id)),
            RuleTarget::View(id) => Some(DependencyIdentity::view(id)),
            RuleTarget::Named(_) => None,
        }
    }

    pub(crate) const fn view_id(&self) -> Option<ViewId> {
        if let RuleTarget::View(id) = self.target {
            Some(id)
        } else {
            None
        }
    }

    /// Owning table identity, when the rule is declared on a table.
    pub const fn table_id(&self) -> Option<TableId> {
        if let RuleTarget::Table(id) = self.target {
            Some(id)
        } else {
            None
        }
    }

    /// Requested target before catalog binding.
    pub const fn target(&self) -> Option<&FullName> {
        if let RuleTarget::Named(name) = &self.target {
            Some(name)
        } else {
            None
        }
    }

    pub(crate) fn diagnostic_identity(
        &self,
        context: &impl ParseContext,
    ) -> sql_fun_core::analysis_problem::RuleIdentity {
        if let Some(target) = self.current_target(context) {
            sql_fun_core::analysis_problem::RuleIdentity::new(&format!(
                "{} on {target}",
                self.name()
            ))
        } else {
            self.into()
        }
    }

    /// Qualified definition name; the target also participates in identity.
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

impl PartialEq for RuleIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target && self.name.name() == other.name.name()
    }
}

impl Eq for RuleIdentity {}

impl std::hash::Hash for RuleIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.target.hash(state);
        self.name.name().hash(state);
    }
}

impl std::fmt::Display for RuleIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)?;
        if let Some(target) = self.target() {
            write!(f, " on {target}")?;
        }
        Ok(())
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
    /// Exact linked definition identities, including any masked historical link.
    pub fn identities(&self) -> &[RuleIdentity] {
        &self.0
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
            if let Some(id) = self.identity.table_id() {
                visitor.schema_table(id)?;
            } else if let Some(target) = self.identity.target() {
                visitor.schema_relation_identity(target)?;
            }
        }
        self.visit_body_references(visitor)
    }

    pub(crate) fn visit_body_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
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
    pub(crate) fn for_registration(&self, identity: RuleIdentity) -> Self {
        Self {
            identity,
            ..self.clone()
        }
    }
    /// Registered object identity.
    pub const fn identity(&self) -> &RuleIdentity {
        &self.identity
    }
    /// Owning view binding, when the rule is declared on a view.
    pub const fn view_target(&self) -> Option<ViewId> {
        self.identity.view_id()
    }

    /// Name in the rule's registration namespace.
    pub fn target<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        self.identity.current_target(context)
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
    use crate::{names::FullName, test_helpers};

    #[test]
    fn retains_bound_actions_and_dependencies() -> testresult::TestResult {
        let mut context = test_helpers::rule_catalog();
        let statement = test_helpers::resolve_postgres(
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
            reference.relation(&context),
            Some(&FullName::with_schema("public", "items"))
        );
        assert_eq!(reference.alias().as_str(), "old");
        assert!(
            rule.dependencies().tables().contains(
                &crate::context::TableInfoRead::get_table_impl(
                    &context,
                    &FullName::with_schema("public", "sink")
                )
                .unwrap()
                .id()
            )
        );
        Ok(())
    }

    #[test]
    fn retains_nested_cte_write_dependencies() -> testresult::TestResult {
        let mut context = test_helpers::rule_catalog();
        let statement = test_helpers::resolve_postgres(
            "CREATE RULE r AS ON UPDATE TO items DO WITH x AS (INSERT INTO sink VALUES(1) RETURNING id) SELECT id FROM x",
            &mut context,
        )?;
        assert!(
            statement.rule().unwrap().dependencies().tables().contains(
                &crate::context::TableInfoRead::get_table_impl(
                    &context,
                    &FullName::with_schema("public", "sink")
                )
                .unwrap()
                .id()
            )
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
        } else if let Some(id) = self.identity.table_id() {
            visitor.table_identity(id);
        } else if let Some(target) = self.identity.target() {
            visitor.relation_identity(target);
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
                self.identity.diagnostic_identity(&context),
            )))?;
            return Ok(context);
        }
        let Some(target) = self.target(&context).cloned() else {
            return AnalysisError::raise_unexpected_none("bound rule target");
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
        test_helpers,
    };

    #[test]
    fn replacement_updates_links_without_duplicates_and_rejected_analysis_preserves_parent()
    -> testresult::TestResult {
        let root = test_helpers::rule_catalog().freeze();
        let parent = test_helpers::rule_apply(
            "CREATE RULE r AS ON INSERT TO item_view DO INSTEAD NOTHING",
            test_helpers::layer(&root),
        )?
        .freeze();
        let identity = RuleIdentity::new(&FullName::with_schema("public", "item_view"), "r");
        let mut child = test_helpers::layer(&parent);
        assert!(
            test_helpers::resolve_postgres(
                "CREATE OR REPLACE RULE r AS ON INSERT TO item_view DO SELECT OLD.id",
                &mut child
            )
            .is_ok_and(|ast| matches!(ast, crate::sem::SemAst::UnresolvedStatement))
        );
        assert!(child.rule(&identity).unwrap().instead());
        assert!(
            test_helpers::rule_apply(
                "CREATE RULE r AS ON INSERT TO item_view DO NOTHING",
                test_helpers::layer(&parent)
            )
            .is_ok_and(|context| !context.problems().is_empty())
        );
        let child = test_helpers::rule_apply(
            "CREATE OR REPLACE RULE r AS ON INSERT TO item_view DO SELECT NEW.id",
            test_helpers::layer(&parent),
        )?;
        let view = child
            .get_view(&NamesViewName::from_full_name(
                identity.current_target(&child).unwrap(),
            ))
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
        let root = test_helpers::rule_catalog().freeze();
        let context = test_helpers::rule_apply(
            r#"CREATE OR REPLACE RULE "_RETURN" AS ON SELECT TO item_view DO INSTEAD SELECT id FROM sink"#,
            test_helpers::layer(&root),
        )?;
        let identity = RuleIdentity::new(&FullName::with_schema("public", "item_view"), "_RETURN");
        assert_eq!(
            context
                .get_view(&crate::names::ViewName::from_full_name(
                    identity.current_target(&context).unwrap()
                ))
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
                .tables()
                .contains(
                    &crate::context::TableInfoRead::get_table_impl(
                        &context,
                        &FullName::with_schema("public", "sink")
                    )
                    .unwrap()
                    .id()
                ),
            "{:?}",
            context.rule(&identity).unwrap()
        );
        Ok(())
    }
}

/// Catalog dependencies retained by an analyzed rule.
#[derive(Debug, Clone, Default)]
pub struct RuleDependencies {
    tables: Vec<TableId>,
    relations: Vec<FullName>,
    views: Vec<ViewId>,
    functions: Vec<FullName>,
    types: Vec<TypeReference>,
}
impl RuleDependencies {
    /// Resolved relation identities.
    pub fn relations(&self) -> &[FullName] {
        &self.relations
    }
    /// Bound views referenced by the definition.
    pub fn views(&self) -> &[ViewId] {
        &self.views
    }
    /// Bound tables referenced by the rule.
    pub fn tables(&self) -> &[TableId] {
        &self.tables
    }

    /// Bound function identities.
    pub fn functions(&self) -> &[FullName] {
        &self.functions
    }
    /// Bound expression types.
    pub fn types(&self) -> &[TypeReference] {
        &self.types
    }
}
impl SemanticVisitorMut for RuleDependencies {
    fn table_identity(&mut self, id: TableId) {
        if !self.tables.contains(&id) {
            self.tables.push(id);
        }
    }

    fn view_identity(&mut self, id: ViewId) {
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
            && !self.types.contains(&ty)
        {
            self.types.push(ty);
        }
        Ok(())
    }
}
