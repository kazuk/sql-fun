use std::sync::atomic::{AtomicU64, Ordering};

use ::sql_fun_core::analysis_problem::ViewProblem;

use crate::{
    catalog_objects::TablespaceId,
    context::{ParseContext, dependency::DependencyIdentity},
    names::{ColumnName, FullName, TableName},
    sem::{
        AlterObjSubCommand, AlterView, AnalysisError, AnalysisProblem, ColumnDefinition,
        ColumnRename, ColumnRenamer, CreateRule, CreateTableAs, CreateView, IndexStorageChange,
        Kind, ObjectPrivilegeDeclaration, OwnerSpecification, RelationRenamer, ReplicaIdentity,
        ResultColumnCollection, RuleIdentity, RuleReferences, ScalarConstExpr, SelectStatement,
        SemAst, SemScalarExpr, SemanticVisitorMut, SourcePathWithSpan, TablespaceReference,
        TriggerReferences, ViewCheckOption, ViewColumnLineage, ViewOption, automatic_view_source,
    },
};

/// Identity of a logical view within an in-memory catalog lineage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ViewId(u64);

impl ViewId {
    #[cfg(test)]
    pub(crate) const fn for_test(value: u64) -> Self {
        Self(value)
    }

    pub(crate) const fn storage_id(self) -> u64 {
        self.0
    }
    fn allocate() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("view identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Self(current),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Installed ordinary or materialized view.
#[derive(Debug, Clone)]
pub struct View {
    id: ViewId,
    definition: ViewDefinition,
    resolved_tablespace: Option<TablespaceId>,
}

#[derive(Debug, Clone)]
enum ViewDefinition {
    View(Box<OrdinaryView>),
    MaterializedView(Box<MaterializedView>),
}

#[derive(Debug, Clone)]
struct OrdinaryView {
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
    // Public DTO conversions can retain a declared kind distinct from the variant.
    materialized: bool,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

impl OrdinaryView {
    fn from_create(dto: &CreateView) -> Self {
        Self {
            temporary: dto.temporary(),
            if_not_exists: dto.if_not_exists(),
            replace: dto.replace(),
            name: dto.name().clone(),
            creation_location: dto.creation_location().cloned(),
            query: dto.query().clone(),
            lineage: dto.column_lineage().clone(),
            options: dto.options().to_vec(),
            check_option: dto.check_option(),
            defaults: Vec::new(),
            triggers: TriggerReferences::default(),
            rules: RuleReferences::default(),
            alter_statements: Vec::new(),
            owner: None,
            materialized: dto.is_materialized(),
            privilege_declarations: Vec::new(),
        }
    }

    const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    fn alter_statements(&self) -> &[AlterView] {
        &self.alter_statements
    }

    fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    fn relocate(&mut self, name: &FullName) {
        self.name.clone_from(name);
    }

    fn rename_output(&mut self, rename: &ColumnRename) {
        self.query.rename_view_output(rename);
        for (name, _) in &mut self.defaults {
            rename.rename_name(name);
        }
    }

    fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.rename_column_with(rename, &mut ColumnRenamer::new(rename))
    }

    fn rename_column_with(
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

    fn rename_relation(&mut self, old: &TableName, new: &TableName) -> Result<(), AnalysisError> {
        let mut visitor = RelationRenamer::new(old, new);
        self.query.walk(&mut visitor)?;
        for (_, value) in &mut self.defaults {
            value.walk(&mut visitor)?;
        }
        Ok(())
    }

    fn options(&self) -> &[ViewOption] {
        &self.options
    }

    const fn check_option(&self) -> ViewCheckOption {
        self.check_option
    }

    fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.query.walk(visitor)
    }

    fn column_defaults(&self) -> &[(ColumnName, SemScalarExpr)] {
        &self.defaults
    }

    const fn query(&self) -> &SelectStatement {
        &self.query
    }

    const fn column_lineage(&self) -> &ViewColumnLineage {
        &self.lineage
    }

    fn column_default(&self, column: &ColumnName) -> Option<&SemScalarExpr> {
        self.defaults
            .iter()
            .find(|(name, _)| name == column)
            .map(|(_, value)| value)
    }

    fn apply_column_default(&self, column: &mut ColumnDefinition) {
        if let Some(name) = column.name().as_ref()
            && let Some(value) = self.column_default(name)
        {
            column.replace_view_default(&self.name, value);
        }
    }

    fn change_column_default(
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

    fn remove_column_default(&mut self, column: &ColumnName) {
        self.defaults.retain(|(existing, _)| existing != column);
    }

    const fn temporary(&self) -> bool {
        self.temporary
    }

    const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }

    fn retain_relation_state(&mut self, previous: &Self) {
        self.privilege_declarations
            .clone_from(&previous.privilege_declarations);
        self.triggers = previous.triggers.clone();
        self.rules = previous.rules.clone();
        self.defaults = previous.defaults.clone();
        self.owner = previous.owner.clone();
        self.alter_statements = previous.alter_statements.clone();
    }

    const fn rules(&self) -> &RuleReferences {
        &self.rules
    }

    fn associate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.associate(identity);
    }

    fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        self.rules.dissociate(identity);
    }

    const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    const fn triggers(&self) -> &TriggerReferences {
        &self.triggers
    }

    fn associate_trigger(&mut self, name: &FullName) {
        self.triggers.associate(name);
    }

    fn dissociate_trigger(&mut self, name: &FullName) {
        self.triggers.dissociate(name);
    }

    fn result_columns(&self) -> &ResultColumnCollection {
        self.query.result_columns()
    }

    const fn name(&self) -> &FullName {
        &self.name
    }

    fn get_column_def(&self, column_name: &ColumnName) -> Option<ColumnDefinition> {
        self.query.get_result_column_def(column_name)
    }

    fn has_column(&self, column: &ColumnName) -> bool {
        self.query.has_column(column)
    }

    fn apply_alter(
        &mut self,
        _context: &mut impl ParseContext,
        alter_view: &AlterView,
    ) -> Result<bool, AnalysisError> {
        if !alter_view.can_apply() {
            return Ok(false);
        }
        self.alter_statements.push(alter_view.clone());

        for command in alter_view.commands() {
            self.apply_to_view(command);
        }

        Ok(true)
    }

    const fn is_materialized(&self) -> bool {
        self.materialized
    }

    fn apply_options(&mut self, change: &IndexStorageChange) {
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

    fn apply_to_view(&mut self, command: &AlterObjSubCommand) {
        match command {
            AlterObjSubCommand::RenameTo(destination) => self.relocate(destination.full_name()),
            AlterObjSubCommand::RenameColumn(rename) => self.rename_output(rename),
            AlterObjSubCommand::Storage(change) => self.apply_options(change),
            AlterObjSubCommand::ChangeOwner(owner) => self.change_owner(owner),
            AlterObjSubCommand::SetColumnDefault(name, value) => self
                .change_column_default(name, Some(value))
                .expect("validated default column"),
            AlterObjSubCommand::DropColumnDefault(name) => self
                .change_column_default(name, None)
                .expect("validated default column"),
            _ => todo!(),
        }
    }
}

#[derive(Clone)]
struct MaterializedView {
    if_not_exists: bool,
    name: FullName,
    query: Box<SemAst>,
    // A CREATE TABLE AS DTO can also be passed to the public conversion.
    obj_type: Kind,
    access_method: Option<String>,
    tablespace: Option<String>,
    // The creation-time reference remains distinct from the effective tablespace.
    resolved_tablespace: Option<TablespaceReference>,
    creation_location: Option<SourcePathWithSpan>,
    alter_statements: Vec<AlterView>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    clustered_on: Option<String>,
    replica_identity: ReplicaIdentity,
    owner: Option<OwnerSpecification>,
}

// Include the retained declaration metadata in the existing debug representation.
impl std::fmt::Debug for MaterializedView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterializedView")
            .field("if_not_exists", &self.if_not_exists)
            .field("name", &self.name)
            .field("query", &self.query)
            .field("obj_type", &self.obj_type)
            .field("access_method", &self.access_method)
            .field("tablespace", &self.tablespace)
            .field("resolved_tablespace", &self.resolved_tablespace)
            .field("creation_location", &self.creation_location)
            .field("alter_statements", &self.alter_statements)
            .field("privilege_declarations", &self.privilege_declarations)
            .field("clustered_on", &self.clustered_on)
            .field("replica_identity", &self.replica_identity)
            .field("owner", &self.owner)
            .finish()
    }
}

impl MaterializedView {
    fn from_create(dto: &CreateTableAs) -> Self {
        Self {
            if_not_exists: dto.if_not_exists(),
            name: dto.name().clone(),
            query: Box::new(dto.query_ast().clone()),
            obj_type: dto.obj_type(),
            access_method: dto.access_method().map(str::to_owned),
            tablespace: dto.tablespace().map(str::to_owned),
            resolved_tablespace: dto.tablespace_reference().cloned(),
            creation_location: dto.creation_location().cloned(),
            alter_statements: Vec::new(),
            privilege_declarations: Vec::new(),
            clustered_on: None,
            replica_identity: ReplicaIdentity::default(),
            owner: None,
        }
    }

    fn query(&self) -> &SelectStatement {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
    }

    fn result_columns(&self) -> &ResultColumnCollection {
        self.query().result_columns()
    }

    const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    fn get_column_def(&self, column: &ColumnName) -> Option<ColumnDefinition> {
        self.result_columns().get_result_column_def(column)
    }

    fn has_column(&self, column: &ColumnName) -> bool {
        self.result_columns().has_column(column)
    }

    fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.query.walk_nested_command(visitor)
    }

    fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.query
            .walk_nested_command(&mut ColumnRenamer::new(rename))
    }

    fn rename_relation(&mut self, old: &TableName, new: &TableName) -> Result<(), AnalysisError> {
        self.query
            .walk_nested_command(&mut RelationRenamer::new(old, new))
    }

    fn apply_alter(&mut self, alter_view: &AlterView) -> Result<(), AnalysisError> {
        self.alter_statements.push(alter_view.clone());
        for cmd in alter_view.commands() {
            match cmd {
                AlterObjSubCommand::ChangeOwner(owner) => {
                    if owner.can_apply() {
                        self.owner = Some(owner.clone());
                    }
                }
                AlterObjSubCommand::ClusterOn(index) => self.clustered_on = Some(index.clone()),
                AlterObjSubCommand::DropCluster => self.clustered_on = None,
                AlterObjSubCommand::ReplicaIdentity(change) => {
                    self.replica_identity = change.identity().clone();
                }
                AlterObjSubCommand::RenameTo(destination) => {
                    self.name.clone_from(destination.full_name())
                }
                AlterObjSubCommand::RenameColumn(rename) => {
                    let mut query = self.query().clone();
                    query.rename_view_output(rename);
                    *self.query = SemAst::select(&query);
                }
                AlterObjSubCommand::SetTablespace(name) => {
                    self.tablespace = Some(name.name().to_owned())
                }
                AlterObjSubCommand::SetAccessMethod(Ok(method)) => {
                    self.access_method.clone_from(method)
                }
                AlterObjSubCommand::DependsOnExtension(_)
                | AlterObjSubCommand::NoDependsOnExtension(_)
                | AlterObjSubCommand::Storage(_)
                | AlterObjSubCommand::ColumnAttributes(_)
                | AlterObjSubCommand::ColumnStorage(..)
                | AlterObjSubCommand::ColumnCompression(..) => (),
                _ => todo!(),
            }
        }
        Ok(())
    }
}

pub(crate) enum ViewOwnerMatch {
    Matches,
    DoesNotMatch,
    Indeterminate,
}

impl View {
    /// Effective tablespace for an installed materialized view.
    #[must_use]
    pub const fn resolved_tablespace(&self) -> Option<TablespaceId> {
        self.resolved_tablespace
    }

    pub(crate) const fn set_resolved_tablespace(&mut self, tablespace: TablespaceId) {
        self.resolved_tablespace = Some(tablespace);
    }

    pub(crate) fn matches_owners(&self, owners: &[OwnerSpecification]) -> ViewOwnerMatch {
        if owners.is_empty() {
            return ViewOwnerMatch::Matches;
        }
        let Some(specification) = self.owner() else {
            return ViewOwnerMatch::Indeterminate;
        };
        let Some(owner) = specification.name() else {
            return ViewOwnerMatch::Indeterminate;
        };
        if owners
            .iter()
            .any(|candidate| candidate.name() == Some(owner))
        {
            ViewOwnerMatch::Matches
        } else if owners.iter().any(|candidate| candidate.name().is_none()) {
            ViewOwnerMatch::Indeterminate
        } else {
            ViewOwnerMatch::DoesNotMatch
        }
    }

    pub(crate) fn from_create_view(dto: &CreateView, _context: &impl ParseContext) -> Self {
        Self::from(dto)
    }

    pub(crate) fn from_create_table_as(dto: &CreateTableAs, _context: &impl ParseContext) -> Self {
        Self::from(dto)
    }

    /// Identity shared by copies of this logical view.
    #[must_use]
    pub const fn id(&self) -> ViewId {
        self.id
    }

    pub(crate) fn renamed_cluster_index(&self, old: &FullName, new: &FullName) -> Option<Self> {
        if !self.is_materialized()
            || self.clustered_on() != Some(old.name().as_str())
            || old.name() == new.name()
        {
            return None;
        }
        let mut updated = self.clone();
        if let ViewDefinition::MaterializedView(view) = &mut updated.definition {
            view.clustered_on = Some(new.name().as_str().to_owned());
        }
        Some(updated)
    }

    pub(crate) fn replacement(
        view: &CreateView,
        previous: &Self,
        _context: &impl ParseContext,
    ) -> Self {
        let mut view = OrdinaryView::from_create(view);
        if let Some(previous) = previous.ordinary_state() {
            view.retain_relation_state(previous);
        }
        if let Some(owner) = previous.owner() {
            view.change_owner(owner);
        }
        Self {
            id: previous.id,
            resolved_tablespace: previous.resolved_tablespace,
            definition: ViewDefinition::View(Box::new(view)),
        }
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        match &mut self.definition {
            ViewDefinition::View(view) => view.append_privilege(declaration),
            ViewDefinition::MaterializedView(view) => {
                view.privilege_declarations.push(declaration.clone());
            }
        }
    }

    /// Location of the retained creation statement, if available.
    pub fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        match &self.definition {
            ViewDefinition::View(view) => view.creation_location(),
            ViewDefinition::MaterializedView(view) => view.creation_location(),
        }
    }

    /// Access method specified for a materialized view.
    pub fn access_method(&self) -> Option<&str> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => view.access_method(),
        }
    }

    pub(crate) fn clustered_on(&self) -> Option<&str> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => view.clustered_on.as_deref(),
        }
    }

    /// Applied ALTER statements in their original order.
    pub fn alter_statements(&self) -> &[AlterView] {
        match &self.definition {
            ViewDefinition::View(view) => view.alter_statements(),
            ViewDefinition::MaterializedView(view) => &view.alter_statements,
        }
    }

    /// Retained privilege declarations in their original order.
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        match &self.definition {
            ViewDefinition::View(view) => view.privilege_declarations(),
            ViewDefinition::MaterializedView(view) => &view.privilege_declarations,
        }
    }

    /// Options of an ordinary view.
    pub fn options(&self) -> Option<&[ViewOption]> {
        self.ordinary_state().map(OrdinaryView::options)
    }

    /// Check option of an ordinary view.
    pub fn check_option(&self) -> Option<ViewCheckOption> {
        self.ordinary_state().map(OrdinaryView::check_option)
    }

    /// Default declared on a column of an ordinary view.
    pub fn column_default(&self, column: &ColumnName) -> Option<&SemScalarExpr> {
        self.ordinary_state()?.column_default(column)
    }

    pub(crate) fn column_defaults(&self) -> &[(ColumnName, SemScalarExpr)] {
        self.ordinary_state()
            .map_or(&[], OrdinaryView::column_defaults)
    }

    pub(crate) fn column_lineage(&self) -> Option<&ViewColumnLineage> {
        self.ordinary_state().map(OrdinaryView::column_lineage)
    }

    pub(crate) fn apply_column_default(&self, column: &mut ColumnDefinition) {
        if let Some(view) = self.ordinary_state() {
            view.apply_column_default(column);
        }
    }

    pub(crate) fn ordinary_name(&self) -> Option<&FullName> {
        self.ordinary_state().map(OrdinaryView::name)
    }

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

    /// Whether the materialized view's creation specified IF NOT EXISTS.
    pub fn materialized_if_not_exists(&self) -> Option<bool> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => Some(view.if_not_exists),
        }
    }

    /// Last tablespace named in a materialized view declaration or alteration.
    pub fn materialized_tablespace(&self) -> Option<&str> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => view.tablespace.as_deref(),
        }
    }

    /// Retained query that defines the view.
    #[must_use]
    pub fn query(&self) -> &SelectStatement {
        match &self.definition {
            ViewDefinition::View(view) => view.query(),
            ViewDefinition::MaterializedView(view) => view.query(),
        }
    }

    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(view) => view.walk_column_dependencies(visitor),
            ViewDefinition::MaterializedView(view) => view.walk_column_dependencies(visitor),
        }
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(value) => value.rename_column(rename),
            ViewDefinition::MaterializedView(value) => value.rename_column(rename),
        }
    }

    pub(crate) fn rename_column_with(
        &mut self,
        rename: &ColumnRename,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(view) => view.rename_column_with(rename, visitor),
            ViewDefinition::MaterializedView(view) => view.walk_column_dependencies(visitor),
        }
    }
    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        match &mut self.definition {
            ViewDefinition::View(value) => value.rename_relation(old, new),
            ViewDefinition::MaterializedView(value) => value.rename_relation(old, new),
        }
    }

    /// Installed ordinary-view state, if this is not a materialized view.
    fn ordinary_state(&self) -> Option<&OrdinaryView> {
        if let ViewDefinition::View(view) = &self.definition {
            Some(view)
        } else {
            None
        }
    }

    pub(crate) fn remove_column_default(&mut self, column: &ColumnName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.remove_column_default(column);
        }
    }

    /// Configured replica identity if this is a materialized view.
    pub fn replica_identity(&self) -> Option<&ReplicaIdentity> {
        match &self.definition {
            ViewDefinition::View(_) => None,
            ViewDefinition::MaterializedView(view) => Some(&view.replica_identity),
        }
    }

    pub(crate) fn replace_select_rule(&self, rule: &CreateRule) -> Option<Self> {
        let query = rule.actions().first()?.select_statement()?;
        self.replace_query(query, rule.select_lineage())
    }

    pub(crate) fn replace_query(
        &self,
        query: &SelectStatement,
        lineage: Option<&ViewColumnLineage>,
    ) -> Option<Self> {
        let mut replacement = self.clone();
        let ViewDefinition::View(view) = &mut replacement.definition else {
            return None;
        };
        view.query.clone_from(query);
        view.lineage = lineage
            .cloned()
            .unwrap_or_else(|| ViewColumnLineage::from_query(query));
        view.replace = true;
        Some(replacement)
    }

    pub(crate) fn rule_creation_flags(&self) -> Option<(bool, bool, bool)> {
        let view = self.ordinary_state()?;
        Some((
            view.temporary(),
            view.if_not_exists(),
            view.is_materialized(),
        ))
    }

    /// Rule links of an ordinary view; materialized views cannot own user rules.
    pub fn rules(&self) -> Option<&RuleReferences> {
        match &self.definition {
            ViewDefinition::View(view) => Some(view.rules()),
            ViewDefinition::MaterializedView(_) => None,
        }
    }
    pub(crate) fn associate_rule(&mut self, identity: &RuleIdentity) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.associate_rule(identity);
        }
    }
    pub(crate) fn dissociate_rule(&mut self, identity: &RuleIdentity) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.dissociate_rule(identity);
        }
    }

    /// Ownership of the retained view or materialized-view definition.
    pub fn owner(&self) -> Option<&OwnerSpecification> {
        match &self.definition {
            ViewDefinition::View(view) => view.owner(),
            ViewDefinition::MaterializedView(view) => view.owner.as_ref(),
        }
    }
    /// Replace ownership, preserving all view data.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        match &mut self.definition {
            ViewDefinition::View(view) => view.change_owner(owner),
            ViewDefinition::MaterializedView(view) => view.owner = Some(owner.clone()),
        }
    }

    /// Trigger references for an ordinary view. Materialized views cannot own triggers.
    pub fn triggers(&self) -> Option<&TriggerReferences> {
        match &self.definition {
            ViewDefinition::View(view) => Some(view.triggers()),
            ViewDefinition::MaterializedView(_) => None,
        }
    }
    pub(crate) fn associate_trigger(&mut self, name: &FullName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.associate_trigger(name);
        }
    }
    pub(crate) fn dissociate_trigger(&mut self, name: &FullName) {
        if let ViewDefinition::View(view) = &mut self.definition {
            view.dissociate_trigger(name);
        }
    }

    /// Dependency identities for defaults on this view’s columns.
    pub fn default_identities(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.column_defaults()
            .iter()
            .map(|(column, _)| DependencyIdentity::view_column_default(self.id(), column.clone()))
    }

    /// Dependency identities for the result columns of this view.
    pub fn column_dependencies(&self) -> impl Iterator<Item = DependencyIdentity> + '_ {
        self.result_columns()
            .column_names()
            .map(|column| DependencyIdentity::ViewColumn(self.id, column.clone()))
    }

    pub(crate) fn result_columns(&self) -> &ResultColumnCollection {
        match &self.definition {
            ViewDefinition::View(view) => view.result_columns(),
            ViewDefinition::MaterializedView(view) => view.result_columns(),
        }
    }

    /// Apply ALTER VIEW. False means the alteration left the view unchanged.
    ///
    /// # Errors
    ///
    /// - `AnalysisError`
    pub fn apply_alter(
        &mut self,
        context: &mut impl ParseContext,
        alter_view: &AlterView,
    ) -> Result<bool, AnalysisError> {
        if !alter_view.can_apply() {
            return Ok(false);
        }
        match &mut self.definition {
            ViewDefinition::View(create_view) => create_view.apply_alter(context, alter_view),
            ViewDefinition::MaterializedView(create_table_as) => {
                create_table_as.apply_alter(alter_view)?;
                if let Some(tablespace) = alter_view
                    .commands()
                    .iter()
                    .rev()
                    .find_map(AlterObjSubCommand::resolved_tablespace)
                {
                    self.set_resolved_tablespace(tablespace);
                }
                Ok(true)
            }
        }
    }

    /// get column definition by column name
    #[must_use]
    pub fn get_column_def(&self, column_name: &ColumnName) -> Option<ColumnDefinition> {
        match &self.definition {
            ViewDefinition::View(create_view) => create_view.get_column_def(column_name),
            ViewDefinition::MaterializedView(create_table_as) => {
                create_table_as.get_column_def(column_name)
            }
        }
    }

    /// return true if column exist
    #[must_use]
    pub fn has_column(&self, column_name: &ColumnName) -> bool {
        match &self.definition {
            ViewDefinition::View(create_view) => create_view.has_column(column_name),
            ViewDefinition::MaterializedView(cta) => cta.has_column(column_name),
        }
    }

    /// check view is materialized
    #[must_use]
    pub const fn is_materialized(&self) -> bool {
        matches!(self.definition, ViewDefinition::MaterializedView(_))
    }
}

impl From<&CreateView> for View {
    fn from(value: &CreateView) -> Self {
        Self {
            id: ViewId::allocate(),
            resolved_tablespace: None,
            definition: ViewDefinition::View(Box::new(OrdinaryView::from_create(value))),
        }
    }
}

impl From<&CreateTableAs> for View {
    fn from(value: &CreateTableAs) -> Self {
        Self {
            id: ViewId::allocate(),
            resolved_tablespace: None,
            definition: ViewDefinition::MaterializedView(Box::new(MaterializedView::from_create(
                value,
            ))),
        }
    }
}
