mod aggregate;
pub use self::aggregate::AggregateSupport;
use crate::context::SchemaId;
use crate::sem::{AnalysisError, traversal::SemanticVisitor};
mod ddl;
use crate::{
    ast::ObjectKind,
    context::TypeId,
    names::FullName,
    sem::{
        AlterFunction, ColumnCollection, FunctionOverloadCollection, FunctionVolatility,
        LanguageDefinition, ObjectPrivilegeDeclaration, OverloadVariant, OwnerSpecification,
        OwnershipIdentity, OwnershipLookup, ParallelSafety, ParseContext, ProcedureAttribute,
        ProcedureSetting, SourcePathWithSpan, TypeDefinition, TypeReference,
        type_system::ArgumentBindingCollection,
    },
};

#[derive(Clone, Debug, Default)]
pub(super) struct ProcedureMetadata {
    security_definer: bool,
    settings: std::collections::BTreeMap<String, ProcedureSetting>,
    extensions: Vec<String>,
}

impl ProcedureMetadata {
    const fn security_definer(&self) -> bool {
        self.security_definer
    }
    fn setting(&self, name: &str) -> Option<&ProcedureSetting> {
        self.settings.get(&name.to_ascii_lowercase())
    }
    fn extensions(&self) -> &[String] {
        &self.extensions
    }
    fn retain_dependencies(&mut self, previous: &Self) {
        self.extensions.clone_from(&previous.extensions);
    }
    fn add_dependency(&mut self, name: &str) {
        self.remove_dependency(name);
        self.extensions.push(name.to_owned());
    }
    fn remove_dependency(&mut self, name: &str) {
        self.extensions.retain(|extension| extension != name);
    }
    pub(super) const fn set_procedure_security_definer(&mut self, enabled: bool) {
        self.security_definer = enabled;
    }
    pub(super) fn set_procedure_setting(&mut self, name: &str, value: &ProcedureSetting) {
        self.settings.insert(name.to_owned(), value.clone());
    }
    pub(super) fn reset_procedure_setting(&mut self, name: &str) {
        self.settings.remove(name);
    }
    pub(super) fn reset_procedure_settings(&mut self) {
        self.settings.clear();
    }
}

/// Analyzed CREATE FUNCTION statement.
#[derive(Debug, Clone)]
pub struct CreateFunction {
    schema_id: Option<SchemaId>,
    replace: bool,
    language: Option<OwnershipLookup>,
    outcome: FunctionDeclarationOutcome,
    parallel_safety: Option<ParallelSafety>,
    volatility: Option<FunctionVolatility>,
    parallel_changes: Vec<AlterFunction>,
    source: Option<SourcePathWithSpan>,

    owner: Option<OwnerSpecification>,
    object_kind: ObjectKind,
    procedure: Option<Box<ProcedureMetadata>>,
    name: FullName,
    overloads: FunctionOverloadCollection,
    returning_columdef: Option<ColumnCollection>,
    builtin_properties: Option<(bool, bool)>,
    aggregate_support: Option<Box<aggregate::AggregateSupport>>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
}

#[derive(Debug, Clone)]
enum FunctionDeclarationOutcome {
    Applicable(Option<Box<ImplicitShell>>),
    Rejected(String),
}

#[derive(Debug, Clone)]
struct ImplicitShell {
    schema_id: SchemaId,
    id: TypeId,
    definition: TypeDefinition,
}

impl Default for FunctionDeclarationOutcome {
    fn default() -> Self {
        Self::Applicable(None)
    }
}

impl CreateFunction {
    /// Whether analysis accepted the declaration for catalog application.
    pub const fn is_applicable(&self) -> bool {
        matches!(self.outcome, FunctionDeclarationOutcome::Applicable(_))
    }

    /// Why the declaration was rejected, independent of diagnostic delivery.
    pub fn rejection_reason(&self) -> Option<&str> {
        match &self.outcome {
            FunctionDeclarationOutcome::Applicable(_) => None,
            FunctionDeclarationOutcome::Rejected(reason) => Some(reason),
        }
    }

    /// The implicit shell to register together with this declaration, if any.
    pub fn implicit_shell(&self) -> Option<&TypeDefinition> {
        self.outcome.shell().map(|shell| &shell.definition)
    }

    pub(crate) const fn schema_id(&self) -> Option<SchemaId> {
        self.schema_id
    }
    pub(crate) fn implicit_shell_schema(&self) -> Option<SchemaId> {
        self.outcome.shell().map(|shell| shell.schema_id)
    }
    pub(crate) fn implicit_shell_id(&self) -> Option<TypeId> {
        self.outcome.shell().map(|shell| shell.id)
    }
}

impl FunctionDeclarationOutcome {
    fn shell(&self) -> Option<&ImplicitShell> {
        match self {
            Self::Applicable(shell) => shell.as_deref(),
            Self::Rejected(_) => None,
        }
    }
}

impl CreateFunction {
    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(support) = &self.aggregate_support {
            support.visit_references(visitor)?;
        }
        self.visit_declared_types(visitor)
    }

    pub(crate) fn visit_declared_types<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for overload in &self.overloads {
            overload.visit_references(visitor)?;
        }
        if let Some(columns) = &self.returning_columdef {
            columns.visit_references(visitor)?;
        }
        Ok(())
    }

    /// Parallel safety recorded for this definition, if available.
    pub const fn parallel_safety(&self) -> Option<ParallelSafety> {
        self.parallel_safety
    }

    /// Applied ALTER FUNCTION PARALLEL statements in source order.
    pub fn parallel_changes(&self) -> &[AlterFunction] {
        &self.parallel_changes
    }

    /// Volatility recorded for this definition, if available.
    pub const fn volatility(&self) -> Option<FunctionVolatility> {
        self.volatility
    }

    pub(crate) fn apply_attributes(&mut self, statement: &AlterFunction) {
        if let Some(mode) = statement.parallel_safety() {
            self.parallel_safety = Some(mode);
            self.parallel_changes.push(statement.clone());
        }
        if let Some(volatility) = statement.volatility() {
            self.volatility = Some(volatility);
        }
    }

    /// Source of the declaration, when the catalog supplies one.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) const fn replace(&self) -> bool {
        self.replace
    }
    pub(crate) const fn with_replace(mut self, value: bool) -> Self {
        self.replace = value;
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

    /// create new instance
    #[must_use]
    pub fn new(
        name: &FullName,
        overloads: &FunctionOverloadCollection,
        returning_columns: &Option<ColumnCollection>,
    ) -> Self {
        Self {
            replace: false,
            language: None,
            outcome: FunctionDeclarationOutcome::default(),
            parallel_safety: None,
            volatility: None,
            parallel_changes: Vec::new(),
            source: None,
            builtin_properties: None,
            aggregate_support: None,
            owner: None,
            privilege_declarations: Vec::new(),
            object_kind: ObjectKind::from(20),
            procedure: None,
            name: name.clone(),
            schema_id: None,
            overloads: overloads.clone(),
            returning_columdef: returning_columns.clone(),
        }
    }

    /// list function overload (Using in builtin / extensions only)
    #[must_use]
    pub const fn overloads(&self) -> &FunctionOverloadCollection {
        &self.overloads
    }

    /// resolve overload with function argument types
    pub fn resolve_overload<TParseContext>(
        &self,
        arg_types: &ArgumentBindingCollection,
        context: &mut TParseContext,
    ) -> Option<OverloadVariant>
    where
        TParseContext: ParseContext,
    {
        if self.overloads.len() == 1 {
            self.overloads.get_at(0).cloned()
        } else {
            self.overloads.resolve_overload(context, arg_types)
        }
    }

    /// Columns retained for the set-returning declaration, in result order.
    #[must_use]
    pub const fn result_columns(&self) -> Option<&ColumnCollection> {
        // Builtin definitions share a name-level shape across overloads.
        // Their individual output columns belong to OverloadVariant::returning_table.
        if self.builtin_properties.is_some() {
            return None;
        }
        self.returning_columdef.as_ref()
    }

    /// Whether the function has a retained table result.
    #[must_use]
    pub const fn is_table_function(&self) -> bool {
        self.returning_columdef.is_some()
    }
}

impl CreateFunction {
    /// get function name
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }
}

impl CreateFunction {
    pub(crate) fn previous_definition<'a>(
        &self,
        existing: &'a [Self],
        pending: &'a [Self],
    ) -> Option<&'a Self> {
        for definitions in [existing, pending] {
            for previous in definitions {
                if self.same_signature(previous) {
                    return Some(previous);
                }
            }
        }
        None
    }
    fn same_signature(&self, other: &Self) -> bool {
        self.overloads
            .get_at(0)
            .map(OverloadVariant::identity_arguments)
            == other
                .overloads
                .get_at(0)
                .map(OverloadVariant::identity_arguments)
    }
    pub(crate) fn can_replace(&self, other: &Self) -> bool {
        self.object_kind == other.object_kind
            && self.catalog_aggregate() == other.catalog_aggregate()
            && self.returning_columdef == other.returning_columdef
            && self.overloads.get_at(0).map(OverloadVariant::ret_type)
                == other.overloads.get_at(0).map(OverloadVariant::ret_type)
    }
    pub(crate) fn with_procedure_kind(mut self, procedure: bool) -> Self {
        if procedure {
            self.object_kind = ObjectKind::PROCEDURE;
            self.procedure = Some(Box::default());
        }
        self
    }
    pub(crate) fn matches_all_procedure_arguments(
        &self,
        arguments: &[Option<TypeReference>],
        context: &impl ParseContext,
    ) -> bool {
        if !self.is_procedure() {
            return false;
        }
        self.overloads.get_at(0).is_some_and(|overload| {
            let all = overload.all_parameter_types();
            context.same_catalog_signature(&all, arguments)
        })
    }

    /// Whether this procedure runs with the privileges of its definer.
    pub fn procedure_security_definer(&self) -> Option<bool> {
        self.procedure
            .as_deref()
            .map(ProcedureMetadata::security_definer)
    }

    /// Procedure-local setting, including unknown session captures.
    pub fn procedure_setting(&self, name: &str) -> Option<&ProcedureSetting> {
        self.procedure.as_ref()?.setting(name)
    }

    /// Explicit automatic dependencies, independent of extension membership.
    pub fn procedure_extensions(&self) -> &[String] {
        self.procedure.as_ref().map_or(&[], |p| p.extensions())
    }

    fn procedure_mut(&mut self) -> &mut ProcedureMetadata {
        self.procedure.as_deref_mut().expect("resolved procedure")
    }

    pub(crate) fn depends_on_extension(&self, name: &str) -> bool {
        self.procedure_extensions()
            .iter()
            .any(|extension| extension == name)
    }
    pub(crate) fn retain_procedure_dependencies(&mut self, previous: &Self) {
        if let (Some(metadata), Some(original)) = (&mut self.procedure, &previous.procedure) {
            metadata.retain_dependencies(original);
        }
    }
    pub(super) fn add_procedure_dependency(&mut self, name: &str) {
        self.procedure_mut().add_dependency(name);
    }
    pub(super) fn remove_procedure_dependency(&mut self, name: &str) {
        self.procedure_mut().remove_dependency(name);
    }
    pub(super) fn move_procedure(&mut self, destination: &FullName) {
        self.name = destination.clone();
    }
    pub(super) fn apply_procedure_attribute(&mut self, attribute: &ProcedureAttribute) {
        attribute.apply_to(self.procedure_mut());
    }

    /// Actual routine kind (FUNCTION or PROCEDURE).
    pub const fn object_kind(&self) -> ObjectKind {
        self.object_kind
    }
    /// Whether this retained definition declares a procedure.
    pub fn is_procedure(&self) -> bool {
        self.object_kind == ObjectKind::PROCEDURE
    }

    /// Whether this retained definition declares an aggregate.
    pub fn is_aggregate(&self) -> bool {
        self.object_kind == ObjectKind::AGGREGATE || self.catalog_aggregate()
    }

    pub(crate) fn retain_privilege_declarations(&mut self, previous: &Self) {
        self.privilege_declarations
            .clone_from(&previous.privilege_declarations);
    }

    pub(crate) const fn set_builtin_properties(&mut self, aggregate: bool, returns_set: bool) {
        self.builtin_properties = Some((aggregate, returns_set));
    }

    pub(crate) const fn catalog_aggregate(&self) -> bool {
        matches!(self.builtin_properties, Some((true, _)))
    }

    /// Whether the catalog models a set or table result.
    #[must_use]
    pub fn catalog_returns_set(&self) -> bool {
        self.builtin_properties
            .map_or_else(|| self.is_table_function(), |(_, returns_set)| returns_set)
    }

    pub(crate) fn is_ordinary_scalar_cast_function(&self, context: &impl ParseContext) -> bool {
        if self.object_kind != ObjectKind::FUNCTION || self.catalog_returns_set() {
            return false;
        }
        if self.builtin_properties.is_some() {
            return self.overloads.get_at(0).is_some_and(|signature| {
                context.function_preserves_view_rows(&self.name, signature)
            });
        }
        true
    }

    /// Completed lookup for an explicitly declared language.
    #[must_use]
    pub const fn language(&self) -> Option<&OwnershipLookup> {
        self.language.as_ref()
    }

    pub(crate) fn language_dependency(&self) -> Option<&FullName> {
        let name = self.language()?.identity()?.name();
        if LanguageDefinition::is_system_required(name) {
            None
        } else {
            Some(name)
        }
    }

    pub(crate) fn split_definitions(&self) -> Vec<Self> {
        let mut definitions = Vec::new();
        for overload in &self.overloads {
            let mut definition = self.clone();
            definition.overloads = FunctionOverloadCollection::new(std::slice::from_ref(overload));
            definitions.push(definition);
        }
        definitions
    }
    pub(crate) fn append_bound_overloads(
        &self,
        key: &FullName,
        overloads: &mut FunctionOverloadCollection,
    ) {
        for overload in &self.overloads {
            let identity = OwnershipIdentity::with_arguments(
                self.object_kind,
                key,
                &overload.identity_arguments(),
            );
            overloads.push(&overload.clone().with_routine_identity(identity));
        }
    }

    pub(crate) fn ownership_identity(&self, key: &FullName) -> OwnershipIdentity {
        let arguments = self
            .overloads
            .get_at(0)
            .map_or_else(Vec::new, OverloadVariant::identity_arguments);
        OwnershipIdentity::with_arguments(self.object_kind, key, &arguments)
    }
}
