//! Installed functions and procedures.
use crate::{
    ast::ObjectKind,
    context::ParseContext,
    names::FullName,
    sem::{
        AggregateSupport, AlterFunction, AnalysisError, ArgumentBindingCollection,
        ColumnCollection, CreateFunction, FunctionOverloadCollection, FunctionVolatility,
        ObjectPrivilegeDeclaration, OverloadVariant, OwnerSpecification, OwnershipIdentity,
        OwnershipLookup, ParallelSafety, ProcedureAttribute, ProcedureSetting, SemanticVisitor,
        SourcePathWithSpan, TypeDefinition, TypeReference,
    },
};

/// A function or procedure in the routine catalog.
#[derive(Debug, Clone)]
pub struct Function {
    definition: CreateFunction,
}

impl Function {
    pub(crate) fn from_create_function(
        statement: &CreateFunction,
        _context: &impl ParseContext,
    ) -> Vec<Self> {
        Self::split(statement)
    }

    pub(crate) const fn from_definition(definition: CreateFunction) -> Self {
        Self { definition }
    }

    pub(crate) fn split_definitions(&self) -> Vec<Self> {
        Self::split(&self.definition)
    }

    fn split(statement: &CreateFunction) -> Vec<Self> {
        statement
            .split_definitions()
            .into_iter()
            .map(Self::from_definition)
            .collect()
    }

    pub(crate) fn previous_definition<'a>(
        &self,
        existing: &'a [Self],
        pending: &'a [Self],
    ) -> Option<&'a Self> {
        self.definition
            .previous_definition(existing, pending, |routine| &routine.definition)
    }

    pub(crate) fn previous_declaration<'a>(
        candidate: &CreateFunction,
        existing: &'a [Self],
        pending: &'a [CreateFunction],
    ) -> Option<&'a CreateFunction> {
        if let Some(previous) =
            candidate.previous_definition(existing, &[], |routine| &routine.definition)
        {
            return Some(&previous.definition);
        }
        candidate.previous_definition(&[], pending, |routine| routine)
    }

    /// Support functions and state for an aggregate.
    #[must_use]
    pub fn aggregate_support(&self) -> Option<&AggregateSupport> {
        self.definition.aggregate_support()
    }

    /// Whether analysis accepted the declaration for catalog application.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.definition.is_applicable()
    }

    /// Why the declaration was rejected, independent of diagnostic delivery.
    #[must_use]
    pub fn rejection_reason(&self) -> Option<&str> {
        self.definition.rejection_reason()
    }

    /// The implicit shell to register together with this declaration, if any.
    #[must_use]
    pub fn implicit_shell(&self) -> Option<&TypeDefinition> {
        self.definition.implicit_shell()
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        self.definition.privilege_declarations()
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.definition.append_privilege(declaration)
    }

    /// Parallel safety recorded for this definition, if available.
    #[must_use]
    pub const fn parallel_safety(&self) -> Option<ParallelSafety> {
        self.definition.parallel_safety()
    }

    /// Applied ALTER FUNCTION PARALLEL statements in source order.
    #[must_use]
    pub fn parallel_changes(&self) -> &[AlterFunction] {
        self.definition.parallel_changes()
    }

    /// Volatility recorded for this definition, if available.
    #[must_use]
    pub const fn volatility(&self) -> Option<FunctionVolatility> {
        self.definition.volatility()
    }

    pub(crate) fn apply_attributes(&mut self, statement: &AlterFunction) {
        self.definition.apply_attributes(statement)
    }

    /// Source of the declaration, when the catalog supplies one.
    #[must_use]
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.definition.source()
    }

    /// Owner recorded for this routine, if known.
    #[must_use]
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.definition.owner()
    }

    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.definition.change_owner(owner)
    }

    /// Declared overloads in candidate order.
    #[must_use]
    pub const fn overloads(&self) -> &FunctionOverloadCollection {
        self.definition.overloads()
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
        self.definition.resolve_overload(arg_types, context)
    }

    /// Columns retained for the set-returning declaration, in result order.
    #[must_use]
    pub const fn result_columns(&self) -> Option<&ColumnCollection> {
        self.definition.result_columns()
    }

    /// Whether the function has a retained table result.
    #[must_use]
    pub const fn is_table_function(&self) -> bool {
        self.definition.is_table_function()
    }

    /// Declared routine name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        self.definition.name()
    }

    pub(crate) fn matches_all_procedure_arguments(
        &self,
        arguments: &[Option<TypeReference>],
        context: &impl ParseContext,
    ) -> bool {
        self.definition
            .matches_all_procedure_arguments(arguments, context)
    }

    /// Whether this procedure runs with the privileges of its definer.
    #[must_use]
    pub fn procedure_security_definer(&self) -> Option<bool> {
        self.definition.procedure_security_definer()
    }

    /// Procedure-local setting, including unknown session captures.
    #[must_use]
    pub fn procedure_setting(&self, name: &str) -> Option<&ProcedureSetting> {
        self.definition.procedure_setting(name)
    }

    /// Explicit automatic dependencies, independent of extension membership.
    #[must_use]
    pub fn procedure_extensions(&self) -> &[String] {
        self.definition.procedure_extensions()
    }

    pub(crate) fn depends_on_extension(&self, name: &str) -> bool {
        self.definition.depends_on_extension(name)
    }

    pub(crate) fn retain_procedure_dependencies(&mut self, previous: &Self) {
        self.definition
            .retain_procedure_dependencies(&previous.definition)
    }

    pub(crate) fn add_procedure_dependency(&mut self, name: &str) {
        self.definition.add_procedure_dependency(name)
    }

    pub(crate) fn remove_procedure_dependency(&mut self, name: &str) {
        self.definition.remove_procedure_dependency(name)
    }

    pub(crate) fn move_procedure(&mut self, destination: &FullName) {
        self.definition.move_procedure(destination)
    }

    pub(crate) fn apply_procedure_attribute(&mut self, attribute: &ProcedureAttribute) {
        self.definition.apply_procedure_attribute(attribute)
    }

    /// Actual routine kind (FUNCTION or PROCEDURE).
    #[must_use]
    pub const fn object_kind(&self) -> ObjectKind {
        self.definition.object_kind()
    }

    /// Whether this retained definition declares a procedure.
    #[must_use]
    pub fn is_procedure(&self) -> bool {
        self.definition.is_procedure()
    }

    /// Whether this retained definition declares an aggregate.
    #[must_use]
    pub fn is_aggregate(&self) -> bool {
        self.definition.is_aggregate()
    }

    pub(crate) fn retain_privilege_declarations(&mut self, previous: &Self) {
        self.definition
            .retain_privilege_declarations(&previous.definition)
    }

    pub(crate) const fn set_builtin_properties(&mut self, aggregate: bool, returns_set: bool) {
        self.definition
            .set_builtin_properties(aggregate, returns_set)
    }

    pub(crate) const fn catalog_aggregate(&self) -> bool {
        self.definition.catalog_aggregate()
    }

    /// Whether the catalog models a set or table result.
    #[must_use]
    pub fn catalog_returns_set(&self) -> bool {
        self.definition.catalog_returns_set()
    }

    pub(crate) fn is_ordinary_scalar_cast_function(&self, context: &impl ParseContext) -> bool {
        self.definition.is_ordinary_scalar_cast_function(context)
    }

    /// Completed lookup for an explicitly declared language.
    #[must_use]
    pub const fn language(&self) -> Option<&OwnershipLookup> {
        self.definition.language()
    }

    pub(crate) fn language_dependency(&self) -> Option<&FullName> {
        self.definition.language_dependency()
    }

    pub(crate) fn visit_declared_types<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.definition.visit_declared_types(visitor)
    }

    pub(crate) fn append_bound_overloads(
        &self,
        key: &FullName,
        overloads: &mut FunctionOverloadCollection,
    ) {
        self.definition.append_bound_overloads(key, overloads)
    }

    pub(crate) fn ownership_identity(&self, key: &FullName) -> OwnershipIdentity {
        self.definition.ownership_identity(key)
    }
}
