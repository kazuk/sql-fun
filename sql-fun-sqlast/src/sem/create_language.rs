use crate::{
    AstAndContextPair,
    ast::{CreateLanguage as Syntax, ObjectKind},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, OwnedObjectDefinition, OwnerSpecification,
        OwnershipIdentity, OwnershipLookup, SemAst, SemanticVisitor,
    },
};

/// A validated PostgreSQL procedural language definition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LanguageDefinition {
    name: FullName,
    trusted: bool,
    handler: Vec<String>,
    inline: Option<Vec<String>>,
    validator: Option<Vec<String>>,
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

    /// The written call handler components.
    #[must_use]
    pub fn handler(&self) -> &[String] {
        &self.handler
    }

    /// The written inline handler components, when declared.
    #[must_use]
    pub fn inline(&self) -> Option<&[String]> {
        self.inline.as_deref()
    }

    /// The written validator components, when declared.
    #[must_use]
    pub fn validator(&self) -> Option<&[String]> {
        self.validator.as_deref()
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
    handler: Vec<String>,
    inline: Option<Vec<String>>,
    validator: Option<Vec<String>>,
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

    /// Written call handler components.
    #[must_use]
    pub fn handler(&self) -> &[String] {
        &self.handler
    }

    /// Written inline handler components, when specified.
    #[must_use]
    pub fn inline(&self) -> Option<&[String]> {
        self.inline.as_deref()
    }

    /// Written validator components, when specified.
    #[must_use]
    pub fn validator(&self) -> Option<&[String]> {
        self.validator.as_deref()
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

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let name = FullName::from_local_name(syntax.name());
        let handler = syntax.handler().parts().to_vec();
        let inline = syntax.inline().as_ref().map(|name| name.parts().to_vec());
        let validator = syntax
            .validator()
            .as_ref()
            .map(|name| name.parts().to_vec());
        let exists = LanguageDefinition::resolve(&name, context)
            .identity()
            .is_some();
        let duplicate = !*syntax.replace() && exists;
        if duplicate {
            Self::report(context, format!("language {name} already exists"))?;
        }
        let definition = if duplicate {
            None
        } else {
            Some(Box::new(LanguageDefinition {
                name: name.clone(),
                trusted: *syntax.trusted(),
                handler: handler.clone(),
                inline: inline.clone(),
                validator: validator.clone(),
            }))
        };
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

    pub(crate) const fn visit_references<V: SemanticVisitor>(
        &self,
        _visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        Ok(())
    }
}

#[cfg(test)]
mod catalog_tests {
    use crate::{
        ast::ObjectKind,
        context::{BaseParseContext, MutSourcePathWithSpan, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::{OwnerSpecification, SemAst},
        test_helpers::{TestParseContext, apply_ownership_sql, schema_layer, source_span},
    };

    #[test]
    fn only_applicable_declarations_publish_language_identities() -> testresult::TestResult {
        let inventory = TestParseContext::default();
        let mut context = schema_layer(std::path::Path::new("language.sql"), &inventory.freeze());
        context.set_source_path_with_span(&source_span());
        let missing = "CREATE TRUSTED LANGUAGE sample HANDLER \"App\".\"Missing.Handler\" INLINE missing_inline VALIDATOR public.missing";
        let created = apply_ownership_sql(context, missing)?;
        let SemAst::CreateLanguage(statement) = created.ast() else {
            panic!("expected a language declaration");
        };
        assert!(statement.is_applicable());
        assert_eq!(statement.handler(), ["App", "Missing.Handler"]);
        assert_eq!(
            statement.inline(),
            Some(["missing_inline".to_string()].as_slice())
        );
        assert_eq!(
            statement.validator(),
            Some(["public".to_string(), "missing".to_string()].as_slice())
        );
        let name = FullName::from_local_name("sample");
        let installed = created.into_context();
        let language = installed.language_definition(&name).unwrap();
        assert_eq!(language.handler(), ["App", "Missing.Handler"]);
        assert!(language.is_trusted());
        let context = installed;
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
        let missing_replacement = apply_ownership_sql(
            duplicate.into_context(),
            "CREATE OR REPLACE LANGUAGE sample HANDLER public.missing;",
        )?;
        let SemAst::CreateLanguage(statement) = missing_replacement.ast() else {
            panic!("expected a language declaration");
        };
        assert!(statement.is_applicable());
        let replaced = apply_ownership_sql(
            missing_replacement.into_context(),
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
