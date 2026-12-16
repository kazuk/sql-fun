use crate::{
    ast::{ObjectKind, ObjectTarget, TypeName, create_transform::CreateTransform},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, FunctionVolatility, LanguageDefinition, OwnershipIdentity,
        OwnershipLookup, TypeReference, ownership::RequestedIdentity,
    },
};
use sql_fun_core::analysis_problem::QueryAnalysisStage;

/// A bound type (including its array qualifier) and exact procedural language.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct TransformIdentity {
    data_type: TypeReference,
    language: FullName,
}

impl TransformIdentity {
    /// The transform's bound PostgreSQL type.
    pub const fn data_type(&self) -> &TypeReference {
        &self.data_type
    }

    /// The database-wide language name.
    pub const fn language(&self) -> &FullName {
        &self.language
    }

    pub(crate) fn member(&self) -> OwnershipIdentity {
        OwnershipIdentity::with_arguments(
            ObjectKind::TRANSFORM,
            &self.language,
            &[Some(self.data_type.clone())],
        )
    }

    pub(crate) fn from_member(member: &OwnershipIdentity) -> Option<Self> {
        let [Some(data_type)] = member.arguments()? else {
            return None;
        };
        Some(Self {
            data_type: data_type.clone(),
            language: member.name().clone(),
        })
    }

    fn resolve(
        ty: &TypeName,
        language: &str,
        context: &impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let language = FullName::from_local_name(language);
        let data_type = OwnershipIdentity::argument_type_from_ast(ty, context)?;
        let Some(data_type) = data_type else {
            return Ok(None);
        };
        let lookup = LanguageDefinition::resolve(&language, context);
        Ok(lookup.identity().map(|identity| Self {
            data_type: data_type.bind_in(context),
            language: identity.name().clone(),
        }))
    }

    pub(crate) fn lookup(
        ty: &TypeName,
        language: &str,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        if let Some(identity) = Self::resolve(ty, language, context)? {
            let member = identity.member();
            return Ok(if context.transformation(&identity).is_some() {
                OwnershipLookup::resolved(&member)
            } else {
                OwnershipLookup::not_found(&member)
            });
        }
        let member = OwnershipIdentity::with_arguments(
            ObjectKind::TRANSFORM,
            &FullName::from_local_name(language),
            &[OwnershipIdentity::argument_type_from_ast(ty, context)?],
        );
        Ok(OwnershipLookup::not_found(&member))
    }
}

/// Validated transform with exact conversion routine identities.
#[derive(Debug, Clone)]
pub struct TransformDefinition {
    identity: TransformIdentity,
    from_sql: Option<OwnershipIdentity>,
    to_sql: Option<OwnershipIdentity>,
}

impl TransformDefinition {
    /// The catalog key shared with extension membership and dependencies.
    pub const fn identity(&self) -> &TransformIdentity {
        &self.identity
    }

    /// Function converting a SQL datum to a language value.
    pub const fn from_sql(&self) -> Option<&OwnershipIdentity> {
        self.from_sql.as_ref()
    }

    /// Function converting a language value to a SQL datum.
    pub const fn to_sql(&self) -> Option<&OwnershipIdentity> {
        self.to_sql.as_ref()
    }

    pub(crate) fn analyze(
        ast: &CreateTransform,
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        match Self::validate(ast, context) {
            Ok(value) => Ok(Some(value)),
            Err(AnalysisError::UnexpectedInput(message)) => {
                context.report_analysis_problem(AnalysisProblem::query_analysis(
                    QueryAnalysisStage::Analysis,
                    &message,
                ))?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn validate(
        ast: &CreateTransform,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let identity = TransformIdentity::resolve(ast.data_type(), ast.language(), context)?
            .ok_or_else(|| Self::invalid("type or language does not exist"))?;
        let ty = identity.data_type();
        if ty.is_array() != Some(true)
            && ty
                .definition_from_catalog(context)
                .is_some_and(|definition| {
                    definition.is_domain()
                        || definition.is_shell()
                        || definition
                            .intrinsic_category()
                            .is_some_and(|category| category.code() == 'P')
                })
        {
            return Err(Self::invalid(
                "expected a defined non-domain, non-pseudo type",
            ));
        }
        if context.transformation(&identity).is_some() {
            if !*ast.replace() {
                return Err(Self::invalid("transform already exists"));
            }
            if let Some(extension) = context.active_extension()
                && context.extension_membership(&identity.member()) != Some(extension)
            {
                return Err(Self::invalid(
                    "existing transform does not belong to this extension",
                ));
            }
        }
        let internal = TypeReference::from_master_type_name("internal").bind_in(context);
        let from_sql = ast
            .from_sql()
            .as_ref()
            .map(|function| Self::routine(function, &internal, &internal, context))
            .transpose()?;
        let to_sql = ast
            .to_sql()
            .as_ref()
            .map(|function| Self::routine(function, &internal, ty, context))
            .transpose()?;
        Ok(Self {
            identity,
            from_sql,
            to_sql,
        })
    }

    fn routine(
        function: &ObjectTarget,
        internal: &TypeReference,
        result: &TypeReference,
        context: &mut impl ParseContext,
    ) -> Result<OwnershipIdentity, AnalysisError> {
        let request =
            RequestedIdentity::from_ast_object_target(function, ObjectKind::FUNCTION, context)?;
        let lookup = request.resolve_routine(context);
        let identity = lookup
            .identity()
            .ok_or_else(|| Self::invalid("function could not be resolved"))?;
        let definition = context
            .exact_routine_definition(identity)
            .ok_or_else(|| Self::invalid("function could not be resolved"))?;
        if !definition.is_ordinary_scalar_cast_function(context)
            || !matches!(
                definition.volatility(),
                Some(FunctionVolatility::Stable | FunctionVolatility::Immutable)
            )
        {
            return Err(Self::invalid(
                "expected a stable or immutable scalar function",
            ));
        }
        if !matches!(identity.arguments(),Some([Some(argument)]) if argument.same_catalog_type(internal,context))
        {
            return Err(Self::invalid("function must take one internal argument"));
        }
        if !definition
            .overloads()
            .common_scalar_result()
            .is_some_and(|ty| ty.same_catalog_type(result, context))
        {
            return Err(Self::invalid("incorrect transform function return type"));
        }
        Ok(identity.clone())
    }

    fn invalid(reason: &str) -> AnalysisError {
        AnalysisError::unexpected_input_error(&format!("invalid CREATE TRANSFORM: {reason}"))
    }
}
