use crate::{
    CacheContext,
    ast::{CreateTableMode, TableAs},
    catalog_objects::TablespaceId,
    names::{FullName, LocalName, TableName},
    sem::{
        AccessMethodDefinition, AnalysisError, AnalysisProblem, AstAndContextPair, CreateTable,
        Kind, ParseContext, SelectStatement, SemAst, SemanticVisitor, SourcePathWithSpan,
        TablespaceReference, problem::CreationProblem,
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
    creation_location: Option<SourcePathWithSpan>,
}

impl CreateTableAs {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.query().visit(visitor)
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

    /// Explicitly selected table access method, if specified.
    pub fn access_method(&self) -> Option<&str> {
        self.access_method.as_deref()
    }

    /// Location of the defining statement, when recorded.
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    pub(crate) fn set_operations_valid(&self) -> Result<bool, AnalysisError> {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
            .set_operations_valid()
    }

    pub(crate) fn query(&self) -> &SelectStatement {
        self.query
            .select_statement()
            .expect("CREATE AS query is a SELECT")
    }

    pub(crate) fn query_ast(&self) -> &SemAst {
        &self.query
    }

    pub(crate) const fn tablespace_reference(&self) -> Option<&TablespaceReference> {
        self.resolved_tablespace.as_ref()
    }
    /// Whether the creating statement specified IF NOT EXISTS.
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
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
            creation_location: None,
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
        let table = CreateTable::new(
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
        let context = table_as.apply(ast.materialized(), table, context)?;
        Ok(AstAndContextPair::new(
            SemAst::create_table_as(&table_as),
            context,
        ))
    }

    fn apply<TContext: ParseContext>(
        &mut self,
        materialized: bool,
        mut table: CreateTable,
        mut context: TContext,
    ) -> Result<TContext, AnalysisError> {
        let context = if materialized {
            if let Some(tablespace) = self.analyze_tablespace(&mut context)? {
                context.apply_create_table_as(self, tablespace)?
            } else {
                context
            }
        } else {
            table.retain_access_method(self.access_method.clone());
            if let Some(name) = self.tablespace() {
                table.set_tablespace(name);
            }
            table.bind_tablespace(&mut context)?;
            if let Some(creation) = table.prepare_creation(&mut context)? {
                context.apply_create_table(&creation)?
            } else {
                context
            }
        };
        Ok(context)
    }
}
