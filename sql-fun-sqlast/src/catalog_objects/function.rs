//! Installed functions and procedures.
use crate::{
    ast::ObjectKind,
    context::{ParseContext, RoutineId},
    names::FullName,
    sem::{
        AggregateSupport, AlterFunction, AnalysisError, ArgumentBindingCollection,
        ColumnCollection, CreateFunction, FunctionDeclarationOutcome, FunctionOverloadCollection,
        FunctionVolatility, LanguageDefinition, ObjectPrivilegeDeclaration, OverloadVariant,
        OwnerSpecification, OwnershipIdentity, OwnershipLookup, ParallelSafety, ProcedureAttribute,
        ProcedureMetadata, ProcedureSetting, SemanticVisitor, SourcePathWithSpan, TypeDefinition,
        TypeReference,
    },
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct BuiltinFunctionProperties {
    aggregate: bool,
    returns_set: bool,
}

impl BuiltinFunctionProperties {
    pub(crate) const fn new(aggregate: bool, returns_set: bool) -> Self {
        Self {
            aggregate,
            returns_set,
        }
    }

    pub(crate) const fn aggregate(&self) -> bool {
        self.aggregate
    }

    const fn returns_set(&self) -> bool {
        self.returns_set
    }
}

/// A function or procedure in the routine catalog.
#[derive(Debug, Clone)]
pub struct Function {
    language: Option<OwnershipLookup>,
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
    builtin_properties: Option<BuiltinFunctionProperties>,
    aggregate_support: Option<Box<AggregateSupport>>,
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    replace: bool,
    outcome: FunctionDeclarationOutcome,
}

impl Function {
    pub(crate) fn from_create_function(
        statement: &CreateFunction,
        _context: &impl ParseContext,
    ) -> Vec<Self> {
        Self::split(statement)
    }

    pub(crate) fn from_definition(definition: &CreateFunction) -> Self {
        Self {
            language: definition.language().cloned(),
            parallel_safety: definition.parallel_safety(),
            volatility: definition.volatility(),
            parallel_changes: Vec::new(),
            source: definition.source().cloned(),
            owner: definition.owner().cloned(),
            object_kind: definition.object_kind(),
            procedure: definition.procedure_metadata().cloned().map(Box::new),
            name: definition.name().clone(),
            overloads: definition.overloads().clone(),
            returning_columdef: definition.raw_result_columns().cloned(),
            builtin_properties: definition.builtin_properties(),
            aggregate_support: definition.aggregate_support().cloned().map(Box::new),
            privilege_declarations: Vec::new(),
            replace: definition.replace(),
            outcome: definition.outcome().clone(),
        }
    }

    pub(crate) fn with_routine_id(mut self, id: RoutineId) -> Self {
        self.overloads = self.overloads.with_routine_id(id);
        self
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

    fn split(statement: &CreateFunction) -> Vec<Self> {
        statement
            .split_definitions()
            .into_iter()
            .map(|definition| Self::from_definition(&definition))
            .collect()
    }

    pub(crate) fn previous_definition<'a>(
        &self,
        existing: &'a [Self],
        pending: &'a [Self],
    ) -> Option<&'a Self> {
        for definitions in [existing, pending] {
            for previous in definitions {
                if self
                    .overloads
                    .same_first_identity_signature(&previous.overloads)
                {
                    return Some(previous);
                }
            }
        }
        None
    }

    pub(crate) fn previous_declaration<'a>(
        candidate: &CreateFunction,
        existing: &'a [Self],
        pending: &'a [CreateFunction],
    ) -> Option<&'a dyn FunctionDeclaration> {
        if let Some(previous) = Self::find_declaration(candidate, existing) {
            return Some(previous);
        }
        Self::find_declaration(candidate, pending)
            .map(|previous| previous as &dyn FunctionDeclaration)
    }

    fn find_declaration<'a, T: FunctionDeclaration>(
        candidate: &CreateFunction,
        declarations: &'a [T],
    ) -> Option<&'a T> {
        declarations
            .iter()
            .find(|previous| previous.matches_signature(candidate))
    }

    /// Whether the declaration requested replacement of an existing routine.
    #[must_use]
    pub const fn replace(&self) -> bool {
        self.replace
    }

    /// Support functions and state for an aggregate.
    #[must_use]
    pub fn aggregate_support(&self) -> Option<&AggregateSupport> {
        self.aggregate_support.as_deref()
    }

    /// Whether analysis accepted the declaration for catalog application.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.outcome.is_applicable()
    }

    /// Why the declaration was rejected, independent of diagnostic delivery.
    #[must_use]
    pub fn rejection_reason(&self) -> Option<&str> {
        self.outcome.rejection_reason()
    }

    /// The implicit shell to register together with this declaration, if any.
    #[must_use]
    pub fn implicit_shell(&self) -> Option<&TypeDefinition> {
        self.outcome.implicit_shell()
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    /// Parallel safety recorded for this definition, if available.
    #[must_use]
    pub const fn parallel_safety(&self) -> Option<ParallelSafety> {
        self.parallel_safety
    }

    /// Applied ALTER FUNCTION PARALLEL statements in source order.
    #[must_use]
    pub fn parallel_changes(&self) -> &[AlterFunction] {
        &self.parallel_changes
    }

    /// Volatility recorded for this definition, if available.
    #[must_use]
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
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    /// Owner recorded for this routine, if known.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    /// Declared overloads in candidate order.
    #[must_use]
    pub const fn overloads(&self) -> &FunctionOverloadCollection {
        &self.overloads
    }

    /// Resolve an overload for the supplied argument types.
    #[must_use]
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

    /// Declared routine name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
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
    #[must_use]
    pub fn procedure_security_definer(&self) -> Option<bool> {
        self.procedure
            .as_deref()
            .map(ProcedureMetadata::security_definer)
    }

    /// Procedure-local setting, including unknown session captures.
    #[must_use]
    pub fn procedure_setting(&self, name: &str) -> Option<&ProcedureSetting> {
        self.procedure.as_ref()?.setting(name)
    }

    /// Explicit automatic dependencies, independent of extension membership.
    #[must_use]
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

    pub(crate) fn add_procedure_dependency(&mut self, name: &str) {
        self.procedure_mut().add_dependency(name);
    }

    pub(crate) fn remove_procedure_dependency(&mut self, name: &str) {
        self.procedure_mut().remove_dependency(name);
    }

    pub(crate) fn move_routine(&mut self, destination: &FullName) {
        self.name = destination.clone();
    }

    pub(crate) fn apply_procedure_attribute(&mut self, attribute: &ProcedureAttribute) {
        attribute.apply_to(self.procedure_mut());
    }

    /// Actual routine kind (FUNCTION or PROCEDURE).
    #[must_use]
    pub const fn object_kind(&self) -> ObjectKind {
        self.object_kind
    }

    /// Whether this retained definition declares a procedure.
    #[must_use]
    pub fn is_procedure(&self) -> bool {
        self.object_kind == ObjectKind::PROCEDURE
    }

    /// Whether this retained definition declares an aggregate.
    #[must_use]
    pub fn is_aggregate(&self) -> bool {
        self.object_kind == ObjectKind::AGGREGATE || self.catalog_aggregate()
    }

    pub(crate) fn retain_privilege_declarations(&mut self, previous: &Self) {
        self.privilege_declarations
            .clone_from(&previous.privilege_declarations);
    }

    pub(crate) const fn set_builtin_properties(&mut self, aggregate: bool, returns_set: bool) {
        self.builtin_properties = Some(BuiltinFunctionProperties::new(aggregate, returns_set));
    }

    pub(crate) const fn catalog_aggregate(&self) -> bool {
        if let Some(properties) = &self.builtin_properties {
            properties.aggregate()
        } else {
            false
        }
    }

    /// Whether the catalog models a set or table result.
    #[must_use]
    pub const fn catalog_returns_set(&self) -> bool {
        if let Some(properties) = &self.builtin_properties {
            properties.returns_set()
        } else {
            self.is_table_function()
        }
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
        let name = self.language()?.identity()?.legacy_name()?;
        if LanguageDefinition::is_system_required(name) {
            None
        } else {
            Some(name)
        }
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

pub(crate) trait FunctionDeclaration {
    fn kind(&self) -> ObjectKind;
    fn aggregate(&self) -> bool;
    fn result_columns_for_replacement(&self) -> Option<&ColumnCollection>;
    fn declared_overloads(&self) -> &FunctionOverloadCollection;
    fn language_dependency(&self) -> Option<&FullName>;

    fn matches_signature(&self, candidate: &CreateFunction) -> bool {
        self.declared_overloads()
            .same_first_identity_signature(candidate.overloads())
    }

    fn can_be_replaced_by(&self, candidate: &CreateFunction) -> bool {
        self.kind() == candidate.object_kind()
            && self.aggregate() == candidate.catalog_aggregate()
            && self.result_columns_for_replacement() == candidate.raw_result_columns()
            && self
                .declared_overloads()
                .get_at(0)
                .map(OverloadVariant::ret_type)
                == candidate
                    .overloads()
                    .get_at(0)
                    .map(OverloadVariant::ret_type)
    }
}

impl FunctionDeclaration for Function {
    fn kind(&self) -> ObjectKind {
        self.object_kind()
    }
    fn aggregate(&self) -> bool {
        self.catalog_aggregate()
    }
    fn result_columns_for_replacement(&self) -> Option<&ColumnCollection> {
        self.returning_columdef.as_ref()
    }
    fn declared_overloads(&self) -> &FunctionOverloadCollection {
        self.overloads()
    }
    fn language_dependency(&self) -> Option<&FullName> {
        Self::language_dependency(self)
    }
}

impl FunctionDeclaration for CreateFunction {
    fn kind(&self) -> ObjectKind {
        self.object_kind()
    }
    fn aggregate(&self) -> bool {
        self.catalog_aggregate()
    }
    fn result_columns_for_replacement(&self) -> Option<&ColumnCollection> {
        self.raw_result_columns()
    }
    fn declared_overloads(&self) -> &FunctionOverloadCollection {
        self.overloads()
    }
    fn language_dependency(&self) -> Option<&FullName> {
        Self::language_dependency(self)
    }
}
