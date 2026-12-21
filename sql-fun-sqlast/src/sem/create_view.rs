mod ddl;
use crate::sem::traversal::SemanticVisitor;
use crate::{
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterView, AnalysisError, AnalysisProblem, ColumnRename, IndexStorageChange,
        ObjectPrivilegeDeclaration, OwnerSpecification, ParseContext, ResultColumnCollection,
        RuleIdentity, RuleReferences, ScalarConstExpr, SelectStatement, SemScalarExpr,
        SourcePathWithSpan, TriggerReferences, ViewCheckOption, ViewColumnLineage, ViewOption,
        create_table::ColumnDefinition,
        problem::ViewProblem,
        traversal::{ColumnRenamer, RelationRenamer, SemanticVisitorMut},
        view_write::automatic_view_source,
    },
};

/// Analyzed CREATE VIEW statement.
#[derive(Debug, Clone)]
pub struct CreateView {
    temporary: bool,
    if_not_exists: bool,
    replace: bool,

    name: FullName,
    creation_location: Option<SourcePathWithSpan>,
    query: SelectStatement,
    lineage: ViewColumnLineage,
    options: Vec<ViewOption>,
    check_option: ViewCheckOption,
    defaults: Vec<(ColumnName, SemScalarExpr)>,
    triggers: TriggerReferences,
    rules: RuleReferences,
    alter_statements: Vec<AlterView>,
    owner: Option<OwnerSpecification>,
    materialized: bool,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

impl CreateView {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.query().visit(visitor)
    }

    /// Source location of the CREATE statement that established the current definition.
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    /// Retained ALTER statements in application order.
    pub fn alter_statements(&self) -> &[AlterView] {
        &self.alter_statements
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    pub(crate) fn relocate(&mut self, name: &FullName) {
        self.name.clone_from(name);
    }

    pub(crate) fn rename_output(&mut self, rename: &ColumnRename) {
        self.query.rename_view_output(rename);
        for (name, _) in &mut self.defaults {
            rename.rename_name(name);
        }
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.rename_column_with(rename, &mut ColumnRenamer::new(rename))
    }
    pub(crate) fn rename_column_with(
        &mut self,
        rename: &ColumnRename,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.lineage.rename_column(rename, &self.query)?;
        self.query.walk(visitor)?;
        for (_, value) in &mut self.defaults {
            value.walk(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        self.query.walk(&mut visitor)?;
        for (_, value) in &mut self.defaults {
            value.walk(&mut visitor)?;
        }
        Ok(())
    }

    /// View options from its defining declaration.
    pub fn options(&self) -> &[ViewOption] {
        &self.options
    }
    /// Declared CHECK OPTION.
    pub const fn check_option(&self) -> ViewCheckOption {
        self.check_option
    }
    pub(crate) fn with_options(mut self, options: &[ViewOption], check: ViewCheckOption) -> Self {
        self.options = options.to_vec();
        self.check_option = check;
        self
    }
    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.query.walk(visitor)
    }
    pub(crate) fn column_defaults(&self) -> &[(ColumnName, SemScalarExpr)] {
        &self.defaults
    }

    /// The resolved defining query.
    pub const fn query(&self) -> &SelectStatement {
        &self.query
    }
    /// Proven output-column lineage, independent of writability policy.
    pub const fn column_lineage(&self) -> &ViewColumnLineage {
        &self.lineage
    }
    pub(crate) fn with_column_lineage(mut self, lineage: &ViewColumnLineage) -> Self {
        self.lineage = lineage.clone();
        self
    }
    /// The standalone default currently declared for this view column.
    #[must_use]
    pub fn column_default(&self, column: &ColumnName) -> Option<&SemScalarExpr> {
        self.defaults
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, value)| value)
    }

    pub(crate) fn apply_column_default(&self, column: &mut ColumnDefinition) {
        if let Some(name) = column.name().as_ref()
            && let Some(value) = self.column_default(name)
        {
            column.replace_view_default(&self.name, value);
        }
    }
    pub(crate) fn change_column_default(
        &mut self,
        name: &ColumnName,
        value: Option<&SemScalarExpr>,
    ) -> Result<(), ViewProblem> {
        if !self.query.has_column(name) {
            return Err(ViewProblem::unknown_default_column(
                &self.name,
                name.as_str(),
            ));
        }
        self.remove_column_default(name);
        if let Some(value) = value {
            self.defaults.push((name.clone(), value.clone()));
        }
        Ok(())
    }
    pub(crate) fn remove_column_default(&mut self, column: &ColumnName) {
        self.defaults.retain(|(existing, _)| existing != column);
    }

    pub(crate) const fn temporary(&self) -> bool {
        self.temporary
    }
    pub(crate) const fn with_temporary(mut self, value: bool) -> Self {
        self.temporary = value;
        self
    }

    pub(crate) const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }
    pub(crate) const fn replace(&self) -> bool {
        self.replace
    }
    pub(crate) const fn with_replace(mut self, value: bool) -> Self {
        self.replace = value;
        self
    }
    pub(crate) fn replace_rule_query(&mut self, query: &SelectStatement) {
        self.query = query.clone();
        self.lineage = ViewColumnLineage::from_query(query);
    }
    pub(crate) fn retain_relation_state(&mut self, previous: &Self) {
        self.privilege_declarations
            .clone_from(&previous.privilege_declarations);
        self.triggers = previous.triggers.clone();
        self.rules = previous.rules.clone();
        self.defaults = previous.defaults.clone();
        self.owner = previous.owner.clone();
        self.alter_statements = previous.alter_statements.clone();
    }
    pub(crate) fn retain_rule_references(&mut self, references: &RuleReferences) {
        self.rules = references.clone();
    }
    /// Rule links owned by this relation; resolve against the effective context.
    pub const fn rules(&self) -> &RuleReferences {
        &self.rules
    }
    pub(crate) fn associate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.associate(identity);
    }
    pub(crate) fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.dissociate(identity);
    }

    /// Retained ownership; None means no ownership information was supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    /// Fully qualified trigger references associated with this relation.
    pub const fn triggers(&self) -> &TriggerReferences {
        &self.triggers
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        self.triggers.associate(name);
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        self.triggers.dissociate(name);
    }

    pub(crate) fn result_columns(&self) -> &ResultColumnCollection {
        self.query.result_columns()
    }

    /// create instance
    #[must_use]
    pub fn new(
        name: &FullName,
        query: &SelectStatement,
        alter_statements: &[AlterView],
        owner: &Option<String>,
        materialized: bool,
    ) -> Self {
        Self {
            temporary: false,
            if_not_exists: false,
            replace: false,
            name: name.clone(),
            creation_location: None,
            triggers: TriggerReferences::default(),
            rules: RuleReferences::default(),
            query: query.clone(),
            lineage: ViewColumnLineage::from_query(query),
            defaults: Vec::new(),
            options: Vec::new(),
            check_option: ViewCheckOption::none(),
            alter_statements: alter_statements.to_owned(),
            owner: owner.as_deref().map(OwnerSpecification::named),
            privilege_declarations: Vec::new(),
            materialized,
        }
    }

    /// name of view
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// get result set column
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<ColumnDefinition> {
        self.query.get_result_column_def(column_name)
    }

    /// test column existing
    #[must_use]
    pub fn has_column(&self, column: &ColumnName) -> bool {
        self.query.has_column(column)
    }

    /// Apply a validated `ALTER VIEW` statement.
    /// Rejected changes leave the view unchanged.
    pub fn apply_alter(
        &mut self,
        _context: &mut impl ParseContext,
        alter_view: &AlterView,
    ) -> Result<bool, AnalysisError> {
        if !alter_view.can_apply() {
            return Ok(false);
        }
        self.alter_statements.push(alter_view.clone());

        for command in alter_view.commands() {
            command.apply_to_view(self);
        }

        Ok(true)
    }

    /// view is materialized
    #[must_use]
    pub const fn is_materialized(&self) -> bool {
        self.materialized
    }
}

impl CreateView {
    pub(crate) fn validate_options(
        &self,
        context: &mut impl ParseContext,
        change: &IndexStorageChange,
    ) -> Result<bool, AnalysisError> {
        let mut seen = std::collections::HashSet::new();
        for parameter in change.parameters() {
            let value = parameter.value().map(str::to_ascii_lowercase);
            let valid = if change.is_reset() {
                value.is_none()
            } else if parameter.namespace().is_some() || !seen.insert(parameter.name()) {
                false
            } else {
                match parameter.name() {
                    "security_barrier" | "security_invoker" => {
                        value.as_deref().is_none_or(|value| {
                            !value.is_empty()
                                && value != "o"
                                && ["true", "false", "yes", "no", "on", "off", "1", "0"]
                                    .iter()
                                    .any(|word| word.starts_with(value))
                        })
                    }
                    "check_option" => {
                        matches!(value.as_deref(), Some("local" | "cascaded"))
                            && automatic_view_source(context, self.query())?.is_some()
                    }
                    _ => false,
                }
            };
            if !valid {
                context.report_analysis_problem(AnalysisProblem::view(
                    &ViewProblem::invalid_alter(),
                ))?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn apply_options(&mut self, change: &IndexStorageChange) {
        for parameter in change.parameters() {
            self.options.retain(|option| {
                option.name() != parameter.name() || option.namespace() != parameter.namespace()
            });
            if parameter.name() == "check_option" && parameter.namespace().is_none() {
                self.check_option = if change.is_reset() {
                    ViewCheckOption::none()
                } else if parameter
                    .value()
                    .is_some_and(|v| v.eq_ignore_ascii_case("local"))
                {
                    ViewCheckOption::local()
                } else {
                    ViewCheckOption::cascaded()
                };
            }
            if !change.is_reset() {
                let value = parameter
                    .value()
                    .map(|v| SemScalarExpr::literal(&ScalarConstExpr::string(v)));
                self.options
                    .push(ViewOption::new(None, parameter.name(), value.as_ref()));
            }
        }
    }
}
