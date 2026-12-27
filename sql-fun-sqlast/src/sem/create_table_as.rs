use crate::{
    CacheContext,
    ast::{CreateTableMode, TableAs},
    catalog_objects::TablespaceId,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AccessMethodDefinition, AlterView, AnalysisError, AnalysisProblem, AstAndContextPair,
        ColumnRename, CreateTable, Kind, ObjectPrivilegeDeclaration, OwnerSpecification,
        ParseContext, ReplicaIdentity, ResultColumnCollection, SelectStatement, SemAst,
        SemanticVisitor, SemanticVisitorMut, SourcePathWithSpan, TablespaceReference,
        alter_table::AlterObjSubCommand,
        create_table::ColumnDefinition,
        problem::CreationProblem,
        traversal::{ColumnRenamer, RelationRenamer},
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

/// Analyzed CREATE TABLE AS statement.
#[derive(Debug, Clone)]
pub struct CreateTableAs {
    if_not_exists: bool,

    name: FullName,
    query: Box<SemAst>,
    obj_type: Kind,
    access_method: Option<String>,
    tablespace: Option<String>,
    resolved_tablespace: Option<TablespaceReference>,
    clustered_on: Option<String>,
    creation_location: Option<SourcePathWithSpan>,
    owner: Option<OwnerSpecification>,
    replica_identity: ReplicaIdentity,
    alter_statements: Vec<AlterView>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

impl CreateTableAs {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.query().visit(visitor)
    }

    pub(crate) fn renamed_cluster_index(&self, old: &FullName, new: &FullName) -> Option<Self> {
        if self.clustered_on() != Some(old.name().as_str()) || old.name() == new.name() {
            return None;
        }
        let mut updated = self.clone();
        updated.clustered_on = Some(new.name().as_str().to_owned());
        Some(updated)
    }

    /// Last explicitly selected tablespace.
    pub fn tablespace(&self) -> Option<&str> {
        self.tablespace.as_deref()
    }

    pub(crate) fn analyze_tablespace(
        &mut self,
        context: &mut impl ParseContext,
    ) -> Result<Option<TablespaceId>, AnalysisError> {
        let reference =
            TablespaceReference::for_creation(self.tablespace(), false, None, false, context)?;
        let id = reference.id();
        self.resolved_tablespace = Some(reference);
        Ok(id)
    }

    /// Index selected for clustering, if any.
    pub fn clustered_on(&self) -> Option<&str> {
        self.clustered_on.as_deref()
    }

    /// Explicitly selected table access method, if specified.
    pub fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    /// Location of the defining statement, when recorded.
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    /// Applied alterations in statement order.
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

    pub(crate) fn set_operations_valid(&self) -> Result<bool, AnalysisError> {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
            .set_operations_valid()
    }

    pub(crate) fn walk_column_dependencies(
        &mut self,
        visitor: &mut impl SemanticVisitorMut,
    ) -> Result<(), AnalysisError> {
        self.query.walk_nested_command(visitor)
    }

    pub(crate) fn rename_column(&mut self, rename: &ColumnRename) -> Result<(), AnalysisError> {
        self.query
            .walk_nested_command(&mut ColumnRenamer::new(rename))
    }

    pub(crate) fn rename_relation(
        &mut self,
        old: &TableName,
        new: &TableName,
    ) -> Result<(), AnalysisError> {
        self.query
            .walk_nested_command(&mut RelationRenamer::new(old, new))
    }

    pub(crate) fn query(&self) -> &SelectStatement {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
    }
    pub(crate) fn result_columns(&self) -> &ResultColumnCollection {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
            .result_columns()
    }

    /// Whether the creating statement specified IF NOT EXISTS.
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }

    /// Retained ownership; None means no ownership information was supplied.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    pub(crate) fn new(name: &FullName, query: &SemAst, materialized: bool) -> Self {
        Self {
            if_not_exists: false,
            name: name.clone(),
            query: Box::new(query.clone()),
            obj_type: if materialized {
                Kind::MaterializedView
            } else {
                Kind::Table
            },
            access_method: None,
            tablespace: None,
            resolved_tablespace: None,
            clustered_on: None,
            creation_location: None,
            owner: None,
            replica_identity: ReplicaIdentity::default(),
            privilege_declarations: Vec::new(),
            alter_statements: Vec::new(),
        }
    }
    /// object name
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// object type
    #[must_use]
    pub const fn obj_type(&self) -> Kind {
        self.obj_type
    }

    /// Configured PostgreSQL replica identity for this materialized view.
    pub const fn replica_identity(&self) -> &ReplicaIdentity {
        &self.replica_identity
    }

    pub(crate) fn apply_alter(&mut self, alter_view: &AlterView) -> Result<(), AnalysisError> {
        self.alter_statements.push(alter_view.clone());

        for cmd in alter_view.commands() {
            match cmd {
                AlterObjSubCommand::ChangeOwner(new_owner) => {
                    if new_owner.can_apply() {
                        self.change_owner(new_owner);
                    }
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
                AlterObjSubCommand::ClusterOn(index) => self.clustered_on = Some(index.clone()),
                AlterObjSubCommand::DropCluster => self.clustered_on = None,
                // Physical declarations are retained in the ordered ALTER history.
                AlterObjSubCommand::DependsOnExtension(_)
                | AlterObjSubCommand::NoDependsOnExtension(_)
                | AlterObjSubCommand::Storage(_)
                | AlterObjSubCommand::ColumnAttributes(_)
                | AlterObjSubCommand::ColumnStorage(..)
                | AlterObjSubCommand::ColumnCompression(..) => (),
                AlterObjSubCommand::ReplicaIdentity(change) => {
                    self.replica_identity = change.identity().clone();
                }
                _ => todo!(),
            }
        }

        Ok(())
    }

    pub(crate) fn get_column_def(&self, column: &ColumnName) -> Option<ColumnDefinition> {
        self.result_columns().get_result_column_def(column)
    }
    pub(crate) fn has_column(&self, column: &ColumnName) -> bool {
        self.result_columns().has_column(column)
    }
}

// Analysis owned by the semantic definitions in this module.

impl CreateTableAs {
    pub(crate) fn from_ast_and_apply<TContext: ParseContext>(
        ast: &TableAs,
        context: TContext,
        cache: &mut CacheContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let Some(source) = context.get_source_path_with_span().cloned() else {
            return AnalysisError::raise_unexpected_none("source span");
        };
        Self::from_ast_and_apply_at(ast, context, cache, &source)
    }

    pub(crate) fn from_ast_and_apply_at<TContext: ParseContext>(
        ast: &TableAs,
        mut context: TContext,
        cache: &mut CacheContext,
        source: &SourcePathWithSpan,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        let name = FullName::from_ast_name(ast.into().relation().name())?;
        let written_method = ast.into().access_method().as_deref();
        if written_method.is_some() {
            let (key, kind) = if ast.materialized() {
                (
                    context.apply_default_schema(&name)?,
                    Kind::materialized_view(),
                )
            } else {
                (
                    context.creation_name(&name, ast.into().relation().persistence() == "t")?,
                    Kind::table(),
                )
            };
            if !context.permits_relation_creation(&key, kind, ast.if_not_exists(), false)? {
                return Ok(AstAndContextPair::new(
                    SemAst::unresolved_statement(),
                    context,
                ));
            }
        }
        let method = match AccessMethodDefinition::resolve_table_method(written_method, &context) {
            Ok(method) => method,
            Err(message) => {
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    &message,
                ))?;
                return Ok(AstAndContextPair::new(
                    SemAst::unresolved_statement(),
                    context,
                ));
            }
        };
        let mut query = SelectStatement::from_ast(ast.query(), &mut context, cache)?;
        name.name().lint_identifier_length(&mut context)?;
        for column in ast.into().columns() {
            LocalName::from(column.as_str()).lint_identifier_length(&mut context)?;
        }
        if ast.into().columns().len() > query.result_columns().len() {
            context.report_problem(AnalysisProblem::creation(CreationProblem::named(
                &name,
                "too many output column names",
                source.span(),
            )))?;
            return Ok(AstAndContextPair::new(
                SemAst::unresolved_statement(),
                context,
            ));
        }
        query.rename_columns(ast.into().columns());
        let columns = query.result_columns().column_definitions()?;
        let mut names = Vec::new();
        for column in &columns {
            if names.contains(&column.name()) {
                context.report_problem(AnalysisProblem::creation(CreationProblem::named(
                    &name,
                    "duplicate output column name",
                    source.span(),
                )))?;
                return Ok(AstAndContextPair::new(
                    SemAst::unresolved_statement(),
                    context,
                ));
            }
            names.push(column.name());
        }
        let mut table = CreateTable::new(
            &TableName::from(name.clone()),
            columns,
            CreateTableMode::from_if_not_exists(ast.if_not_exists()),
            ast.into().relation().persistence() == "t",
            source,
        );
        let mut table_as = Self::new(&name, &SemAst::select(&query), ast.materialized())
            .with_if_not_exists(ast.if_not_exists());
        table_as.creation_location = Some(source.clone());
        table_as.access_method = method;
        table_as.tablespace.clone_from(ast.into().tablespace());
        let context = if ast.materialized() {
            if let Some(tablespace) = table_as.analyze_tablespace(&mut context)? {
                context.apply_create_table_as(&table_as, tablespace)?
            } else {
                context
            }
        } else {
            table.retain_access_method(table_as.access_method.clone());
            if let Some(name) = table_as.tablespace() {
                table.set_tablespace(name);
            }
            table.bind_tablespace(&mut context)?;
            if let Some(creation) = table.prepare_creation(&mut context)? {
                context.apply_create_table(&creation)?
            } else {
                context
            }
        };
        Ok(AstAndContextPair::new(
            SemAst::create_table_as(&table_as),
            context,
        ))
    }
}
