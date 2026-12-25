//! PostgreSQL procedure alterations resolved against the current routine catalog.
use crate::{
    ast::{
        self, ObjectKind, ProcedureChange, VariableSetKind,
        ddl::FunctionOption,
        deparse::{SqlEmit, SqlWriter},
    },
    context::{ParseContext, SchemaId},
    names::{FullName, SchemaName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, CreateFunction, OwnershipIdentity,
        OwnershipLookup, SemAst, SourcePathWithSpan, create_function::ProcedureMetadata,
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

impl ProcedureSetting {
    pub(crate) const fn values(values: Vec<String>) -> Self {
        Self::Values(values)
    }
    pub(crate) const fn unknown() -> Self {
        Self::Unknown
    }
}

impl TryFrom<&[ast::Expr]> for ProcedureSetting {
    type Error = AnalysisError;

    fn try_from(arguments: &[ast::Expr]) -> Result<Self, Self::Error> {
        let mut values = Vec::new();
        for expr in arguments {
            let mut writer = SqlWriter::new(ast::Dialect::postgres());
            expr.emit(&mut writer)
                .map_err(|_| AnalysisError::unexpected_input_error("procedure setting value"))?;
            values.push(writer.into_sql());
        }
        Ok(Self::values(values))
    }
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
    pub(crate) const fn security_definer(enabled: bool) -> Self {
        Self::SecurityDefiner(enabled)
    }
    pub(crate) fn set(name: &str, value: ProcedureSetting) -> Self {
        Self::Set(name.to_ascii_lowercase(), value)
    }
    fn reset(name: &str) -> Self {
        Self::Reset(name.to_ascii_lowercase())
    }
    const fn reset_all() -> Self {
        Self::ResetAll
    }

    const fn changes_security(&self) -> bool {
        matches!(self, Self::SecurityDefiner(_))
    }

    pub(crate) fn from_option(option: &FunctionOption) -> Result<Option<Self>, AnalysisError> {
        match option {
            FunctionOption::SecurityDefiner(value) => Ok(Some(Self::security_definer(*value))),
            FunctionOption::Setting(setting) => Self::from_setting(setting),
            _ => Ok(None),
        }
    }

    fn from_setting(setting: &ast::VariableSet) -> Result<Option<Self>, AnalysisError> {
        let name = setting.name();
        match setting.kind() {
            VariableSetKind::ResetAll => Ok(Some(Self::reset_all())),
            VariableSetKind::Default | VariableSetKind::Reset => Ok(Some(Self::reset(name))),
            VariableSetKind::Current => Ok(Some(Self::set(name, ProcedureSetting::unknown()))),
            VariableSetKind::Value => Ok(Some(Self::set(
                name,
                ProcedureSetting::try_from(setting.arguments().as_slice())?,
            ))),
            VariableSetKind::Multi => Ok(None),
        }
    }

    pub(super) fn apply_to(&self, definition: &mut ProcedureMetadata) {
        match self {
            Self::SecurityDefiner(enabled) => definition.set_procedure_security_definer(*enabled),
            Self::Set(name, value) => definition.set_procedure_setting(name, value),
            Self::Reset(name) => definition.reset_procedure_setting(name),
            Self::ResetAll => definition.reset_procedure_settings(),
        }
    }
}

impl TryFrom<&FunctionOption> for ProcedureAttribute {
    type Error = AnalysisError;
    fn try_from(option: &FunctionOption) -> Result<Self, Self::Error> {
        Self::from_option(option)?
            .ok_or_else(|| AnalysisError::unexpected_input_error("unsupported procedure attribute"))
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

impl TryFrom<&ProcedureChange> for ProcedureAction {
    type Error = AnalysisError;
    fn try_from(change: &ProcedureChange) -> Result<Self, Self::Error> {
        match change {
            ProcedureChange::Attributes(options) => Self::attributes(options),
            ProcedureChange::Rename(name) => Ok(Self::rename(name)),
            ProcedureChange::SetSchema(schema) => Ok(Self::set_schema(schema)),
            ProcedureChange::AddDependency(extension) => Ok(Self::add_dependency(extension)),
            ProcedureChange::RemoveDependency(extension) => Ok(Self::remove_dependency(extension)),
        }
    }
}

impl ProcedureAction {
    fn attributes(options: &[FunctionOption]) -> Result<Self, AnalysisError> {
        let mut attributes = Vec::with_capacity(options.len());
        for option in options {
            attributes.push(ProcedureAttribute::try_from(option)?);
        }
        Ok(Self::Attributes(attributes))
    }
    fn rename(name: &str) -> Self {
        Self::Rename(name.to_owned())
    }
    fn set_schema(name: &str) -> Self {
        Self::SetSchema(name.to_owned())
    }
    fn add_dependency(name: &str) -> Self {
        Self::AddDependency(name.to_owned())
    }
    fn remove_dependency(name: &str) -> Self {
        Self::RemoveDependency(name.to_owned())
    }

    #[cfg(test)]
    pub(crate) fn ordered_attributes(&self) -> Option<&[ProcedureAttribute]> {
        match self {
            Self::Attributes(attributes) => Some(attributes),
            _ => None,
        }
    }

    fn validate(
        &self,
        context: &impl ParseContext,
        destination_schema: &mut Option<SchemaId>,
    ) -> Option<AnalysisProblem> {
        match self {
            Self::Attributes(attributes) => Self::validate_attributes(attributes),
            Self::AddDependency(name) | Self::RemoveDependency(name) => {
                Self::validate_extension(name, context)
            }
            Self::SetSchema(schema) => Self::validate_schema(schema, context, destination_schema),
            Self::Rename(_) => None,
        }
    }

    fn validate_attributes(attributes: &[ProcedureAttribute]) -> Option<AnalysisProblem> {
        let mut seen_security = false;
        for attribute in attributes {
            if attribute.changes_security() {
                if seen_security {
                    return Some(AnalysisProblem::alter_procedure_duplicate_attribute());
                }
                seen_security = true;
            }
        }
        None
    }

    fn validate_extension(name: &str, context: &impl ParseContext) -> Option<AnalysisProblem> {
        if context.extension_exists(name) {
            None
        } else {
            Some(AnalysisProblem::extension_not_found(name))
        }
    }

    fn validate_schema(
        schema: &str,
        context: &impl ParseContext,
        destination_schema: &mut Option<SchemaId>,
    ) -> Option<AnalysisProblem> {
        *destination_schema = context.schema_id(schema);
        if destination_schema.is_some() {
            return None;
        }
        let missing =
            OwnershipIdentity::named(ObjectKind::SCHEMA, &FullName::from_local_name(schema));
        Some(AnalysisProblem::ownership_target(
            &OwnershipLookup::not_found(&missing),
        ))
    }

    fn destination(&self, name: &FullName) -> Option<FullName> {
        match self {
            Self::Rename(local) => Some(name.replace_local_name(local)),
            Self::SetSchema(schema) => {
                Some(name.replace_schema(&SchemaName::from(schema.as_str())))
            }
            _ => None,
        }
    }

    const fn permits_same_destination(&self) -> bool {
        matches!(self, Self::SetSchema(_))
    }

    fn apply_to(&self, definition: &mut CreateFunction) {
        match self {
            Self::Attributes(attributes) => Self::apply_attributes(attributes, definition),
            Self::AddDependency(name) => definition.add_procedure_dependency(name),
            Self::RemoveDependency(name) => definition.remove_procedure_dependency(name),
            // The validated destination drives the identity change.
            Self::Rename(_) | Self::SetSchema(_) => {}
        }
    }

    fn apply_attributes(attributes: &[ProcedureAttribute], definition: &mut CreateFunction) {
        for attribute in attributes {
            definition.apply_procedure_attribute(attribute);
        }
    }
}

/// Analyzed statement including any rejected lookup or change.
#[derive(Clone, Debug)]
pub struct AlterProcedure {
    destination_schema: Option<SchemaId>,
    target: OwnershipLookup,
    action: ProcedureAction,
    destination: Option<FullName>,
    problem: Option<AnalysisProblem>,
    source: Option<SourcePathWithSpan>,
}

impl AlterProcedure {
    pub(crate) const fn destination_schema(&self) -> Option<SchemaId> {
        self.destination_schema
    }
    fn new(
        target: OwnershipLookup,
        action: ProcedureAction,
        problem: Option<AnalysisProblem>,
        source: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self {
            target,
            action,
            problem,
            destination: None,
            destination_schema: None,
            source: source.cloned(),
        }
    }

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
        let action = ProcedureAction::try_from(ast.change())?;
        let mut destination_schema = None;
        let problem = if target.identity().is_none() {
            Some(AnalysisProblem::ownership_target(&target))
        } else {
            action.validate(context, &mut destination_schema)
        };
        let mut statement = Self::new(target, action, problem, context.get_source_path_with_span());
        statement.destination_schema = destination_schema;
        if statement.applicable() {
            statement.validate_destination(context);
        }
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
        let Some(destination) = self.action.destination(name) else {
            return;
        };
        if destination == *name && self.action.permits_same_destination() {
            self.destination = Some(destination);
            return;
        }
        let moved = identity.with_name(&destination);
        if moved.conflicts_with_routine(context) {
            let span = self.source.as_ref().map(|s| *s.span()).unwrap_or_default();
            self.problem = Some(AnalysisProblem::creation(CreationProblem::routine(
                &destination,
                &moved,
                &span,
            )));
        }
        self.destination = Some(destination);
    }

    pub(crate) fn apply_to(&self, definition: &mut CreateFunction) {
        self.action.apply_to(definition);
        if let Some(destination) = self.destination() {
            definition.move_procedure(destination);
        }
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::AlterProcedure,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        let context = context.apply_alter_procedure(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::alter_procedure(statement),
            context,
        ))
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
