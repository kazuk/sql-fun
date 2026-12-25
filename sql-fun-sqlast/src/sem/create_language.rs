use crate::{
    AstAndContextPair,
    ast::{Name, ObjectKind, create_language::CreateLanguage as Syntax},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, OwnedObjectDefinition, OwnerSpecification,
        OwnershipIdentity, OwnershipLookup, SemAst, TypeReference, ownership::RequestedIdentity,
        traversal::SemanticVisitor,
    },
};

/// A validated PostgreSQL procedural language definition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LanguageDefinition {
    name: FullName,
    trusted: bool,
    handler: OwnershipIdentity,
    inline: Option<OwnershipIdentity>,
    validator: Option<OwnershipIdentity>,
}

impl LanguageDefinition {
    /// Database-wide language name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Whether the language was declared TRUSTED.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// The exact call handler.
    #[must_use]
    pub const fn handler(&self) -> &OwnershipIdentity {
        &self.handler
    }

    /// The exact inline handler, when declared.
    #[must_use]
    pub const fn inline(&self) -> Option<&OwnershipIdentity> {
        self.inline.as_ref()
    }

    /// The exact validator, when declared.
    #[must_use]
    pub const fn validator(&self) -> Option<&OwnershipIdentity> {
        self.validator.as_ref()
    }

    pub(crate) fn routine_dependencies(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        std::iter::once(&self.handler)
            .chain(&self.inline)
            .chain(&self.validator)
    }

    pub(crate) fn is_system_required(name: &FullName) -> bool {
        name.schema().is_none() && matches!(name.name().as_str(), "internal" | "c" | "sql")
    }

    pub(crate) fn resolve(name: &FullName, context: &impl ParseContext) -> OwnershipLookup {
        let identity = OwnershipIdentity::named(ObjectKind::LANGUAGE, name);
        if Self::is_system_required(name) || context.language_definition(name).is_some() {
            OwnershipLookup::resolved(&identity)
        } else {
            identity.resolve(context)
        }
    }
}

/// An analyzed PostgreSQL procedural language declaration.
#[derive(Debug, Clone)]
pub struct CreateLanguage {
    name: FullName,
    trusted: bool,
    handler: OwnershipLookup,
    inline: Option<OwnershipLookup>,
    validator: Option<OwnershipLookup>,
    definition: Option<Box<LanguageDefinition>>,
    is_new: bool,
}

impl CreateLanguage {
    /// Database-wide language name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Whether the declaration specifies TRUSTED.
    #[must_use]
    pub const fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Call handler lookup outcome.
    #[must_use]
    pub const fn handler(&self) -> &OwnershipLookup {
        &self.handler
    }

    /// Inline handler lookup outcome, when specified.
    #[must_use]
    pub const fn inline(&self) -> Option<&OwnershipLookup> {
        self.inline.as_ref()
    }

    /// Validator lookup outcome, when specified.
    #[must_use]
    pub const fn validator(&self) -> Option<&OwnershipLookup> {
        self.validator.as_ref()
    }

    /// Whether the declaration can update the current catalog.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.definition.is_some()
    }

    /// The validated definition, when the declaration can be applied.
    #[must_use]
    pub fn definition(&self) -> Option<&LanguageDefinition> {
        self.definition.as_deref()
    }

    fn routine_dependencies(&self) -> impl Iterator<Item = &OwnershipIdentity> {
        std::iter::once(&self.handler)
            .chain(&self.inline)
            .chain(&self.validator)
            .filter_map(OwnershipLookup::identity)
    }

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let name = FullName::from_local_name(syntax.name());
        let handler = Self::resolve(syntax.handler(), "HANDLER", &[], context)?;
        let inline = syntax
            .inline()
            .as_ref()
            .map(|routine| {
                Self::resolve(
                    routine,
                    "INLINE",
                    &[Some(Self::pg_type("internal"))],
                    context,
                )
            })
            .transpose()?;
        let validator = syntax
            .validator()
            .as_ref()
            .map(|routine| {
                Self::resolve(routine, "VALIDATOR", &[Some(Self::pg_type("oid"))], context)
            })
            .transpose()?;
        let valid_handler = if let Some(identity) = handler.identity() {
            let valid = Self::handler_result(context, identity).is_some_and(|ty| {
                ty.same_catalog_type(&Self::pg_type("language_handler"), context)
            });
            if !valid {
                Self::report(
                    context,
                    format!(
                        "{} must return language_handler",
                        identity.display(context).expect("handler")
                    ),
                )?;
            }
            valid
        } else {
            false
        };
        let exists = LanguageDefinition::resolve(&name, context)
            .identity()
            .is_some();
        let duplicate = !*syntax.replace() && exists;
        if duplicate {
            Self::report(context, format!("language {name} already exists"))?;
        }
        let applicable = valid_handler
            && inline
                .as_ref()
                .is_none_or(|binding| binding.identity().is_some())
            && validator
                .as_ref()
                .is_none_or(|binding| binding.identity().is_some())
            && !duplicate;
        let definition = handler.identity().filter(|_| applicable).map(|handler| {
            Box::new(LanguageDefinition {
                name: name.clone(),
                trusted: *syntax.trusted(),
                handler: handler.clone(),
                inline: match &inline {
                    Some(binding) => binding.identity().cloned(),
                    None => None,
                },
                validator: match &validator {
                    Some(binding) => binding.identity().cloned(),
                    None => None,
                },
            })
        });
        Ok(Self {
            name,
            trusted: *syntax.trusted(),
            handler,
            inline,
            validator,
            definition,
            is_new: !exists,
        })
    }

    fn handler_result(
        context: &impl ParseContext,
        identity: &OwnershipIdentity,
    ) -> Option<TypeReference> {
        let definition = context.exact_routine_definition(identity)?;
        definition.overloads().get_at(0)?.ret_type().clone()
    }

    fn pg_type(name: &str) -> TypeReference {
        TypeReference::from_full_name(FullName::with_schema("pg_catalog", name))
    }

    fn resolve(
        routine: &Name,
        clause: &str,
        arguments: &[Option<TypeReference>],
        context: &mut impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let name = FullName::from_ast_name(routine)?;
        let identity = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &name, arguments);
        let lookup = RequestedIdentity::new(&identity, &[]).resolve_routine(context);
        if lookup.identity().is_none() {
            Self::report(
                context,
                format!(
                    "could not resolve {clause} {}",
                    identity.display(context).expect("routine")
                ),
            )?;
        }
        Ok(lookup)
    }

    fn report(context: &mut impl ParseContext, message: String) -> Result<(), AnalysisError> {
        context.report_analysis_problem(AnalysisProblem::InvalidLanguageDeclaration(message, None))
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        statement.publish(&mut context);
        Ok(AstAndContextPair::new(
            SemAst::CreateLanguage(Box::new(statement)),
            context,
        ))
    }

    pub(crate) fn publish(&self, context: &mut impl ParseContext) {
        let Some(definition) = self.definition() else {
            return;
        };
        if self.is_new {
            let identity = OwnershipIdentity::named(ObjectKind::LANGUAGE, definition.name());
            context.insert_owned_object(&OwnedObjectDefinition::new(
                &identity,
                Some(&OwnerSpecification::current_user()),
            ));
        }
        context.publish_language_definition(definition, self.is_new);
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        for identity in self.routine_dependencies() {
            visitor.schema_function(identity.routine_name())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod catalog_tests {
    use crate::{
        ast::ObjectKind,
        context::{MutSourcePathWithSpan, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::{CreateLanguage, OwnerSpecification, SemAst},
        test_helpers::{
            TestParseContext, ownership::apply_ownership_sql, schema_layer, source_span,
        },
    };

    #[test]
    fn only_applicable_declarations_publish_language_identities() -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        inventory.setup_type(CreateLanguage::pg_type("language_handler"));
        let mut context = schema_layer(std::path::Path::new("language.sql"), &inventory.freeze());
        context.set_source_path_with_span(&source_span());
        let context = apply_ownership_sql(
            context,
            "CREATE FUNCTION public.handler() RETURNS language_handler LANGUAGE c AS 'symbol';",
        )?
        .into_context();
        let missing = "CREATE LANGUAGE sample HANDLER public.handler VALIDATOR public.missing;";
        let failed = apply_ownership_sql(context, missing)?;
        let SemAst::CreateLanguage(statement) = failed.ast() else {
            panic!("expected a language declaration");
        };
        assert!(!statement.is_applicable());
        assert!(statement.handler().identity().is_some());
        assert!(statement.validator().unwrap().identity().is_none());

        let name = FullName::from_local_name("sample");
        let context = failed.into_context();
        assert!(
            context
                .ownership_definitions(ObjectKind::LANGUAGE, &name)
                .is_empty()
        );
        let created = apply_ownership_sql(
            context,
            "CREATE OR REPLACE TRUSTED LANGUAGE sample HANDLER public.handler;",
        )?;
        let SemAst::CreateLanguage(statement) = created.ast() else {
            panic!("expected a language declaration");
        };
        assert!(statement.is_applicable());
        assert!(statement.is_trusted());
        let reassigned = apply_ownership_sql(
            created.into_context(),
            "ALTER LANGUAGE sample OWNER TO SESSION_USER;",
        )?;
        let mut context = schema_layer(
            std::path::Path::new("later.sql"),
            &reassigned.into_context().freeze(),
        );
        context.set_source_path_with_span(&source_span());
        let original = context.ownership_definitions(ObjectKind::LANGUAGE, &name);
        assert_eq!(original.len(), 1);
        assert_eq!(
            original[0].owner(),
            Some(&OwnerSpecification::session_user())
        );
        let duplicate =
            apply_ownership_sql(context, "CREATE LANGUAGE sample HANDLER public.handler;")?;
        let SemAst::CreateLanguage(statement) = duplicate.ast() else {
            panic!("expected a language declaration");
        };
        assert!(!statement.is_applicable());
        let failed = apply_ownership_sql(
            duplicate.into_context(),
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.missing;",
        )?;
        let SemAst::CreateLanguage(statement) = failed.ast() else {
            panic!("expected a language declaration");
        };
        assert!(!statement.is_applicable());
        let replaced = apply_ownership_sql(
            failed.into_context(),
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.handler;",
        )?;
        let SemAst::CreateLanguage(statement) = replaced.ast() else {
            panic!("expected a language declaration");
        };
        assert!(statement.is_applicable());
        let definitions = replaced
            .into_context()
            .ownership_definitions(ObjectKind::LANGUAGE, &name);
        assert_eq!(definitions[0].identity(), original[0].identity());
        assert_eq!(definitions[0].owner(), original[0].owner());
        Ok(())
    }
}
