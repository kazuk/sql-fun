use crate::catalog_objects::Type;
use std::sync::Arc;

use crate::sem::traversal::SemanticVisitor;
use crate::{
    ast::{
        ObjectKind, ObjectTarget, TypeName,
        create_cast::{
            CastContext as AstCastContext, CastMethod as AstCastMethod, CreateCast as AstCreateCast,
        },
    },
    context::ParseContext,
    sem::{
        AnalysisError, AnalysisProblem, OwnershipIdentity, PgBuiltInType, TypeReference,
        ownership::RequestedIdentity,
    },
};

/// Declaration facts for a catalog cast keyed by its source and target types.
#[derive(Debug, Clone)]
pub struct CastDefinition {
    cast_context: CastContext,
    method: Option<CastMethod>,
    function: Option<CastFunction>,
}

/// Conversion mechanism of a declared cast.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub enum CastMethod {
    /// Invoke a conversion function.
    #[serde(rename = "f")]
    Function,
    /// Reuse the binary representation.
    #[serde(rename = "b")]
    Binary,
    /// Chain output and input functions.
    #[serde(rename = "i")]
    InOut,
}

/// type cast context
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CastContext {
    /// implicit and prefeerd
    ImplicitPrefeerd,
    /// implicit
    Implicit,
    /// assignment
    Assignment,
    /// explicit
    Explicit,
    /// non-conversion (same type)
    NoConversion,
}

#[derive(Debug, Clone)]
pub(crate) enum CastFunction {
    Builtin(Arc<str>),
    Schema(Arc<OwnershipIdentity>),
}

impl CastFunction {
    fn may_return_null_for_non_null_input(&self, context: &impl ParseContext) -> bool {
        match self {
            Self::Builtin(signature) => {
                matches!(
                    signature.as_ref(),
                    "int2(jsonb)" | "int4(jsonb)" | "int8(jsonb)"
                ) && context
                    .postgres_version()
                    .is_some_and(|version| matches!(version.major(), 18 | 19))
            }
            Self::Schema(_) => true,
        }
    }
}

impl CastDefinition {
    /// Create a declaration with no specified conversion method.
    #[must_use]
    pub const fn new(cast_context: CastContext) -> Self {
        Self {
            cast_context,
            method: None,
            function: None,
        }
    }

    pub(crate) fn declared(cast_context: CastContext, method: CastMethod) -> Self {
        Self {
            method: Some(method),
            ..Self::new(cast_context)
        }
    }

    pub(crate) fn function(cast_context: CastContext, function: CastFunction) -> Self {
        Self {
            function: Some(function),
            ..Self::declared(cast_context, CastMethod::Function)
        }
    }

    /// Conversion mechanism recorded on the declaration.
    #[must_use]
    pub const fn method(&self) -> Option<CastMethod> {
        self.method
    }

    /// Original builtin conversion signature, if recorded.
    #[must_use]
    pub fn builtin_signature(&self) -> Option<&str> {
        match &self.function {
            Some(CastFunction::Builtin(signature)) => Some(signature),
            _ => None,
        }
    }

    /// Backing routine for a schema-declared function cast.
    pub fn schema_function(&self) -> Option<&OwnershipIdentity> {
        match &self.function {
            Some(CastFunction::Schema(identity)) => Some(identity),
            _ => None,
        }
    }

    pub(crate) const fn has_conversion_method(&self) -> bool {
        self.method.is_some()
    }

    pub(crate) const fn is_implicit_binary(&self) -> bool {
        self.use_in_implicit() && matches!(self.method, Some(CastMethod::Binary))
    }

    /// Whether the declaration is eligible for explicit coercion.
    #[must_use]
    pub const fn use_in_explicit(&self) -> bool {
        self.cast_context.use_in_explicit()
    }

    /// Whether the declaration is eligible for implicit coercion.
    #[must_use]
    pub const fn use_in_implicit(&self) -> bool {
        self.cast_context.use_in_implicit()
    }

    /// Declared coercion context.
    #[must_use]
    pub const fn context(&self) -> CastContext {
        self.cast_context
    }
}

#[derive(Debug, Clone)]
enum CastOperation {
    Identity,
    InOut,
    Direct(CastDefinition),
    Domain(Box<ResolvedCast>),
    ArrayElements(Box<ResolvedCast>),
}

/// A conversion selected for a type pair, including operations derived from a declaration.
#[derive(Debug, Clone)]
pub struct ResolvedCast {
    context: CastContext,
    operation: CastOperation,
    implicit_binary: bool,
}

impl ResolvedCast {
    pub(crate) const fn identity() -> Self {
        Self {
            context: CastContext::NoConversion,
            operation: CastOperation::Identity,
            implicit_binary: false,
        }
    }

    pub(crate) const fn in_out(context: CastContext) -> Self {
        Self {
            context,
            operation: CastOperation::InOut,
            implicit_binary: false,
        }
    }

    pub(crate) fn direct(definition: &CastDefinition) -> Self {
        Self {
            context: definition.context(),
            operation: CastOperation::Direct(definition.clone()),
            implicit_binary: definition.is_implicit_binary(),
        }
    }

    pub(crate) fn domain(self, context: CastContext) -> Self {
        Self {
            context,
            operation: CastOperation::Domain(Box::new(self)),
            implicit_binary: false,
        }
    }

    pub(crate) fn array_elements(self) -> Self {
        let context = self.context;
        let implicit_binary = self.implicit_binary;
        Self {
            context,
            operation: CastOperation::ArrayElements(Box::new(self)),
            implicit_binary,
        }
    }

    pub(crate) fn derived_array_elements(self, context: CastContext) -> Self {
        Self {
            context,
            operation: CastOperation::ArrayElements(Box::new(self)),
            implicit_binary: false,
        }
    }

    /// Selected coercion context, including any adjustment made by a derived operation.
    pub const fn context(&self) -> CastContext {
        self.context
    }

    /// Whether the selected operation is available in an implicit coercion.
    pub const fn use_in_implicit(&self) -> bool {
        self.context.use_in_implicit()
    }

    /// Whether the selected operation uses the preferred implicit conversion.
    pub const fn is_implicit_preferred(&self) -> bool {
        self.context.is_implicit_preferred()
    }

    /// Whether the selected operation is an identity conversion.
    pub const fn is_no_conversion(&self) -> bool {
        self.context.is_no_conversion()
    }

    pub(crate) const fn is_implicit_binary(&self) -> bool {
        self.implicit_binary
    }

    pub(crate) fn schema_function(&self) -> Option<&Arc<OwnershipIdentity>> {
        match &self.operation {
            CastOperation::Direct(definition) => match &definition.function {
                Some(CastFunction::Schema(identity)) => Some(identity),
                _ => None,
            },
            CastOperation::Domain(inner) | CastOperation::ArrayElements(inner) => {
                inner.schema_function()
            }
            CastOperation::Identity | CastOperation::InOut => None,
        }
    }

    pub(crate) fn may_return_null_for_non_null_input(&self, context: &impl ParseContext) -> bool {
        match &self.operation {
            CastOperation::Direct(definition) => definition
                .function
                .as_ref()
                .is_some_and(|function| function.may_return_null_for_non_null_input(context)),
            CastOperation::Domain(inner) => inner.may_return_null_for_non_null_input(context),
            CastOperation::ArrayElements(_) | CastOperation::Identity | CastOperation::InOut => {
                false
            }
        }
    }

    /// The declaration selected by a direct conversion.
    pub const fn declaration(&self) -> Option<&CastDefinition> {
        match &self.operation {
            CastOperation::Direct(definition) => Some(definition),
            _ => None,
        }
    }

    /// The operation applied to each input element, if this is an array conversion.
    pub fn element_conversion(&self) -> Option<&Self> {
        match &self.operation {
            CastOperation::ArrayElements(element) => Some(element),
            CastOperation::Domain(inner) => inner.element_conversion(),
            _ => None,
        }
    }
}

impl CastContext {
    /// Construct a context for an exact type match.
    pub(crate) const fn no_conversion() -> Self {
        Self::NoConversion
    }

    /// Construct an implicit conversion context.
    pub(crate) const fn implicit() -> Self {
        Self::Implicit
    }

    /// Construct a preferred implicit context for semantic test fixtures.
    #[cfg(test)]
    pub(crate) const fn implicit_preferred() -> Self {
        Self::ImplicitPrefeerd
    }

    /// Construct an explicit cast context.
    pub(crate) const fn explicit() -> Self {
        Self::Explicit
    }

    /// Construct an assignment cast context.
    pub(crate) const fn assignment() -> Self {
        Self::Assignment
    }

    /// cast is defined, always use explicit
    #[must_use]
    pub const fn use_in_explicit(&self) -> bool {
        true
    }

    /// use in implicit
    #[must_use]
    pub const fn use_in_implicit(&self) -> bool {
        matches!(
            self,
            Self::Implicit | Self::ImplicitPrefeerd | Self::NoConversion
        )
    }

    /// use in assignment context
    #[must_use]
    pub const fn use_in_assignment(&self) -> bool {
        matches!(
            self,
            Self::Implicit | Self::ImplicitPrefeerd | Self::Assignment | Self::NoConversion
        )
    }

    /// Higher score means better match in overload resolution.
    #[must_use]
    pub const fn overload_priority_score(&self) -> i32 {
        match self {
            Self::NoConversion => 10,
            Self::ImplicitPrefeerd => 9,
            Self::Implicit => 5,
            // can not to use in overload resolution
            _ => 0,
        }
    }

    /// type cast is implicit
    #[must_use]
    pub const fn is_implicit(&self) -> bool {
        matches!(self, Self::Implicit | Self::ImplicitPrefeerd)
    }

    /// test cast is implicit and prefeered
    #[must_use]
    pub const fn is_implicit_preferred(&self) -> bool {
        matches!(self, Self::ImplicitPrefeerd)
    }

    /// test cast is non-conversion
    #[must_use]
    pub const fn is_no_conversion(&self) -> bool {
        matches!(self, Self::NoConversion)
    }
}

/// Analyzed CREATE CAST declaration.
#[derive(Debug, Clone)]
pub struct CreateCast {
    source: TypeReference,
    target: TypeReference,
    definition: CastDefinition,
}

impl CreateCast {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        let (source, target, _) = self.entry();
        visitor.schema_type(source)?;
        visitor.schema_type(target)
    }

    pub(crate) const fn new(
        source: TypeReference,
        target: TypeReference,
        definition: CastDefinition,
    ) -> Self {
        Self {
            source,
            target,
            definition,
        }
    }

    pub(crate) const fn entry(&self) -> (&TypeReference, &TypeReference, &CastDefinition) {
        (&self.source, &self.target, &self.definition)
    }
}

impl CreateCast {
    pub(crate) fn analyze(
        ast: &AstCreateCast,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        match Self::validated(ast, context) {
            Ok(declaration) => {
                let domain = if Self::is_domain(&declaration.source, context) {
                    Some("source")
                } else if Self::is_domain(&declaration.target, context) {
                    Some("target")
                } else {
                    None
                };
                if let Some(endpoint) = domain {
                    context.report_analysis_problem(AnalysisProblem::IgnoredDomainCast(
                        format!(
                            "cast will be ignored because the {endpoint} data type is a domain"
                        ),
                        None,
                    ))?;
                }
                if matches!(declaration.definition.method, Some(CastMethod::Binary)) {
                    context.report_analysis_problem(
                        AnalysisProblem::UnverifiedBinaryCastCompatibility(None),
                    )?;
                }
                Ok(Some(declaration))
            }
            Err(AnalysisError::UnexpectedInput(reason)) => {
                context.report_analysis_problem(AnalysisProblem::InvalidCastDeclaration(
                    reason, None,
                ))?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn is_domain(reference: &TypeReference, context: &impl ParseContext) -> bool {
        reference.is_array() != Some(true)
            && reference
                .definition_from_catalog(context)
                .is_some_and(Type::is_domain)
    }

    fn validated(
        ast: &AstCreateCast,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let source = Self::resolve_type(ast.source(), context)?.bind_in(context);
        let target = Self::resolve_type(ast.target(), context)?.bind_in(context);
        if source.binding_failed() || target.binding_failed() {
            return Err(Self::invalid("cast type does not exist"));
        }
        if context.has_bound_cast(&source, &target) {
            return Err(Self::invalid("cast already exists"));
        }
        let coercion = match ast.context() {
            AstCastContext::Explicit => CastContext::explicit(),
            AstCastContext::Assignment => CastContext::assignment(),
            AstCastContext::Implicit => CastContext::implicit(),
        };
        let definition = match ast.method() {
            AstCastMethod::Function(function) => CastDefinition::function(
                coercion,
                CastFunction::Schema(Arc::new(Self::validate_function(
                    function, &source, &target, context,
                )?)),
            ),
            AstCastMethod::Binary => CastDefinition::declared(coercion, CastMethod::Binary),
            AstCastMethod::InOut => CastDefinition::declared(coercion, CastMethod::InOut),
        };
        if source == target && !matches!(definition.method, Some(CastMethod::Function)) {
            return Err(Self::invalid(
                "source data type and target data type are the same",
            ));
        }
        Ok(Self::new(source, target, definition))
    }

    fn resolve_type(
        ast: &TypeName,
        context: &mut impl ParseContext,
    ) -> Result<TypeReference, AnalysisError> {
        let reference = OwnershipIdentity::argument_type_from_ast(ast, context)?
            .ok_or_else(|| Self::invalid("cast type does not exist"))?;
        let definition = reference.definition_from_catalog(context);
        if definition.is_some_and(|ty| {
            ty.is_shell()
                || (ty.is_builtin()
                    && ty
                        .intrinsic_category()
                        .is_some_and(|category| category.code() == 'P'))
        }) {
            return Err(Self::invalid(
                "cast endpoint must be a defined non-pseudo type",
            ));
        }
        Ok(reference)
    }

    fn validate_function(
        function: &ObjectTarget,
        source: &TypeReference,
        target: &TypeReference,
        context: &mut impl ParseContext,
    ) -> Result<OwnershipIdentity, AnalysisError> {
        let request =
            RequestedIdentity::from_ast_object_target(function, ObjectKind::FUNCTION, context)?;
        let lookup = request.resolve_routine(context);
        let identity = lookup
            .identity()
            .ok_or_else(|| Self::invalid("cast function could not be resolved"))?;
        let definition = context
            .exact_routine_definition(identity)
            .ok_or_else(|| Self::invalid("cast function could not be resolved"))?;
        if !definition.is_ordinary_scalar_cast_function(context) {
            return Err(Self::invalid(
                "cast function must be an ordinary non-set-returning function",
            ));
        }
        let arguments = identity.arguments().unwrap_or_default();
        if !(1..=3).contains(&arguments.len()) {
            return Err(Self::invalid(
                "cast function must take one to three arguments",
            ));
        }
        if source == target && arguments.len() < 2 {
            return Err(Self::invalid(
                "source data type and target data type are the same",
            ));
        }
        if arguments.get(1).is_some_and(|argument| {
            !argument
                .as_ref()
                .is_some_and(|ty| ty.same_catalog_type(&PgBuiltInType::int4(), context))
        }) || arguments.get(2).is_some_and(|argument| {
            !argument
                .as_ref()
                .is_some_and(|ty| ty.same_catalog_type(&PgBuiltInType::bool(), context))
        }) {
            return Err(Self::invalid(
                "second and third cast function arguments must be integer and boolean",
            ));
        }
        if !arguments[0]
            .as_ref()
            .is_some_and(|argument| source.is_binary_coercible_to(argument, context))
        {
            return Err(Self::invalid(
                "cast function input is not binary-coercible from source type",
            ));
        }
        let result = definition.overloads().common_scalar_result();
        if !result
            .as_ref()
            .is_some_and(|result| result.is_binary_coercible_to(target, context))
        {
            return Err(Self::invalid(
                "cast function result is not binary-coercible to target type",
            ));
        }
        Ok(identity.clone())
    }

    fn invalid(reason: &str) -> AnalysisError {
        AnalysisError::unexpected_input_error(&format!("invalid CREATE CAST: {reason}"))
    }
}

#[cfg(test)]
mod application_tests {
    use crate::{
        context::ParseContext,
        names::FullName,
        sem::{TypeReference, cast_resolution::CastResolution},
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };

    #[rstest::rstest]
    #[case("", false, false)]
    #[case("AS ASSIGNMENT", true, false)]
    #[case("AS IMPLICIT", true, true)]
    fn published_context_survives_freezing(
        #[case] clause: &str,
        #[case] assignment: bool,
        #[case] implicit: bool,
        #[values(
            "WITH INOUT",
            "WITHOUT FUNCTION",
            "WITH FUNCTION public.cast_value(public.cast_a)"
        )]
        method: &str,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE TYPE public.cast_a AS ENUM ('ok')",
        )?
        .into_context();
        let context = apply_ownership_sql(context, "CREATE TYPE public.cast_b AS ENUM ('ok')")?
            .into_context();
        let source =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "cast_a"), false);
        let target =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "cast_b"), false);

        let context = if method.starts_with("WITH FUNCTION") {
            apply_ownership_sql(
                context,
                "CREATE FUNCTION public.cast_value(public.cast_a) RETURNS public.cast_b LANGUAGE SQL STRICT AS 'SELECT NULL::public.cast_b'",
            )?
            .into_context()
        } else {
            context
        };
        let declaration = format!("CREATE CAST (public.cast_a AS public.cast_b) {method} {clause}");
        let context = apply_ownership_sql(context, &declaration)?.into_context();
        let binary = method == "WITHOUT FUNCTION";
        if binary {
            let [problem] = context.problems() else {
                panic!("expected one binary cast warning");
            };
            assert_eq!(problem.code(), "unverified_binary_cast_compatibility");
            assert_eq!(
                problem.severity(),
                sql_fun_core::analysis_problem::DiagnosticSeverity::Warning
            );
        } else {
            assert!(context.problems().is_empty());
        }
        let frozen = context.freeze();
        let layer = schema_layer(std::path::Path::new("later.sql"), &frozen);
        assert!(layer.has_bound_cast(&source, &target));
        assert!(!layer.has_bound_cast(&target, &source));
        let cast = layer
            .get_explicit_cast(&source, &target)
            .expect("published cast");
        let selected = cast.declaration().expect("direct declaration");
        assert_eq!(
            matches!(selected.method, Some(super::CastMethod::Binary)),
            binary
        );
        if method.starts_with("WITH FUNCTION") {
            let function = selected.schema_function().expect("backing overload");
            assert_eq!(
                function.arguments(),
                Some([Some(source.bind_in(&layer))].as_slice())
            );
        } else {
            assert!(selected.schema_function().is_none());
        }
        assert_eq!(
            layer.get_assignment_cast(&source, &target).is_some(),
            assignment
        );
        assert_eq!(
            layer.get_implicit_cast(&source, &target).is_some(),
            implicit
        );

        let duplicate = apply_ownership_sql(layer, &declaration)?.into_context();
        assert_eq!(duplicate.problems()[0].code(), "invalid_cast_declaration");
        assert_eq!(
            duplicate.get_implicit_cast(&source, &target).is_some(),
            implicit
        );
        Ok(())
    }
}
