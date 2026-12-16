use crate::{
    ast::{ObjectKind, ObjectTarget, TypeName, create_transform::CreateTransform as Syntax},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, FunctionVolatility, LanguageDefinition,
        OwnershipIdentity, OwnershipLookup, SemAst, TypeReference, ownership::RequestedIdentity,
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
    ) -> Result<(TypeReference, OwnershipLookup), AnalysisError> {
        let data_type = match OwnershipIdentity::argument_type_from_ast(ty, context)? {
            Some(reference) => reference.bind_in(context),
            None => TypeReference::from_ast(ty)?.failed_lookup(),
        };
        let language = LanguageDefinition::resolve(&FullName::from_local_name(language), context);
        Ok((data_type, language))
    }

    fn bound(data_type: &TypeReference, language: &OwnershipLookup) -> Option<Self> {
        if data_type.binding_failed() {
            return None;
        }
        Some(Self {
            data_type: data_type.clone(),
            language: language.identity()?.name().clone(),
        })
    }

    pub(crate) fn lookup(
        ty: &TypeName,
        language: &str,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let (data_type, lookup) = Self::resolve(ty, language, context)?;
        if let Some(identity) = Self::bound(&data_type, &lookup) {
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
            &[Some(data_type)],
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
}

/// A conversion function's lookup and signature check, including rejected bindings.
#[derive(Debug, Clone)]
pub struct TransformRoutine {
    lookup: OwnershipLookup,
    validation: Result<(), &'static str>,
}

impl TransformRoutine {
    /// Exact routine lookup, even when its signature is unsuitable.
    pub const fn lookup(&self) -> &OwnershipLookup {
        &self.lookup
    }

    /// Why this direction cannot be applied, if applicable.
    pub fn rejection(&self) -> Option<&'static str> {
        self.validation.err()
    }

    fn validated_identity(&self) -> Result<OwnershipIdentity, &'static str> {
        self.validation?;
        self.lookup
            .identity()
            .cloned()
            .ok_or("function could not be resolved")
    }

    fn analyze(
        function: &ObjectTarget,
        internal: &TypeReference,
        result: &TypeReference,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let request =
            RequestedIdentity::from_ast_object_target(function, ObjectKind::FUNCTION, context)?;
        let lookup = request.resolve_routine(context);
        let validation = Self::validate(&lookup, internal, result, context);
        Ok(Self { lookup, validation })
    }

    fn validate(
        lookup: &OwnershipLookup,
        internal: &TypeReference,
        result: &TypeReference,
        context: &impl ParseContext,
    ) -> Result<(), &'static str> {
        let identity = lookup.identity().ok_or("function could not be resolved")?;
        let definition = context
            .exact_routine_definition(identity)
            .ok_or("function could not be resolved")?;
        if !definition.is_ordinary_scalar_cast_function(context)
            || !matches!(
                definition.volatility(),
                Some(FunctionVolatility::Stable | FunctionVolatility::Immutable)
            )
        {
            return Err("expected a stable or immutable scalar function");
        }
        if !matches!(identity.arguments(), Some([Some(argument)]) if argument.same_catalog_type(internal, context))
        {
            return Err("function must take one internal argument");
        }
        if result.binding_failed() {
            return Err("expected return type could not be resolved");
        }
        if !definition
            .overloads()
            .common_scalar_result()
            .is_some_and(|ty| ty.same_catalog_type(result, context))
        {
            return Err("incorrect transform function return type");
        }
        Ok(())
    }
}

/// Analyzed `CREATE [OR REPLACE] TRANSFORM`, including inapplicable declarations.
#[derive(Debug, Clone)]
pub struct CreateTransform {
    replace: bool,
    data_type: TypeReference,
    language: OwnershipLookup,
    from_sql: Option<TransformRoutine>,
    to_sql: Option<TransformRoutine>,
    outcome: Result<Box<TransformDefinition>, &'static str>,
}

impl CreateTransform {
    /// Whether OR REPLACE was requested.
    pub const fn replace(&self) -> bool {
        self.replace
    }

    /// Bound type or the failed reference as written.
    pub const fn data_type(&self) -> &TypeReference {
        &self.data_type
    }

    /// Completed language lookup.
    pub const fn language(&self) -> &OwnershipLookup {
        &self.language
    }

    /// FROM SQL analysis, when requested.
    pub const fn from_sql(&self) -> Option<&TransformRoutine> {
        self.from_sql.as_ref()
    }

    /// TO SQL analysis, when requested.
    pub const fn to_sql(&self) -> Option<&TransformRoutine> {
        self.to_sql.as_ref()
    }

    /// Whether the declaration can be published.
    pub const fn is_applicable(&self) -> bool {
        self.outcome.is_ok()
    }

    /// Validated catalog entry for an applicable declaration.
    pub fn definition(&self) -> Option<&TransformDefinition> {
        self.outcome.as_deref().ok()
    }

    /// First reason the declaration cannot be published.
    pub fn rejection(&self) -> Option<&'static str> {
        self.outcome.as_ref().err().copied()
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        if let Some(definition) = statement.definition() {
            context = context.register_transformation(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateTransform(Box::new(statement)),
            context,
        ))
    }

    pub(crate) fn analyze(
        ast: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let (data_type, language) =
            TransformIdentity::resolve(ast.data_type(), ast.language(), context)?;
        let internal = TypeReference::from_master_type_name("internal").bind_in(context);
        let from_sql = ast
            .from_sql()
            .as_ref()
            .map(|function| TransformRoutine::analyze(function, &internal, &internal, context))
            .transpose()?;
        let to_sql = ast
            .to_sql()
            .as_ref()
            .map(|function| TransformRoutine::analyze(function, &internal, &data_type, context))
            .transpose()?;
        let replace = *ast.replace();
        let outcome = Self::validate(
            replace,
            &data_type,
            &language,
            from_sql.as_ref(),
            to_sql.as_ref(),
            context,
        )
        .map(Box::new);
        if let Err(reason) = &outcome {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                QueryAnalysisStage::Analysis,
                &format!("invalid CREATE TRANSFORM: {reason}"),
            ))?;
        }
        Ok(Self {
            replace,
            data_type,
            language,
            from_sql,
            to_sql,
            outcome,
        })
    }

    fn validate(
        replace: bool,
        ty: &TypeReference,
        language: &OwnershipLookup,
        from_sql: Option<&TransformRoutine>,
        to_sql: Option<&TransformRoutine>,
        context: &impl ParseContext,
    ) -> Result<TransformDefinition, &'static str> {
        let identity =
            TransformIdentity::bound(ty, language).ok_or("type or language does not exist")?;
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
            return Err("expected a defined non-domain, non-pseudo type");
        }
        if context.transformation(&identity).is_some() {
            if !replace {
                return Err("transform already exists");
            }
            if let Some(extension) = context.active_extension()
                && context.extension_membership(&identity.member()) != Some(extension)
            {
                return Err("existing transform does not belong to this extension");
            }
        }
        Ok(TransformDefinition {
            identity,
            from_sql: from_sql
                .map(TransformRoutine::validated_identity)
                .transpose()?,
            to_sql: to_sql
                .map(TransformRoutine::validated_identity)
                .transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        sem::SemAst,
        test_helpers::{
            create_cache_context,
            ownership::{apply_ownership_sql, ownership_context, ownership_statement},
        },
    };

    #[test]
    fn missing_type_preserves_language_and_both_routine_lookups() -> testresult::TestResult {
        let mut context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION public.to_int(internal) RETURNS integer LANGUAGE internal STABLE AS 'int4in'",
        )?.into_context();
        let ast = ownership_statement(
            "CREATE TRANSFORM FOR missing_type LANGUAGE sql
             (FROM SQL WITH FUNCTION absent(internal), TO SQL WITH FUNCTION public.to_int(internal))",
        )?;
        let SemAst::CreateTransform(statement) =
            SemAst::from_ast_node(&ast, &mut context, &mut create_cache_context())?
        else {
            panic!("expected an analyzed transform")
        };
        assert!(!statement.replace());
        assert!(statement.data_type().binding_failed());
        assert!(statement.language().identity().is_some());
        assert!(statement.from_sql().unwrap().lookup().identity().is_none());
        assert!(statement.to_sql().unwrap().lookup().identity().is_some());
        assert!(!statement.is_applicable());
        assert!(statement.rejection().is_some());
        Ok(())
    }
}
