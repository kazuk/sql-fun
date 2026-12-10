mod alter;

pub use self::alter::{BaseTypeSetting, BaseTypeSettingValue, BaseTypeSettingsChange};

use std::collections::BTreeSet;

use crate::{
    ast::{BaseTypeOption, CreateType, Expr, Literal, SyntaxValue},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, SemAst, TypeDefinition, TypeReference,
        pg_type::{BaseTypeOptions, PhysicalTypeLayout, TypeCategory, TypeStorage},
    },
};

impl CreateType {
    pub(super) fn analyze(&self, context: &mut impl ParseContext) -> Result<SemAst, AnalysisError> {
        let name = context.apply_default_schema(&FullName::from_ast_name(self.name())?)?;
        let reference = TypeReference::concrete_type_ref(&name, false);
        let Some(options) = self.definition() else {
            return if context.permits_type_creation(&name)? {
                Ok(SemAst::CreateBaseType(Box::new(BaseTypeDeclaration {
                    definition: TypeDefinition::shell(reference),
                    options: Vec::new(),
                    like_type: None,
                })))
            } else {
                Ok(SemAst::rejected_base_type(
                    name,
                    false,
                    invalid("type already exists"),
                ))
            };
        };
        if context
            .get_type_impl(&name)
            .is_some_and(|definition| !definition.is_shell())
        {
            context.permits_type_creation(&name)?;
            return Ok(SemAst::rejected_base_type(
                name,
                true,
                invalid("type already exists"),
            ));
        }
        match Self::validate_definition(options, &name, context) {
            Ok(declaration) => Ok(SemAst::CreateBaseType(Box::new(declaration))),
            Err(failure) => {
                context.report_analysis_problem(AnalysisProblem::invalid_base_type(
                    &(&name).into(),
                    &failure.0,
                ))?;
                Ok(SemAst::rejected_base_type(name, true, failure))
            }
        }
    }

    fn validate_definition(
        options: &[BaseTypeOption],
        name: &FullName,
        context: &impl ParseContext,
    ) -> Result<BaseTypeDeclaration, InvalidDefinition> {
        if context.get_type_impl(name).is_none() {
            return Err(invalid("a shell declaration is required"));
        }
        let mut seen = BTreeSet::new();
        let mut category = TypeCategory::try_from('U').expect("valid default category");
        let mut collatable = false;
        let mut like_type = None;
        let mut metadata = BaseTypeOptions::declared();
        for option in options {
            let role = option.role();
            if !seen.insert(role) {
                return Err(invalid(&format!("duplicate {role} option")));
            }
            match role {
                role if BaseTypeOptions::is_routine_role(role) => {
                    metadata.assign_support_function(role, &option.qualified_name()?);
                }
                "like" => like_type = Some(option.resolve_like_type(context)?),
                "element" => metadata.set_element(option.resolve_element(context)?),
                "category" => category = option.category()?,
                "collatable" => collatable = option.boolean()?,
                "preferred" => metadata.set_preferred(option.boolean()?),
                "delimiter" => metadata.set_delimiter(&option.text()?),
                "default" => metadata.set_default_text(option.text()?),
                "internallength" | "alignment" | "storage" | "passedbyvalue" => {}
                unknown => return Err(invalid(&format!("unrecognized {unknown} option"))),
            }
        }
        for required in BaseTypeOptions::REQUIRED_ROLES {
            if metadata.support_function(required).flatten().is_none() {
                return Err(invalid(&format!("{required} function is required")));
            }
        }
        let definition =
            TypeDefinition::base(name, category, collatable).with_base_type_options(metadata);
        // A structural array reference names its element, whose layout is unrelated.
        let source = if let Some(reference) = &like_type
            && reference.is_array() != Some(true)
            && let Some(name) = reference.full_name()
        {
            context.get_type_impl(name)
        } else {
            None
        };
        let definition =
            TypeLayout::retain_catalog_facts(definition, options, like_type.is_some(), source);
        Ok(BaseTypeDeclaration {
            definition,
            options: options.to_vec(),
            like_type,
        })
    }
}

impl CreateType {
    pub(super) fn analyze_and_apply<T: ParseContext>(
        &self,
        mut context: T,
    ) -> Result<AstAndContextPair<T>, AnalysisError> {
        let statement = self.analyze(&mut context)?;
        if let SemAst::CreateBaseType(declaration) = &statement {
            let name = declaration
                .definition()
                .full_name()
                .expect("named definition");
            let mut definition = declaration.definition().clone();
            definition.set_shell_or_base_creation_location(context.get_source_path_with_span());
            if !definition.is_shell()
                && let Some(shell) = context.get_type_impl(name).filter(|ty| ty.is_shell())
            {
                definition.extend_applied_alter_locations(shell.applied_alter_locations());
            }
            context.insert_shell_or_base_type(name, &definition);
        }
        Ok(AstAndContextPair::new(statement, context))
    }
}

#[cfg(test)]
mod application_tests {
    use crate::{
        context::{BaseParseContext, ParseContext, TypeInfoRead},
        names::FullName,
        sem::{AnalysisProblem, SemAst, TypeDefinition, TypeReference, pg_type::TypeStorage},
        test_helpers::{
            ownership::{apply_located_ownership_sql, apply_ownership_sql, ownership_context},
            schema_layer,
        },
    };
    use std::path::Path;

    #[test]
    fn shell_completion_updates_origin_and_preserves_applied_history() -> testresult::TestResult {
        let inventory = ownership_context().freeze();
        let context = schema_layer(Path::new("shell.sql"), &inventory);
        let create = "CREATE TYPE public.demo";
        let alter = "ALTER TYPE public.demo OWNER TO alice";
        let source = format!("{create};\n{alter}");
        let context = apply_located_ownership_sql(context, &source, create)?;
        let context = apply_located_ownership_sql(context, &source, alter)?.freeze();
        let name = FullName::with_schema("public", "demo");
        let array = FullName::with_schema("public", "_demo");
        let shell = context.get_type_impl(&name).unwrap();
        let [history] = shell.applied_alter_locations() else {
            panic!("expected the applied owner change");
        };
        assert_eq!(history.source_path(), Path::new("shell.sql"));
        assert_eq!(history.span().offset(), create.len() + 2);
        assert_eq!(history.span().len(), alter.len());
        let origin = context.type_creation_location(&name).unwrap();
        assert_eq!(origin.source_path(), Path::new("shell.sql"));
        assert_eq!(origin.span().offset(), 0);
        assert_eq!(origin.span().len(), create.len());
        assert!(context.type_creation_location(&array).is_none());
        let reference = serde_json::to_value(shell.type_reference().unwrap())?;
        assert_eq!(
            serde_json::to_value(shell)?,
            serde_json::json!({ "Shell": reference })
        );

        let layer = schema_layer(Path::new("completion.sql"), &context);
        let rejected = "CREATE TYPE public.demo (INPUT = demo_in)";
        let complete = "CREATE TYPE public.demo (INPUT = demo_in, OUTPUT = demo_out)";
        let source = format!("{rejected};\n{complete}");
        let layer = apply_located_ownership_sql(layer, &source, rejected)?;
        assert_eq!(layer.problems().len(), 1);
        let retained = layer.type_creation_location(&name).unwrap();
        assert_eq!(retained.source_path(), origin.source_path());
        assert_eq!(retained.span(), origin.span());
        assert!(layer.type_creation_location(&array).is_none());
        let [retained_history] = layer
            .get_type_impl(&name)
            .unwrap()
            .applied_alter_locations()
        else {
            panic!("expected the applied owner change after rejection");
        };
        assert_eq!(retained_history.source_path(), history.source_path());
        assert_eq!(retained_history.span(), history.span());

        let layer = apply_located_ownership_sql(layer, &source, complete)?;
        assert_eq!(layer.problems().len(), 1);
        let completed = layer.get_type_impl(&name).unwrap();
        assert!(matches!(completed, TypeDefinition::Base(_)));
        for key in [&name, &array] {
            let location = layer.type_creation_location(key).unwrap();
            assert_eq!(location.source_path(), Path::new("completion.sql"));
            assert_eq!(location.span().offset(), rejected.len() + 2);
            assert_eq!(location.span().len(), complete.len());
        }
        let [completed_history] = completed.applied_alter_locations() else {
            panic!("expected the inherited owner change");
        };
        assert_eq!(completed_history.source_path(), history.source_path());
        assert_eq!(completed_history.span().offset(), history.span().offset());
        assert_eq!(completed_history.span().len(), history.span().len());
        Ok(())
    }

    #[test]
    fn retains_written_options_and_resolved_like_source() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE TYPE public.source AS ENUM ('value')",
            "CREATE TYPE public.demo",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let result = apply_ownership_sql(
            context,
            r#"CREATE TYPE public.demo (
                STORAGE = extended, LIKE = source,
                INPUT = "Support.Schema"."DemoIn", OUTPUT = demo_out,
                INTERNALLENGTH = 4, ANALYSE = "DemoAnalyze",
                PREFERRED = true, DELIMITER = '|', DEFAULT = 'sample', ELEMENT = source
            )"#,
        )?;
        let SemAst::CreateBaseType(declaration) = result.ast() else {
            panic!("expected completed base type");
        };
        assert_eq!(
            declaration.option_names().collect::<Vec<_>>(),
            [
                "storage",
                "like",
                "input",
                "output",
                "internallength",
                "analyse",
                "preferred",
                "delimiter",
                "default",
                "element",
            ]
        );
        assert_eq!(
            declaration.options[0].storage().ok(),
            Some(TypeStorage::Extended)
        );
        assert_eq!(
            declaration.like_type(),
            Some(&TypeReference::concrete_type_ref(
                &FullName::with_schema("public", "source"),
                false,
            ))
        );
        assert_eq!(
            declaration.support_function_name("input"),
            Some(&FullName::with_schema("Support.Schema", "DemoIn"))
        );
        assert_eq!(
            declaration.support_function_name("output"),
            Some(&FullName::from_local_name("demo_out"))
        );
        assert_eq!(
            declaration.support_function_name("analyze"),
            Some(&FullName::from_local_name("DemoAnalyze"))
        );
        let layout = declaration.definition().physical_layout().unwrap();
        assert_eq!(layout.length(), Some(4));
        assert_eq!(layout.alignment(), None);
        assert_eq!(layout.by_value(), None);
        assert_eq!(
            declaration.definition().storage(),
            Some(TypeStorage::Extended)
        );
        let effective = result
            .context()
            .get_type(&FullName::with_schema("public", "demo"))
            .unwrap();
        let options = effective.base_type_options().unwrap();
        assert_eq!(options.preferred(), Some(true));
        assert_eq!(options.delimiter(), Some('|'));
        assert_eq!(options.default_text(), Some(Some("sample")));
        assert_eq!(options.element(), Some(declaration.like_type()));
        assert_eq!(options.support_function("send"), Some(None));
        assert_eq!(
            options.support_function("input").flatten(),
            declaration.support_function_name("input")
        );
        let named = serde_json::to_value(effective)?;
        let round_trip: TypeDefinition = serde_json::from_value(named.clone())?;
        assert_eq!(serde_json::to_value(&round_trip)?, named);
        assert_eq!(
            round_trip.base_type_options().unwrap().element(),
            options.element()
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case(
        "LIKE = public.missing",
        "type public.missing does not exist or is incomplete"
    )]
    #[case("OUTPUT = demo_out", "input function is required")]
    #[case("INPUT = demo_in", "output function is required")]
    #[case(
        "CATEGORY = ''",
        "type category must begin with a printable ASCII character"
    )]
    fn rejected_completion_retains_shell_and_allows_next_statement(
        #[case] options: &str,
        #[case] expected: &str,
    ) -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE TYPE public.demo")?.into_context();
        let attempt =
            apply_ownership_sql(context, &format!("CREATE TYPE public.demo ({options})"))?;
        let name = FullName::with_schema("public", "demo");
        assert!(matches!(
            attempt.ast(),
            SemAst::RejectedBaseType(rejected)
                if rejected.name() == &name && rejected.is_completion() && rejected.reason() == expected
        ));
        let context = attempt.into_context();
        assert!(
            context
                .problems()
                .iter()
                .any(|problem| { matches!(problem, AnalysisProblem::InvalidBaseType(_)) })
        );
        assert!(
            context
                .get_type_impl(&name)
                .is_some_and(|definition| definition.is_shell())
        );
        assert!(context.get_type(&name).is_none());
        let next = apply_ownership_sql(context, "CREATE TYPE public.other")?;
        assert!(matches!(next.ast(), SemAst::CreateBaseType(_)));
        Ok(())
    }
}

/// An analyzed PostgreSQL shell or base type declaration.
#[derive(Debug, Clone)]
pub struct BaseTypeDeclaration {
    definition: TypeDefinition,
    options: Vec<BaseTypeOption>,
    like_type: Option<TypeReference>,
}

impl BaseTypeDeclaration {
    /// The type definition published by this declaration.
    #[must_use]
    pub const fn definition(&self) -> &TypeDefinition {
        &self.definition
    }

    /// The resolved source type named in the LIKE clause.
    #[must_use]
    pub const fn like_type(&self) -> Option<&TypeReference> {
        self.like_type.as_ref()
    }

    /// The opaque support-function name for a normalized option such as `input` or `analyze`.
    #[must_use]
    pub fn support_function_name(&self, option: &str) -> Option<&FullName> {
        self.definition
            .base_type_options()?
            .support_function(option)
            .flatten()
    }

    /// Names of explicitly written options in declaration order.
    pub fn option_names(&self) -> impl Iterator<Item = &str> {
        self.options
            .iter()
            .map(|option| option.syntax().name().as_str())
    }
}

/// A shell or base declaration rejected during semantic analysis.
#[derive(Debug, Clone)]
pub struct RejectedBaseType {
    name: FullName,
    completion: bool,
    reason: String,
}

impl RejectedBaseType {
    /// The qualified name targeted by the rejected declaration.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Whether the declaration attempted to complete a shell.
    #[must_use]
    pub const fn is_completion(&self) -> bool {
        self.completion
    }

    /// The reason the declaration could not be applied.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl SemAst {
    fn rejected_base_type(name: FullName, completion: bool, failure: InvalidDefinition) -> Self {
        Self::RejectedBaseType(RejectedBaseType {
            name,
            completion,
            reason: failure.0,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypeLength {
    Fixed(i16),
    Variable,
    NullTerminated,
}

impl TypeLength {
    const fn catalog_length(self) -> i16 {
        match self {
            Self::Fixed(bytes) => bytes,
            Self::Variable => -1,
            Self::NullTerminated => -2,
        }
    }

    fn from_option(option: &BaseTypeOption) -> Result<Self, InvalidDefinition> {
        match option.value() {
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Integer(length)))) => {
                Self::from_integer(*length)
            }
            _ if option.text()?.eq_ignore_ascii_case("variable") => Ok(Self::Variable),
            _ => Err(invalid("invalid internal length")),
        }
    }

    fn from_integer(length: i32) -> Result<Self, InvalidDefinition> {
        match i16::try_from(length) {
            Ok(-1) => Ok(Self::Variable),
            Ok(-2) => Ok(Self::NullTerminated),
            Ok(bytes) if bytes > 0 => Ok(Self::Fixed(bytes)),
            _ => Err(invalid("invalid internal length")),
        }
    }
}

#[cfg(test)]
mod length_tests {
    use crate::{
        ast::StatementNode, sem::create_base_type::TypeLength,
        test_helpers::ownership::ownership_statement,
    };

    #[rstest::rstest]
    #[case("4", Some(TypeLength::Fixed(4)))]
    #[case("VARIABLE", Some(TypeLength::Variable))]
    #[case("-1", Some(TypeLength::Variable))]
    #[case("-2", Some(TypeLength::NullTerminated))]
    #[case("0", None)]
    #[case("-3", None)]
    fn decodes_postgres_length_option(
        #[case] length: &str,
        #[case] expected: Option<TypeLength>,
    ) -> testresult::TestResult {
        let statement =
            ownership_statement(&format!("CREATE TYPE demo (INTERNALLENGTH = {length})"))?;
        let StatementNode::CreateType(declaration) = statement else {
            panic!("expected CREATE TYPE");
        };
        let option = &declaration.definition().expect("base definition")[0];
        assert_eq!(TypeLength::from_option(option).ok(), expected);
        Ok(())
    }
}

struct TypeLayout {
    length: Option<i16>,
    alignment: Option<char>,
    by_value: Option<bool>,
    storage: Option<TypeStorage>,
}

impl TypeLayout {
    fn retain_catalog_facts(
        definition: TypeDefinition,
        options: &[BaseTypeOption],
        has_like: bool,
        source: Option<&TypeDefinition>,
    ) -> TypeDefinition {
        let mut layout = Self::from_source(has_like, source);
        for option in options {
            layout.apply_override(option);
        }
        layout.publish(definition, has_like)
    }

    fn from_source(has_like: bool, source: Option<&TypeDefinition>) -> Self {
        let (layout, storage) = match (has_like, source) {
            (false, _) => (
                PhysicalTypeLayout::new(-1, 'i', false),
                Some(TypeStorage::Plain),
            ),
            (true, Some(source)) => (
                source.physical_layout().unwrap_or_default(),
                source.storage(),
            ),
            (true, None) => (PhysicalTypeLayout::default(), None),
        };
        Self {
            length: layout.length(),
            alignment: layout.alignment(),
            by_value: layout.by_value(),
            storage,
        }
    }

    fn apply_override(&mut self, option: &BaseTypeOption) {
        match option.role() {
            "internallength" => {
                self.length = TypeLength::from_option(option)
                    .ok()
                    .map(TypeLength::catalog_length)
            }
            "alignment" => self.alignment = Self::parse_alignment(option).ok(),
            "passedbyvalue" => self.by_value = option.boolean().ok(),
            "storage" => self.storage = option.storage().ok(),
            _ => {}
        }
    }

    const fn publish(self, mut definition: TypeDefinition, has_like: bool) -> TypeDefinition {
        let has_layout = if has_like {
            self.length.is_some() || self.alignment.is_some() || self.by_value.is_some()
        } else {
            self.length.is_some() && self.alignment.is_some() && self.by_value.is_some()
        };
        if has_layout {
            definition = definition.with_physical_layout(PhysicalTypeLayout::from_parts(
                self.length,
                self.alignment,
                self.by_value,
            ));
        }
        definition.with_storage(self.storage)
    }

    fn parse_alignment(option: &BaseTypeOption) -> Result<char, InvalidDefinition> {
        match option.text()?.to_ascii_lowercase().as_str() {
            "char" | "pg_catalog.bpchar" => Ok('c'),
            "int2" | "pg_catalog.int2" => Ok('s'),
            "int4" | "pg_catalog.int4" => Ok('i'),
            "double" | "float8" | "pg_catalog.float8" => Ok('d'),
            _ => Err(invalid("unrecognized alignment")),
        }
    }
}

struct InvalidDefinition(String);

fn invalid(message: &str) -> InvalidDefinition {
    InvalidDefinition(message.to_owned())
}

impl BaseTypeOption {
    fn role(&self) -> &str {
        Self::normalize_role(self.syntax().name())
    }

    fn normalize_role(name: &str) -> &str {
        match name {
            "analyse" => "analyze",
            name => name,
        }
    }

    fn value(&self) -> Option<&SyntaxValue> {
        self.syntax().value().as_ref()
    }

    fn storage(&self) -> Result<TypeStorage, InvalidDefinition> {
        TypeStorage::parse(&self.text()?).ok_or_else(|| invalid("unrecognized storage"))
    }

    fn category(&self) -> Result<TypeCategory, InvalidDefinition> {
        TypeCategory::try_from(self.text()?.as_str()).map_err(invalid)
    }

    fn text(&self) -> Result<String, InvalidDefinition> {
        match self.value() {
            Some(SyntaxValue::Type(ty)) => Ok(ty.name().parts().join(".")),
            Some(SyntaxValue::Expression(Expr::Column(name))) => Ok(name.parts().join(".")),
            Some(SyntaxValue::Expression(Expr::Literal(
                Literal::String(value) | Literal::Keyword(value) | Literal::Numeric(value),
            ))) => Ok(value.clone()),
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Integer(value)))) => {
                Ok(value.to_string())
            }
            _ => Err(invalid("expected an option value")),
        }
    }

    fn boolean(&self) -> Result<bool, InvalidDefinition> {
        match self.value() {
            None => Ok(true),
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Boolean(value)))) => Ok(*value),
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Integer(0)))) => Ok(false),
            Some(SyntaxValue::Expression(Expr::Literal(Literal::Integer(1)))) => Ok(true),
            _ => Self::parse_boolean(&self.text()?),
        }
    }

    fn parse_boolean(value: &str) -> Result<bool, InvalidDefinition> {
        match value.to_ascii_lowercase().as_str() {
            "true" | "on" => Ok(true),
            "false" | "off" => Ok(false),
            _ => Err(invalid("COLLATABLE requires a boolean")),
        }
    }

    fn qualified_name(&self) -> Result<FullName, InvalidDefinition> {
        match self.value() {
            Some(SyntaxValue::Type(ty)) => {
                FullName::from_ast_name(ty.name()).map_err(|_| invalid("invalid qualified name"))
            }
            Some(SyntaxValue::Expression(Expr::Column(name))) => {
                FullName::from_ast_name(name).map_err(|_| invalid("invalid qualified name"))
            }
            _ => Err(invalid("expected a qualified name or identifier")),
        }
    }

    fn resolve_like_type(
        &self,
        context: &impl ParseContext,
    ) -> Result<TypeReference, InvalidDefinition> {
        let target = self.qualified_name()?;
        let array =
            matches!(self.value(), Some(SyntaxValue::Type(ty)) if !ty.array_bounds().is_empty());
        context
            .resolve_signature_type(&target, array, false)
            .ok_or_else(|| invalid(&format!("type {target} does not exist or is incomplete")))
    }

    fn resolve_element(
        &self,
        context: &impl ParseContext,
    ) -> Result<TypeReference, InvalidDefinition> {
        let target = self.qualified_name()?;
        let Some(definition) = context.get_type(&target) else {
            return Err(invalid(&format!("type {target} does not exist")));
        };
        if definition.is_builtin()
            && definition
                .intrinsic_category()
                .is_some_and(|category| category.code() == 'P')
        {
            return Err(invalid("a pseudo-type cannot be an element type"));
        }
        self.resolve_like_type(context)
    }
}
