use crate::catalog_objects::Type;
use ::sql_fun_core::analysis_problem::StringSpan;

use crate::{
    ast::{AlterTypeSettings, BaseTypeOption, Expr, Literal, SyntaxValue},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, SemAst, TypeReference, TypeStorage,
        create_base_type::{InvalidDefinition, invalid},
        pg_type::BaseTypeOptions,
    },
};

/// The target, settings and applicability of an ALTER TYPE SET statement.
#[derive(Clone, Debug)]
pub struct BaseTypeSettingsChange {
    name: FullName,
    target: Option<TypeReference>,
    target_error: Option<&'static str>,
    settings: Vec<BaseTypeSetting>,
}

impl BaseTypeSettingsChange {
    /// The resolved catalog key, or the requested name when lookup failed.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// The resolved nominal type identity, when available.
    #[must_use]
    pub const fn target(&self) -> Option<&TypeReference> {
        self.target.as_ref()
    }

    /// The reason target lookup or eligibility failed.
    #[must_use]
    pub const fn target_error(&self) -> Option<&'static str> {
        self.target_error
    }

    /// Settings in statement order, including any rejected values.
    #[must_use]
    pub fn settings(&self) -> &[BaseTypeSetting] {
        &self.settings
    }

    /// Whether the analyzed change can be applied.
    #[must_use]
    pub fn applicable(&self) -> bool {
        self.target_error.is_none()
            && self
                .settings
                .iter()
                .all(|setting| setting.error().is_none())
    }

    fn apply(&self, context: &mut impl ParseContext) {
        if !self.applicable() {
            return;
        }
        let mut definition = context
            .get_type_impl(&self.name)
            .expect("resolved target in the same catalog")
            .clone();
        for setting in &self.settings {
            setting.apply_to(&mut definition);
        }
        definition.extend_applied_alter_locations(
            context
                .get_source_path_with_span()
                .map_or(&[], std::slice::from_ref),
        );
        context.replace_type_settings(&self.name, &definition);
    }
}

#[cfg(test)]
mod catalog_transition_tests {
    use crate::{
        context::{BaseParseContext, TypeInfoWrite},
        names::FullName,
        sem::{
            AnalysisProblem, BaseTypeSettingValue, SemAst, TypeDefinition,
            pg_type::{PhysicalTypeLayout, TypeStorage},
        },
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn history_follows_applied_changes_across_catalog_layers() -> testresult::TestResult {
        use crate::{
            StringSpan,
            context::{MutSourcePathWithSpan, ParseContext},
            sem::SourcePathWithSpan,
            test_helpers::schema_layer,
        };
        use std::path::Path;

        let mut context = ownership_context();
        let name = FullName::with_schema("public", "demo");
        let definition = TypeDefinition::builtin(&name, Some(false))
            .with_builtin_alterability(Some(true))
            .with_physical_layout(PhysicalTypeLayout::new(-1, 'i', false))
            .with_storage(Some(TypeStorage::Plain));
        let imported: TypeDefinition = serde_json::from_value(serde_json::to_value(definition)?)?;
        context.insert_shell_or_base_type(&name, &imported);
        let base = context.freeze();
        let mut context = schema_layer(Path::new("z.sql"), &base);
        let first = SourcePathWithSpan::new("z.sql", &StringSpan::new(15, 37));
        context.set_source_path_with_span(&first);
        let context =
            apply_ownership_sql(context, "ALTER TYPE demo OWNER TO alice")?.into_context();

        let parent = context.freeze();
        let mut context = schema_layer(Path::new("a.sql"), &parent);
        let second = SourcePathWithSpan::new("a.sql", &StringSpan::new(2, 52));
        context.set_source_path_with_span(&second);
        let mut context = apply_ownership_sql(
            context,
            "ALTER TYPE demo SET (STORAGE = extended, SEND = NONE)",
        )?
        .into_context();
        let ignored = SourcePathWithSpan::new("a.sql", &StringSpan::new(55, 34));
        context.set_source_path_with_span(&ignored);
        for sql in [
            "ALTER TYPE demo SET (SEND = replacement, STORAGE = plain)",
            "ALTER TYPE demo OWNER TO missing_role",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let third = SourcePathWithSpan::new("a.sql", &StringSpan::new(210, 38));
        context.set_source_path_with_span(&third);
        let mut context =
            apply_ownership_sql(context, "ALTER TYPE demo SET (RECEIVE = new_receive)")?
                .into_context();

        let history = context
            .as_catalog()
            .get_type_impl(&name)
            .unwrap()
            .applied_alter_locations();
        let effective = context.as_catalog().get_type_impl(&name).unwrap();
        assert_eq!(effective.type_reference(), imported.type_reference());
        let options = effective.base_type_options().unwrap();
        assert_eq!(options.support_function("send"), Some(None));
        assert_eq!(
            options.support_function("receive"),
            Some(Some(&FullName::from_local_name("new_receive")))
        );
        assert_eq!(options.support_function("analyze"), None);
        assert!(
            base.catalog()
                .get_type_impl(&name)
                .unwrap()
                .base_type_options()
                .is_none()
        );
        assert!(
            parent
                .catalog()
                .get_type_impl(&name)
                .unwrap()
                .base_type_options()
                .is_none()
        );
        assert_eq!(history.len(), 3);
        for (actual, expected) in history.iter().zip([first, second, third]) {
            assert_eq!(actual.source_path(), expected.source_path());
            assert_eq!(actual.span(), expected.span());
        }
        assert!(
            base.catalog()
                .get_type_impl(&name)
                .unwrap()
                .applied_alter_locations()
                .is_empty()
        );
        assert_eq!(
            parent
                .catalog()
                .get_type_impl(&name)
                .unwrap()
                .applied_alter_locations()
                .len(),
            1
        );
        context.insert_shell_or_base_type(&name, &imported);
        assert!(
            context
                .as_catalog()
                .get_type_impl(&name)
                .unwrap()
                .applied_alter_locations()
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn callback_replacement_preserves_creation_location_and_history() -> testresult::TestResult {
        use crate::{
            context::ParseContext,
            test_helpers::{apply_located_ownership_sql, schema_layer},
        };
        use std::path::Path;

        let inventory = ownership_context().freeze();
        let base = schema_layer(Path::new("base.sql"), &inventory);
        let shell = "CREATE TYPE public.demo";
        let create = "CREATE TYPE public.demo (INPUT = input, OUTPUT = output, SEND = initial)";
        let base = apply_located_ownership_sql(base, shell, shell)?;
        let base = apply_located_ownership_sql(base, create, create)?.freeze();

        let name = FullName::with_schema("public", "demo");
        let layer = schema_layer(Path::new("alter.sql"), &base);
        let replace = r#"ALTER TYPE public.demo SET (SEND = "Support"."Replacement")"#;
        let clear = "ALTER TYPE public.demo SET (SEND = NONE)";
        let source = format!("{replace};\n{clear};");
        let layer = apply_located_ownership_sql(layer, &source, replace)?;
        let replaced = layer.as_catalog().get_type_impl(&name).unwrap();
        assert_eq!(
            replaced
                .base_type_options()
                .unwrap()
                .support_function("send"),
            Some(Some(&FullName::with_schema("Support", "Replacement")))
        );

        let layer = apply_located_ownership_sql(layer, &source, clear)?;
        let effective = layer.as_catalog().get_type_impl(&name).unwrap();
        let original = base.catalog().get_type_impl(&name).unwrap();
        assert_eq!(effective.type_reference(), original.type_reference());
        assert_eq!(
            original
                .base_type_options()
                .unwrap()
                .support_function("send"),
            Some(Some(&FullName::from_local_name("initial")))
        );
        assert_eq!(
            effective
                .base_type_options()
                .unwrap()
                .support_function("send"),
            Some(None)
        );
        let creation = layer.type_creation_location(&name).unwrap();
        assert_eq!(creation.source_path(), Path::new("base.sql"));
        assert_eq!(creation.span().len(), create.len());
        assert!(original.applied_alter_locations().is_empty());
        let history = effective.applied_alter_locations();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].span().offset(), 0);
        assert_eq!(history[1].span().offset(), replace.len() + 2);
        Ok(())
    }

    #[test]
    fn storage_validation_uses_known_inherited_and_overridden_facts() -> testresult::TestResult {
        let mut context = ownership_context();
        let source = FullName::with_schema("public", "fixed_source");
        let layout = PhysicalTypeLayout::new(4, 'i', true);
        let source_definition = TypeDefinition::builtin(&source, Some(false))
            .with_physical_layout(layout)
            .with_storage(Some(TypeStorage::Plain));
        context.insert_shell_or_base_type(&source, &source_definition);
        for sql in [
            "CREATE TYPE public.inherited_fixed",
            "CREATE TYPE public.inherited_fixed (
                INPUT = input, OUTPUT = output, LIKE = fixed_source
            )",
            "CREATE TYPE public.overridden",
            "CREATE TYPE public.overridden (
                INPUT = input, OUTPUT = output, INTERNALLENGTH = VARIABLE,
                PASSEDBYVALUE = false, ALIGNMENT = double, LIKE = fixed_source, STORAGE = external
            )",
            "CREATE TYPE public.source AS ENUM ('value')",
            "CREATE TYPE public.unknown_layout",
            "CREATE TYPE public.unknown_layout (INPUT = input, OUTPUT = output, LIKE = source)",
            "CREATE TYPE public.known_length",
            "CREATE TYPE public.known_length (
                INPUT = input, OUTPUT = output, LIKE = source, INTERNALLENGTH = VARIABLE
            )",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }

        let inherited = context
            .as_catalog()
            .get_type_impl(&FullName::with_schema("public", "inherited_fixed"))
            .unwrap();
        assert_eq!(inherited.physical_layout(), Some(layout));
        assert_eq!(inherited.storage(), Some(TypeStorage::Plain));
        let overridden = context
            .as_catalog()
            .get_type_impl(&FullName::with_schema("public", "overridden"))
            .unwrap();
        assert_eq!(
            overridden.physical_layout(),
            Some(PhysicalTypeLayout::new(-1, 'd', false))
        );
        assert_eq!(overridden.storage(), Some(TypeStorage::External));

        for (sql, applicable) in [
            ("ALTER TYPE unknown_layout SET (STORAGE = extended)", false),
            ("ALTER TYPE known_length SET (STORAGE = plain)", false),
            ("ALTER TYPE known_length SET (STORAGE = extended)", true),
        ] {
            let result = apply_ownership_sql(context, sql)?;
            assert!(matches!(result.ast(), SemAst::AlterTypeSettings(change)
                if change.applicable() == applicable));
            context = result.into_context();
        }
        let effective = context
            .as_catalog()
            .get_type_impl(&FullName::with_schema("public", "known_length"))
            .unwrap();
        let layout = effective.physical_layout().unwrap();
        assert_eq!(layout.length(), Some(-1));
        assert_eq!(layout.alignment(), None);
        assert_eq!(layout.by_value(), None);
        assert_eq!(effective.storage(), Some(TypeStorage::Extended));
        Ok(())
    }

    #[test]
    fn updates_settings_and_rejects_partial_changes() -> testresult::TestResult {
        let mut context = ownership_context();
        let name = FullName::with_schema("public", "demo");
        let original = TypeDefinition::base(&name, 'U'.try_into()?, true)
            .with_physical_layout(PhysicalTypeLayout::new(-1, 'i', false))
            .with_storage(Some(TypeStorage::Plain));
        context.insert_shell_or_base_type(&name, &original);
        let original = context.as_catalog().get_type_impl(&name).unwrap().clone();
        let rejected = apply_ownership_sql(
            context,
            "ALTER TYPE public.demo SET (STORAGE = extended, STORAGE = bogus)",
        )?;
        assert!(matches!(rejected.ast(), SemAst::AlterTypeSettings(change)
            if !change.applicable()
                && change.target() == original.type_reference()
                && matches!(change.settings()[1].value(), BaseTypeSettingValue::Invalid(_))
        ));
        let context = rejected.into_context();
        assert_eq!(context.as_catalog().get_type_impl(&name), Some(&original));
        assert!(
            context
                .problems()
                .iter()
                .any(|problem| matches!(problem, AnalysisProblem::InvalidBaseType(_)))
        );

        let repeated = apply_ownership_sql(
            context,
            "ALTER TYPE public.demo SET (STORAGE = extended, STORAGE = plain)",
        )?;
        assert!(matches!(repeated.ast(), SemAst::AlterTypeSettings(change)
            if change.applicable()
                && matches!(change.settings()[0].value(), BaseTypeSettingValue::Storage(TypeStorage::Extended))
                && matches!(change.settings()[1].value(), BaseTypeSettingValue::Storage(TypeStorage::Plain))
        ));
        let context = repeated.into_context();
        assert_eq!(context.as_catalog().get_type_impl(&name), Some(&original));

        let accepted = apply_ownership_sql(
            context,
            "ALTER TYPE demo SET (STORAGE = extended, STORAGE = main, SEND = NONE)",
        )?;
        assert!(matches!(accepted.ast(), SemAst::AlterTypeSettings(change) if change.applicable()));
        let context = accepted.into_context();
        let mut expected = original.with_storage(Some(TypeStorage::Main));
        expected.remove_base_type_support_function("send");
        assert_eq!(context.as_catalog().get_type_impl(&name), Some(&expected));

        let rejected = apply_ownership_sql(context, "ALTER TYPE demo SET (STORAGE = plain)")?;
        assert!(
            matches!(rejected.ast(), SemAst::AlterTypeSettings(change) if !change.applicable())
        );
        assert_eq!(
            rejected.into_context().as_catalog().get_type_impl(&name),
            Some(&expected)
        );
        Ok(())
    }
}

/// One analyzed base-type option.
#[derive(Clone, Debug)]
pub struct BaseTypeSetting {
    name: String,
    value: BaseTypeSettingValue,
    span: Option<StringSpan>,
}

impl BaseTypeSetting {
    /// The PostgreSQL option name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The interpreted setting or its validation error.
    #[must_use]
    pub const fn value(&self) -> &BaseTypeSettingValue {
        &self.value
    }

    fn analyze(context: &impl ParseContext, definition: &Type, option: &BaseTypeOption) -> Self {
        Self {
            name: option.syntax().name().clone(),
            value: match validate_option(context, definition, option) {
                Ok(value) => value,
                Err(failure) => BaseTypeSettingValue::Invalid(failure.0),
            },
            span: option
                .location()
                .map(|span| StringSpan::new(span.offset(), span.len())),
        }
    }

    fn apply_to(&self, definition: &mut Type) {
        let role = BaseTypeOption::normalize_role(&self.name);
        match &self.value {
            BaseTypeSettingValue::Storage(value) => definition.set_storage(Some(*value)),
            BaseTypeSettingValue::SupportFunctionName(name) => {
                definition.assign_base_type_support_function(role, name);
            }
            BaseTypeSettingValue::RemoveRoutine => {
                definition.remove_base_type_support_function(role)
            }
            BaseTypeSettingValue::Invalid(_) => unreachable!("validated settings"),
        }
    }

    fn error(&self) -> Option<String> {
        match &self.value {
            BaseTypeSettingValue::Invalid(reason) => Some(reason.clone()),
            _ => None,
        }
    }
}

/// The outcome of interpreting one base-type option.
#[derive(Clone, Debug)]
pub enum BaseTypeSettingValue {
    /// A storage assignment that passed validation.
    Storage(TypeStorage),
    /// A written support-function name interpreted as an opaque DDL setting.
    SupportFunctionName(FullName),
    /// A support-function removal.
    RemoveRoutine,
    /// An invalid option or argument.
    Invalid(String),
}

impl AlterTypeSettings {
    pub(in crate::sem) fn analyze(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<SemAst, AnalysisError> {
        let requested = FullName::from_ast_name(self.name())?;
        let mut change = BaseTypeSettingsChange {
            name: requested.clone(),
            target: None,
            target_error: Some("type does not exist"),
            settings: Vec::new(),
        };
        if let Some(name) = context.resolve_declared_type_name(&requested, true) {
            let definition = context
                .get_type_impl(&name)
                .expect("resolved type is in the effective catalog");
            change.name = name;
            change.target = definition.type_reference().cloned();
            change.target_error = match definition.alterable_base() {
                Some(true) => None,
                Some(false) => {
                    Some("target is not a completed base type eligible for ALTER TYPE SET")
                }
                None => Some("catalog does not establish whether this is a completed base type"),
            };
            if change.target_error.is_none() {
                change.settings = self
                    .options()
                    .iter()
                    .map(|option| BaseTypeSetting::analyze(context, definition, option))
                    .collect();
            }
        }
        let diagnostic = if let Some(reason) = change.target_error {
            Some((reason.to_owned(), None))
        } else {
            change
                .settings
                .iter()
                .find_map(|setting| Some((setting.error()?, setting.span)))
        };
        if let Some((reason, span)) = diagnostic {
            context.report_analysis_problem(AnalysisProblem::invalid_base_type_settings(
                &(&change.name).into(),
                &reason,
                span,
            ))?;
        }
        Ok(SemAst::AlterTypeSettings(Box::new(change)))
    }

    pub(in crate::sem) fn analyze_and_apply<T: ParseContext>(
        &self,
        mut context: T,
    ) -> Result<AstAndContextPair<T>, AnalysisError> {
        let statement = self.analyze(&mut context)?;
        if let SemAst::AlterTypeSettings(change) = &statement {
            change.apply(&mut context);
        }
        Ok(AstAndContextPair::new(statement, context))
    }
}

fn validate_option(
    _context: &impl ParseContext,
    definition: &Type,
    option: &BaseTypeOption,
) -> Result<BaseTypeSettingValue, InvalidDefinition> {
    let role = option.role();
    // PostgreSQL accepts the ANALYSE alias only in CREATE TYPE.
    if role != option.syntax().name() {
        return Err(invalid(&format!(
            "unrecognized {} option",
            option.syntax().name()
        )));
    }
    match role {
        "storage" => validate_storage_option(definition, option),
        role if BaseTypeOptions::is_alterable_routine_role(role) => parse_support_setting(option),
        "input" | "output" | "internallength" | "passedbyvalue" | "alignment" | "like"
        | "category" | "preferred" | "default" | "element" | "delimiter" | "collatable" => {
            Err(invalid(&format!("type attribute {role} cannot be changed")))
        }
        _ => Err(invalid(&format!("unrecognized {role} option"))),
    }
}

fn validate_storage_option(
    definition: &Type,
    option: &BaseTypeOption,
) -> Result<BaseTypeSettingValue, InvalidDefinition> {
    if matches!(option.value(), Some(SyntaxValue::Type(ty)) if !ty.array_bounds().is_empty()) {
        return Err(invalid("unrecognized storage"));
    }
    validate_storage(definition, option.storage()?).map(BaseTypeSettingValue::Storage)
}

fn parse_support_setting(
    option: &BaseTypeOption,
) -> Result<BaseTypeSettingValue, InvalidDefinition> {
    // PostgreSQL's parser uses the same absent argument for NONE and a bare option.
    let Some(value) = option.value() else {
        return Ok(BaseTypeSettingValue::RemoveRoutine);
    };
    let routine = if let SyntaxValue::Expression(Expr::Literal(Literal::String(name))) = value {
        FullName::from_local_name(name)
    } else {
        option.qualified_name()?
    };
    Ok(BaseTypeSettingValue::SupportFunctionName(routine))
}

#[cfg(test)]
mod support_function_tests {
    use crate::{
        context::TypeInfoWrite,
        names::FullName,
        sem::{BaseTypeSettingValue, SemAst, TypeDefinition},
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn retains_opaque_support_function_names_in_semantic_ast() -> testresult::TestResult {
        let mut context = ownership_context();
        let target = FullName::with_schema("public", "demo");
        let type_definition = TypeDefinition::base(&target, 'U'.try_into()?, false);
        context.insert_shell_or_base_type(&target, &type_definition);
        let bytea = FullName::with_schema("pg_catalog", "bytea");
        context.insert_shell_or_base_type(&bytea, &TypeDefinition::builtin(&bytea, Some(false)));

        let context = apply_ownership_sql(
            context,
            "CREATE FUNCTION public.demo_send(public.demo) RETURNS bytea LANGUAGE internal AS 'textsend'",
        )?.into_context();
        let result = apply_ownership_sql(
            context,
            r#"ALTER TYPE demo SET (SEND = demo_send, RECEIVE = "Support.Schema"."DemoRecv")"#,
        )?;
        assert!(matches!(result.ast(), SemAst::AlterTypeSettings(change)
            if change.applicable()
                && change.target() == type_definition.type_reference()
                && matches!(change.settings()[0].value(), BaseTypeSettingValue::SupportFunctionName(name)
                    if name == &FullName::from_local_name("demo_send"))
                && matches!(change.settings()[1].value(), BaseTypeSettingValue::SupportFunctionName(name)
                    if name == &FullName::with_schema("Support.Schema", "DemoRecv"))
        ));
        let context = result.into_context();
        let effective = context.as_catalog().get_type_impl(&target).unwrap();
        let options = effective.base_type_options().unwrap();
        assert_eq!(effective.type_reference(), type_definition.type_reference());
        assert_eq!(
            options.support_function("receive"),
            Some(Some(&FullName::with_schema("Support.Schema", "DemoRecv")))
        );
        assert_eq!(options.support_function("analyze"), None);
        let result = apply_ownership_sql(context, "ALTER TYPE demo SET (ANALYSE = NONE)")?;
        assert!(matches!(result.ast(), SemAst::AlterTypeSettings(change)
            if !change.applicable() && change.settings()[0].name() == "analyse"));

        Ok(())
    }
}

fn validate_storage(
    definition: &Type,
    requested: TypeStorage,
) -> Result<TypeStorage, InvalidDefinition> {
    if requested == TypeStorage::Plain {
        match definition.storage() {
            Some(TypeStorage::Plain) => {}
            Some(_) => return Err(invalid("cannot change type's storage to PLAIN")),
            None => {
                return Err(invalid(
                    "catalog does not establish the type's current storage",
                ));
            }
        }
    } else {
        match definition
            .physical_layout()
            .unwrap_or_default()
            .is_varlena()
        {
            Some(true) => {}
            Some(false) => return Err(invalid("fixed-size types must have storage PLAIN")),
            None => {
                return Err(invalid(
                    "catalog does not establish the type's physical layout",
                ));
            }
        }
    }
    Ok(requested)
}
