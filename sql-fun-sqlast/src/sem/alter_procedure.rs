//! PostgreSQL procedure alterations resolved against the current routine catalog.
use crate::{
    ast::{
        self, ObjectKind, ProcedureChange, VariableSetKind,
        ddl::FunctionOption,
        deparse::{SqlEmit, SqlWriter},
    },
    context::ParseContext,
    names::{FullName, LocalName, SchemaName},
    sem::{
        AnalysisError, AnalysisProblem, OwnershipIdentity, OwnershipLookup, SourcePathWithSpan,
        ownership::RequestedIdentity, problem::CreationProblem, traversal::SemanticVisitor,
    },
};

/// Procedure-local setting after applying a SET action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcedureSetting {
    /// Explicit arguments rendered in PostgreSQL syntax.
    Values(Vec<String>),
    /// FROM CURRENT captured a session value unavailable offline.
    Unknown,
}

/// A procedure attribute change, retained in statement order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcedureAttribute {
    /// Whether to use the definer's privileges.
    SecurityDefiner(bool),
    /// Assign a procedure-local parameter.
    Set(String, ProcedureSetting),
    /// RESET or SET TO DEFAULT.
    Reset(String),
    /// Remove all procedure-local settings.
    ResetAll,
}

impl ProcedureAttribute {
    fn collect_actions(options: &[FunctionOption]) -> Result<Vec<Self>, AnalysisError> {
        options
            .iter()
            .map(|option| {
                Self::from_option(option)?.ok_or_else(|| {
                    AnalysisError::unexpected_input_error("unsupported procedure attribute")
                })
            })
            .collect()
    }

    pub(crate) fn from_option(option: &FunctionOption) -> Result<Option<Self>, AnalysisError> {
        let setting = match option {
            FunctionOption::SecurityDefiner(value) => {
                return Ok(Some(Self::SecurityDefiner(*value)));
            }
            FunctionOption::Setting(setting) => setting,
            _ => return Ok(None),
        };
        let name = setting.name().to_ascii_lowercase();
        Ok(Some(match setting.kind() {
            VariableSetKind::ResetAll => Self::ResetAll,
            VariableSetKind::Default | VariableSetKind::Reset => Self::Reset(name),
            VariableSetKind::Current => Self::Set(name, ProcedureSetting::Unknown),
            VariableSetKind::Value => {
                let mut values = Vec::new();
                for expr in setting.arguments() {
                    let mut writer = SqlWriter::new(ast::Dialect::Postgres);
                    expr.emit(&mut writer).map_err(|_| {
                        AnalysisError::unexpected_input_error("procedure setting value")
                    })?;
                    values.push(writer.into_sql());
                }
                Self::Set(name, ProcedureSetting::Values(values))
            }
            VariableSetKind::Multi => return Ok(None),
        }))
    }
}

/// Resolved operation requested by ALTER PROCEDURE.
#[derive(Clone, Debug)]
pub enum ProcedureAction {
    /// Ordered security and configuration changes.
    Attributes(Vec<ProcedureAttribute>),
    /// New local name.
    Rename(String),
    /// Destination namespace.
    SetSchema(String),
    /// Add an automatic extension dependency.
    AddDependency(String),
    /// Remove the automatic dependency on this extension.
    RemoveDependency(String),
}

/// Analyzed statement including any rejected lookup or change.
#[derive(Clone, Debug)]
pub struct AlterProcedure {
    target: OwnershipLookup,
    action: ProcedureAction,
    destination: Option<FullName>,
    problem: Option<AnalysisProblem>,
    source: Option<SourcePathWithSpan>,
}

impl AlterProcedure {
    /// Exact procedure lookup, including failures.
    pub const fn target(&self) -> &OwnershipLookup {
        &self.target
    }
    /// Requested change.
    pub const fn action(&self) -> &ProcedureAction {
        &self.action
    }
    /// Qualified destination for a rename or schema move.
    pub const fn destination(&self) -> Option<&FullName> {
        self.destination.as_ref()
    }
    /// Validation failure preventing application.
    pub const fn problem(&self) -> Option<&AnalysisProblem> {
        self.problem.as_ref()
    }
    /// Whether the complete statement may change the catalog.
    pub const fn applicable(&self) -> bool {
        self.problem.is_none()
    }
    /// Statement location.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) fn analyze(
        ast: &ast::AlterProcedure,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let request = RequestedIdentity::from_ast_object_target(
            ast.target(),
            ObjectKind::PROCEDURE,
            context,
        )?;
        let target = request.resolve_procedure(ast.target(), context);
        let mut problem = if target.identity().is_none() {
            Some(AnalysisProblem::ownership_target(&target))
        } else {
            None
        };
        let action = match ast.change() {
            ProcedureChange::Attributes(options) => {
                let attributes = ProcedureAttribute::collect_actions(options)?;
                if problem.is_none()
                    && attributes
                        .iter()
                        .filter(|a| matches!(a, ProcedureAttribute::SecurityDefiner(_)))
                        .count()
                        > 1
                {
                    problem = Some(AnalysisProblem::AlterProcedureDuplicateAttribute);
                }
                ProcedureAction::Attributes(attributes)
            }
            ProcedureChange::Rename(name) => ProcedureAction::Rename(name.clone()),
            ProcedureChange::SetSchema(schema) => ProcedureAction::SetSchema(schema.clone()),
            ProcedureChange::AddDependency(extension)
            | ProcedureChange::RemoveDependency(extension) => {
                if problem.is_none() && !context.extension_exists(extension) {
                    problem = Some(AnalysisProblem::extension_not_found(extension));
                }
                if matches!(ast.change(), ProcedureChange::RemoveDependency(_)) {
                    ProcedureAction::RemoveDependency(extension.clone())
                } else {
                    ProcedureAction::AddDependency(extension.clone())
                }
            }
        };
        let mut statement = Self {
            target,
            action,
            problem,
            destination: None,
            source: context.get_source_path_with_span().cloned(),
        };
        statement.validate_destination(context);
        if let Some(problem) = &statement.problem {
            context.report_analysis_problem(problem.clone())?;
        }
        Ok(statement)
    }

    fn validate_destination(&mut self, context: &impl ParseContext) {
        let Some(identity) = self.target.identity() else {
            return;
        };
        let name = identity.name();
        let destination = match &self.action {
            ProcedureAction::Rename(local) => FullName::new(
                &name.catalog().cloned(),
                &name.schema().cloned(),
                &LocalName::from(local),
            ),
            ProcedureAction::SetSchema(schema) => {
                if context.schema_definition(schema).is_none() {
                    let missing = OwnershipIdentity::named(
                        ObjectKind::SCHEMA,
                        &FullName::from_local_name(schema),
                    );
                    self.problem = Some(AnalysisProblem::ownership_target(
                        &OwnershipLookup::not_found(&missing),
                    ));
                    return;
                }
                name.replace_schema(&SchemaName::from(schema.as_str()))
            }
            _ => return,
        };
        if destination == *name && matches!(self.action, ProcedureAction::SetSchema(_)) {
            self.destination = Some(destination);
            return;
        }
        let moved = identity.with_name(&destination);
        if context
            .routine_definitions(&destination)
            .iter()
            .any(|definition| {
                let existing = definition.ownership_identity(&destination);
                context.same_catalog_signature(
                    existing.arguments().unwrap_or_default(),
                    moved.arguments().unwrap_or_default(),
                )
            })
        {
            let span = self.source.as_ref().map(|s| *s.span()).unwrap_or_default();
            self.problem = Some(AnalysisProblem::creation(CreationProblem::routine(
                &destination,
                &moved,
                &span,
            )));
        }
        self.destination = Some(destination);
    }

    pub(crate) fn visit_references(
        &self,
        visitor: &mut impl SemanticVisitor,
    ) -> Result<(), AnalysisError> {
        if let Some(identity) = self.target.identity() {
            visitor.schema_function(identity.name())?;
        }
        Ok(())
    }
}
