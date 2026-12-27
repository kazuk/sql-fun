mod aggregate;
mod ddl;

pub use self::aggregate::AggregateSupport;
use crate::{
    ast::ObjectKind,
    context::TypeId,
    names::FullName,
    sem::{
        AnalysisError, ColumnCollection, FunctionOverloadCollection, FunctionVolatility,
        LanguageDefinition, OverloadVariant, OwnerSpecification, OwnershipIdentity,
        OwnershipLookup, ParallelSafety, ProcedureAttribute, ProcedureSetting, SemanticVisitor,
        SourcePathWithSpan, TypeDefinition,
    },
};

#[derive(Clone, Debug, Default)]
pub(crate) struct ProcedureMetadata {
    security_definer: bool,
    settings: std::collections::BTreeMap<String, ProcedureSetting>,
    extensions: Vec<String>,
}

impl ProcedureMetadata {
    pub(crate) const fn security_definer(&self) -> bool {
        self.security_definer
    }
    pub(crate) fn setting(&self, name: &str) -> Option<&ProcedureSetting> {
        self.settings.get(&name.to_ascii_lowercase())
    }
    pub(crate) fn extensions(&self) -> &[String] {
        &self.extensions
    }
    pub(crate) fn retain_dependencies(&mut self, previous: &Self) {
        self.extensions.clone_from(&previous.extensions);
    }
    pub(crate) fn add_dependency(&mut self, name: &str) {
        self.remove_dependency(name);
        self.extensions.push(name.to_owned());
    }
    pub(crate) fn remove_dependency(&mut self, name: &str) {
        self.extensions.retain(|extension| extension != name);
    }
    pub(crate) const fn set_procedure_security_definer(&mut self, enabled: bool) {
        self.security_definer = enabled;
    }
    pub(crate) fn set_procedure_setting(&mut self, name: &str, value: &ProcedureSetting) {
        self.settings.insert(name.to_owned(), value.clone());
    }
    pub(crate) fn reset_procedure_setting(&mut self, name: &str) {
        self.settings.remove(name);
    }
    pub(crate) fn reset_procedure_settings(&mut self) {
        self.settings.clear();
    }
}

/// Analyzed CREATE FUNCTION statement.
#[derive(Debug, Clone)]
pub struct CreateFunction {
    replace: bool,
    language: Option<OwnershipLookup>,
    outcome: FunctionDeclarationOutcome,
    parallel_safety: Option<ParallelSafety>,
    volatility: Option<FunctionVolatility>,
    source: Option<SourcePathWithSpan>,

    owner: Option<OwnerSpecification>,
    object_kind: ObjectKind,
    procedure: Option<Box<ProcedureMetadata>>,
    name: FullName,
    overloads: FunctionOverloadCollection,
    returning_columdef: Option<ColumnCollection>,
    builtin_properties: Option<(bool, bool)>,
    aggregate_support: Option<Box<aggregate::AggregateSupport>>,
}

#[derive(Debug, Clone)]
pub(crate) enum FunctionDeclarationOutcome {
    Applicable(Option<Box<ImplicitShell>>),
    Rejected(String),
}

#[derive(Debug, Clone)]
pub(crate) struct ImplicitShell {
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
        self.outcome.is_applicable()
    }

    /// Why the declaration was rejected, independent of diagnostic delivery.
    pub fn rejection_reason(&self) -> Option<&str> {
        self.outcome.rejection_reason()
    }

    /// The implicit shell to register together with this declaration, if any.
    pub fn implicit_shell(&self) -> Option<&TypeDefinition> {
        self.outcome.implicit_shell()
    }

    pub(crate) fn implicit_shell_id(&self) -> Option<TypeId> {
        self.outcome.shell().map(|shell| shell.id)
    }
}

impl FunctionDeclarationOutcome {
    pub(crate) const fn is_applicable(&self) -> bool {
        matches!(self, Self::Applicable(_))
    }
    pub(crate) fn rejection_reason(&self) -> Option<&str> {
        match self {
            Self::Applicable(_) => None,
            Self::Rejected(reason) => Some(reason),
        }
    }
    pub(crate) fn implicit_shell(&self) -> Option<&TypeDefinition> {
        self.shell().map(|shell| &shell.definition)
    }
    fn shell(&self) -> Option<&ImplicitShell> {
        match self {
            Self::Applicable(shell) => shell.as_deref(),
            Self::Rejected(_) => None,
        }
    }
}

impl CreateFunction {
    pub(crate) const fn outcome(&self) -> &FunctionDeclarationOutcome {
        &self.outcome
    }
    pub(crate) fn procedure_metadata(&self) -> Option<&ProcedureMetadata> {
        self.procedure.as_deref()
    }
    pub(crate) const fn builtin_properties(&self) -> Option<(bool, bool)> {
        self.builtin_properties
    }
    pub(crate) const fn raw_result_columns(&self) -> Option<&ColumnCollection> {
        self.returning_columdef.as_ref()
    }
}

impl CreateFunction {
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

    /// Volatility recorded for this definition, if available.
    pub const fn volatility(&self) -> Option<FunctionVolatility> {
        self.volatility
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
            source: None,
            builtin_properties: None,
            aggregate_support: None,
            owner: None,
            object_kind: ObjectKind::from(20),
            procedure: None,
            name: name.clone(),
            overloads: overloads.clone(),
            returning_columdef: returning_columns.clone(),
        }
    }

    /// list function overload (Using in builtin / extensions only)
    #[must_use]
    pub const fn overloads(&self) -> &FunctionOverloadCollection {
        &self.overloads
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
    pub(crate) fn previous_definition<'a, T>(
        &self,
        existing: &'a [T],
        pending: &'a [T],
        definition: impl Fn(&T) -> &Self,
    ) -> Option<&'a T> {
        for definitions in [existing, pending] {
            for previous in definitions {
                if self.same_signature(definition(previous)) {
                    return Some(previous);
                }
            }
        }
        None
    }
    fn same_signature(&self, other: &Self) -> bool {
        self.overloads
            .same_first_identity_signature(&other.overloads)
    }
    pub(crate) fn can_replace(&self, other: &Self) -> bool {
        self.can_replace_parts(
            other.object_kind,
            other.catalog_aggregate(),
            other.raw_result_columns(),
            &other.overloads,
        )
    }
    pub(crate) fn can_replace_parts(
        &self,
        kind: ObjectKind,
        aggregate: bool,
        columns: Option<&ColumnCollection>,
        overloads: &FunctionOverloadCollection,
    ) -> bool {
        self.object_kind == kind
            && self.catalog_aggregate() == aggregate
            && self.returning_columdef.as_ref() == columns
            && self.overloads.get_at(0).map(OverloadVariant::ret_type)
                == overloads.get_at(0).map(OverloadVariant::ret_type)
    }
    pub(crate) fn with_procedure_kind(mut self, procedure: bool) -> Self {
        if procedure {
            self.object_kind = ObjectKind::PROCEDURE;
            self.procedure = Some(Box::default());
        }
        self
    }

    fn procedure_mut(&mut self) -> &mut ProcedureMetadata {
        self.procedure.as_deref_mut().expect("resolved procedure")
    }

    pub(crate) fn apply_procedure_attribute(&mut self, attribute: &ProcedureAttribute) {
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

    pub(crate) const fn set_builtin_properties(&mut self, aggregate: bool, returns_set: bool) {
        self.builtin_properties = Some((aggregate, returns_set));
    }

    pub(crate) const fn catalog_aggregate(&self) -> bool {
        matches!(self.builtin_properties, Some((true, _)))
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

    pub(crate) fn split_definitions(&self) -> Vec<Self> {
        let mut definitions = Vec::new();
        for overload in &self.overloads {
            let mut definition = self.clone();
            definition.overloads = FunctionOverloadCollection::new(std::slice::from_ref(overload));
            definitions.push(definition);
        }
        definitions
    }

    pub(crate) fn ownership_identity(&self, key: &FullName) -> OwnershipIdentity {
        let arguments = self
            .overloads
            .get_at(0)
            .map_or_else(Vec::new, OverloadVariant::identity_arguments);
        OwnershipIdentity::with_arguments(self.object_kind, key, &arguments)
    }
}
