use crate::sem::traversal::SemanticVisitor;
use crate::{
    ast::{
        DeparseError, Dialect, ObjectKind, ObjectTarget, TypeName,
        create_transform::CreateTransform as Syntax, deparse::SqlWriter,
    },
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, LanguageDefinition, OwnershipIdentity,
        OwnershipIdentityLegacy, OwnershipLookup, SemAst, TypeReference,
    },
};
use sql_fun_core::analysis_problem::QueryAnalysisStage;
use std::sync::Arc;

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

    pub(crate) fn from_member(member: &OwnershipIdentityLegacy) -> Option<Self> {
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
            language: language.identity()?.legacy_name()?.clone(),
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

/// Validated transform with opaque conversion references.
#[derive(Debug, Clone)]
pub struct TransformDefinition {
    identity: TransformIdentity,
    from_sql: Option<TransformRoutine>,
    to_sql: Option<TransformRoutine>,
}

impl TransformDefinition {
    /// The catalog key shared with extension membership and dependencies.
    pub const fn identity(&self) -> &TransformIdentity {
        &self.identity
    }

    /// Function converting a SQL datum to a language value.
    pub const fn from_sql(&self) -> Option<&TransformRoutine> {
        self.from_sql.as_ref()
    }

    /// Function converting a language value to a SQL datum.
    pub const fn to_sql(&self) -> Option<&TransformRoutine> {
        self.to_sql.as_ref()
    }
}

/// Conversion syntax retained without catalog lookup.
#[derive(Debug, Clone)]
pub struct TransformRoutine(Arc<ObjectTarget>);

impl From<&ObjectTarget> for TransformRoutine {
    fn from(target: &ObjectTarget) -> Self {
        Self(Arc::new(target.clone()))
    }
}

impl TransformRoutine {
    /// Function name components in SQL order.
    pub fn name(&self) -> &[String] {
        self.0.name()
    }

    /// Render the qualified function name and its complete argument list as PostgreSQL SQL.
    pub fn deparse_sql(&self) -> Result<String, DeparseError> {
        let mut writer = SqlWriter::new(Dialect::postgres());
        self.0.emit_named_target(&mut writer)?;
        Ok(writer.into_sql())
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
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        visitor.schema_type(self.data_type())
    }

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
        let from_sql = ast.from_sql().as_ref().map(TransformRoutine::from);
        let to_sql = ast.to_sql().as_ref().map(TransformRoutine::from);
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
            from_sql: from_sql.cloned(),
            to_sql: to_sql.cloned(),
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
    fn missing_type_preserves_language_and_both_routine_references() -> testresult::TestResult {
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
        assert_eq!(statement.from_sql().unwrap().name(), ["absent"]);
        assert_eq!(statement.to_sql().unwrap().name(), ["public", "to_int"]);
        assert!(!statement.is_applicable());
        assert!(statement.rejection().is_some());
        Ok(())
    }
}
