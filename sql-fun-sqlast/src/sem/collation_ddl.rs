//! Resolve standalone PostgreSQL collation DDL before changing the effective catalog.

use crate::context::SchemaId;
use crate::{
    AstAndContextPair,
    ast::{
        self, Literal, ObjectKind,
        option_declaration::{
            DeclarationOption, DeclarationOptionValue as Value, OptionDeclaration as Declaration,
        },
    },
    context::{
        ParseContext,
        dependency::{
            DependencyDropAnalysis, DependencyIdentity, DependencyRegistration,
            DependencyRemovalSource,
        },
    },
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, CatalogNameLookup, CollationDefinition,
        DropDependencyBehavior, OwnershipIdentity, SemAst, SourcePathWithSpan,
        problem::{CollateProblem, CreationProblem},
        search_path::{postgres_creation_schema, postgres_local_name},
    },
};

/// PostgreSQL collation declaration and its application decision.
#[derive(Debug, Clone)]
pub struct CreateCollation {
    target: Option<FullName>,
    source: Option<CatalogNameLookup>,
    definition: Option<(CollationDefinition, SchemaId)>,
    failure: Option<Box<AnalysisProblem>>,
    if_not_exists: bool,
}

fn invalid(reason: String) -> Box<AnalysisProblem> {
    Box::new(AnalysisProblem::collate(CollateProblem::Declaration(
        reason,
    )))
}

impl CreateCollation {
    /// Qualified creation name.
    pub const fn target(&self) -> Option<&FullName> {
        self.target.as_ref()
    }
    /// Completed FROM lookup, including an unresolved source.
    pub const fn source(&self) -> Option<&CatalogNameLookup> {
        self.source.as_ref()
    }
    /// Definition to install, absent for rejected or skipped declarations.
    pub const fn definition(&self) -> Option<&CollationDefinition> {
        match &self.definition {
            Some((definition, _)) => Some(definition),
            None => None,
        }
    }
    /// Rejection reason, absent on success or IF NOT EXISTS skip.
    pub fn failure(&self) -> Option<&AnalysisProblem> {
        self.failure.as_deref()
    }
    /// Whether the declaration permits a duplicate.
    pub const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }

    pub(crate) fn analyze(
        ast: &Declaration,
        if_not_exists: bool,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut statement = Self {
            target: None,
            source: None,
            definition: None,
            failure: None,
            if_not_exists,
        };
        if let Err(problem) = statement.resolve(ast, context) {
            context.report_analysis_problem((*problem).clone())?;
            statement.failure = Some(problem);
        }
        Ok(statement)
    }

    fn resolve(
        &mut self,
        ast: &Declaration,
        context: &impl ParseContext,
    ) -> Result<(), Box<AnalysisProblem>> {
        let target =
            postgres_local_name(ast.name().parts(), context).map_err(|e| invalid(e.to_string()))?;
        let (schema, schema_id) = postgres_creation_schema(context, target.schema())
            .ok_or_else(|| invalid(format!("no creation schema for {target}")))?;
        let name = target.replace_schema(&schema);
        self.target = Some(name.clone());
        let definition = if let [option] = ast.options()
            && option.key() == "from"
            && let Some(Value::Name(source)) = option.value()
        {
            let requested =
                postgres_local_name(source.parts(), context).map_err(|e| invalid(e.to_string()))?;
            let lookup = self.source.insert(context.lookup_collation(&requested));
            let Some(key) = lookup.resolved_name() else {
                return Err(Box::new(AnalysisProblem::collation_name_not_found(
                    &requested.to_string(),
                )));
            };
            let original = context
                .collation_definition(key)
                .expect("resolved PostgreSQL collation");
            if original.provider() == "d" {
                return Err(invalid("cannot copy the default collation".into()));
            }
            original.copy_as(&name)
        } else {
            let options = CollationOptions::analyze(ast, context)?;
            CollationDefinition::declared(&name, context, &options)
        };
        if context.collation_definition(&name).is_some() {
            if !self.if_not_exists {
                return Err(Box::new(AnalysisProblem::creation(CreationProblem::named(
                    &name,
                    "collation",
                    &context.get_span().copied().unwrap_or_default(),
                ))));
            }
        } else {
            self.definition = Some((definition, schema_id))
        }
        Ok(())
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Declaration,
        if_not_exists: bool,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, if_not_exists, &mut context)?;
        if let Some((definition, id)) = &statement.definition {
            context = context.install_collation(*id, definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateCollation(Box::new(statement)),
            context,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Provider {
    Libc,
    Icu,
    Builtin,
}

impl Provider {
    fn parse(value: &str, context: &impl ParseContext) -> Result<Self, Box<AnalysisProblem>> {
        match value.to_ascii_lowercase().as_str() {
            "libc" => Ok(Self::Libc),
            "icu" => Ok(Self::Icu),
            "builtin" if context.postgres_version().is_none_or(|v| v.major() >= 17) => {
                Ok(Self::Builtin)
            }
            _ => Err(invalid(format!("unknown provider {value}"))),
        }
    }
}

#[derive(Debug, derive_getters::Getters)]
pub(super) struct CollationOptions {
    #[getter(skip)]
    provider: Provider,
    #[getter(copy)]
    deterministic: bool,
    locale: Option<String>,
    collate: Option<String>,
    ctype: Option<String>,
    rules: Option<String>,
    version: Option<String>,
}

impl CollationOptions {
    fn analyze(
        ast: &Declaration,
        context: &impl ParseContext,
    ) -> Result<Self, Box<AnalysisProblem>> {
        let mut result = Self {
            provider: Provider::Libc,
            deterministic: true,
            locale: None,
            collate: None,
            ctype: None,
            rules: None,
            version: None,
        };
        let mut seen = std::collections::HashSet::new();
        for option in ast.options() {
            let key = option.key();
            if !seen.insert(key) {
                return Err(invalid(format!("duplicate option {key}")));
            }
            match key {
                "deterministic" => result.deterministic = Self::boolean(option)?,
                "provider" => result.provider = Provider::parse(&Self::string(option)?, context)?,
                "locale" => result.locale = Some(Self::string(option)?),
                "lc_collate" => result.collate = Some(Self::string(option)?),
                "lc_ctype" => result.ctype = Some(Self::string(option)?),
                "rules" => result.rules = Some(Self::string(option)?),
                "version" => result.version = Some(Self::string(option)?),
                _ => return Err(invalid(format!("unknown option {key}"))),
            }
        }
        result.validate(context)?;
        Ok(result)
    }

    // PostgreSQL defGetBoolean accepts integer nodes 0 and 1, but not their quoted spellings.
    fn boolean(option: &DeclarationOption) -> Result<bool, Box<AnalysisProblem>> {
        match option.value() {
            None | Some(Value::Literal(Literal::Integer(1))) => return Ok(true),
            Some(Value::Literal(Literal::Integer(0))) => return Ok(false),
            Some(Value::Literal(Literal::Boolean(value))) => return Ok(*value),
            _ => {}
        }
        match Self::string(option)?.to_ascii_lowercase().as_str() {
            "true" | "on" => Ok(true),
            "false" | "off" => Ok(false),
            _ => Err(invalid("DETERMINISTIC requires a boolean".into())),
        }
    }

    // defGetString renders a type name without modifiers and with one suffix for any array rank.
    fn string(option: &DeclarationOption) -> Result<String, Box<AnalysisProblem>> {
        match option.value() {
            Some(Value::Name(name)) => {
                let mut text = name.parts().join(".");
                if option.is_array() {
                    text.push_str("[]");
                }
                Ok(text)
            }
            Some(Value::Literal(Literal::String(s) | Literal::Numeric(s))) => Ok(s.clone()),
            Some(Value::Literal(Literal::Boolean(b))) => Ok(b.to_string()),
            Some(Value::Literal(Literal::Integer(i))) => Ok(i.to_string()),
            _ => Err(invalid(format!("missing or invalid {}", option.key()))),
        }
    }

    fn validate(&mut self, context: &impl ParseContext) -> Result<(), Box<AnalysisProblem>> {
        if self.locale.is_some() && (self.collate.is_some() || self.ctype.is_some()) {
            return Err(invalid(
                "LOCALE conflicts with LC_COLLATE or LC_CTYPE".into(),
            ));
        }
        if self.provider == Provider::Libc {
            if let Some(locale) = self.locale.take() {
                self.collate = Some(locale.clone());
                self.ctype = Some(locale);
            } else if self.collate.is_none() || self.ctype.is_none() {
                return Err(invalid(
                    "expected LOCALE or both LC_COLLATE and LC_CTYPE".into(),
                ));
            }
        } else if self.locale.is_none() {
            return Err(invalid("this provider requires LOCALE".into()));
        }
        if self.rules.is_some()
            && (self.provider != Provider::Icu
                || context.postgres_version().is_some_and(|v| v.major() < 16))
        {
            return Err(invalid(
                "RULES requires ICU and PostgreSQL 16 or later".into(),
            ));
        }
        if !self.deterministic && self.provider != Provider::Icu {
            return Err(invalid("nondeterministic collations require ICU".into()));
        }
        Ok(())
    }

    pub(super) const fn provider_code(&self) -> &'static str {
        match self.provider {
            Provider::Libc => "c",
            Provider::Icu => "i",
            Provider::Builtin => "b",
        }
    }

    pub(super) fn encoding(&self, context: &impl ParseContext) -> i32 {
        match self.provider {
            Provider::Libc => context
                .database_collation()
                .map_or(-1, |database| database.encoding()),
            Provider::Icu | Provider::Builtin => -1,
        }
    }
}

#[cfg(test)]
mod option_tests {
    use crate::{context::ConflictInfoRead, names::FullName, test_helpers::schema_creation};

    #[test]
    fn collation_options_preserve_postgres_value_forms() -> testresult::TestResult {
        let context = schema_creation::postgres(
            "CREATE COLLATION public.bad_zero (provider=icu, locale='und', deterministic='0');
             CREATE COLLATION public.bad_one (locale='C', deterministic='1');
             CREATE COLLATION public.bad_float (locale='C', deterministic=1.0);
             CREATE COLLATION public.bad_array (locale='C', deterministic=\"true\"[]);
             CREATE COLLATION public.zero (provider=icu, locale='und', deterministic=0, version=int[][]);
             CREATE COLLATION public.one (locale='C', deterministic=1, version=1.0);
             CREATE COLLATION public.bare (locale='C', deterministic, version=operator(pg_catalog.+));
             CREATE COLLATION public.mixed (locale='C', deterministic='True', version='0');")?;
        assert_eq!(context.problems().len(), 4, "{:?}", context.problems());
        for (name, deterministic, version) in [
            ("zero", false, "pg_catalog.int4[]"),
            ("one", true, "1.0"),
            ("bare", true, "pg_catalog.+"),
            ("mixed", true, "0"),
        ] {
            let definition = context
                .collation_definition(&FullName::with_schema("public", name))
                .unwrap();
            assert_eq!(definition.deterministic(), deterministic);
            assert_eq!(definition.version().as_deref(), Some(version));
        }
        Ok(())
    }
}

/// Preflighted PostgreSQL collation removal.
#[derive(Debug, Clone)]
pub struct DropCollation {
    source: Option<SourcePathWithSpan>,
    targets: Vec<CatalogNameLookup>,
    behavior: DropDependencyBehavior,
    if_exists: bool,
    failures: Vec<AnalysisProblem>,
    removals: Vec<DependencyRegistration>,
}
impl DropCollation {
    /// Written names and completed bindings.
    pub fn targets(&self) -> &[CatalogNameLookup] {
        &self.targets
    }
    /// Whether the entire statement can be applied.
    pub const fn applicable(&self) -> bool {
        self.failures.is_empty()
    }
    /// Reasons for rejecting the statement.
    pub fn failures(&self) -> &[AnalysisProblem] {
        &self.failures
    }
    /// Requested dependency behavior.
    pub const fn behavior(&self) -> &DropDependencyBehavior {
        &self.behavior
    }
    /// Whether missing targets are skipped.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    pub(crate) const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }
    pub(crate) fn removals(&self) -> &[DependencyRegistration] {
        &self.removals
    }

    pub(crate) fn analyze(
        ast: &ast::DropCollation,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut drop = Self {
            source: context.get_source_path_with_span().cloned(),
            targets: Vec::new(),
            behavior: DropDependencyBehavior::from_ast(&ast.behavior()),
            if_exists: ast.if_exists(),
            failures: Vec::new(),
            removals: Vec::new(),
        };
        for target in ast.targets() {
            match postgres_local_name(target.parts(), context) {
                Ok(name) => drop.resolve(&name, context),
                Err(e) => drop.failures.push(*invalid(e.to_string())),
            }
        }
        if drop.applicable() {
            let targets = drop
                .targets
                .iter()
                .filter_map(CatalogNameLookup::resolved_name)
                .map(DependencyIdentity::collation)
                .collect::<Vec<_>>();
            match DependencyDropAnalysis::default().resolve_all(
                context,
                &targets,
                drop.behavior.is_cascade(),
            )? {
                Ok(removals) => {
                    let source = DependencyRemovalSource::from_collation_drop(drop.source());
                    if let Some(blocker) = source.blocking_removal(context, &removals)? {
                        drop.reject_dependency(blocker, context);
                    } else {
                        drop.removals = removals;
                    }
                }
                Err(blocker) => drop.reject_dependency(&blocker, context),
            }
        }
        for failure in &drop.failures {
            context.report_analysis_problem(failure.clone())?
        }
        Ok(drop)
    }
    fn reject_dependency(&mut self, blocker: &DependencyIdentity, context: &impl ParseContext) {
        let name = blocker.diagnostic_name(context).map_or_else(
            || "a registered dependent object".to_owned(),
            |n| format!("dependent object {n}"),
        );
        self.block(name);
    }
    fn block(&mut self, reason: String) {
        self.failures
            .push(AnalysisProblem::collate(CollateProblem::DropBlocked(
                reason,
            )))
    }
    fn resolve(&mut self, name: &FullName, context: &impl ParseContext) {
        let lookup = context.lookup_collation(name);
        if let Some(key) = lookup.resolved_name() {
            let member = OwnershipIdentity::named(ObjectKind::COLLATION, key);
            if context
                .collation_definition(key)
                .is_some_and(|d| d.is_system_required(context))
            {
                self.block(format!("system-required collation {key}"))
            } else if let Some(extension) = context.extension_membership(&member)
                && context.active_extension() != Some(extension)
            {
                self.block(format!("extension membership of {key}"))
            }
        } else if !self.if_exists {
            self.failures
                .push(AnalysisProblem::collation_name_not_found(&name.to_string()))
        }
        self.targets.push(lookup);
    }
    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &ast::DropCollation,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, &mut context)?;
        context = context.apply_drop_collation(&statement)?;
        Ok(AstAndContextPair::new(
            SemAst::DropCollation(Box::new(statement)),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::Dialect,
        context::{ConflictInfoRead, ParseContext},
        names::FullName,
        parse_statements,
        sem::SemAst,
        test_helpers::{
            conflict_masters::collation_removal_context, create_cache_context, schema_creation,
        },
    };

    #[test]
    fn collation_ddl_retains_failed_bindings_and_preserves_parent() -> testresult::TestResult {
        let parent = schema_creation::apply(
            collation_removal_context(),
            "CREATE COLLATION original (provider = icu, locale = 'offline-X', deterministic = false);
             CREATE COLLATION public.copied FROM original;
             DROP COLLATION original;
             CREATE TABLE public.items (payload text COLLATE copied);",
        )?;
        assert!(parent.problems().is_empty(), "{:?}", parent.problems());
        let parent = parent.freeze();
        let name = FullName::with_schema("public", "copied");
        let copied = parent.collation_definition(&name).unwrap();
        assert_eq!(copied.locale().as_deref(), Some("offline-X"));
        assert!(!copied.deterministic());
        let mut context = schema_creation::child(parent.clone());
        let mut parsed = parse_statements(
            "CREATE COLLATION IF NOT EXISTS public.copied FROM public.absent;
             DROP COLLATION public.copied, public.absent CASCADE;
             DROP COLLATION public.copied RESTRICT;",
            Dialect::postgres(),
        );
        let syntax = parsed.next().unwrap()?;
        let result = SemAst::apply_ast_node(syntax.node(), context, &mut create_cache_context())?;
        let SemAst::CreateCollation(create) = result.ast() else {
            panic!("expected CREATE COLLATION")
        };
        assert!(create.source().unwrap().is_missing());
        assert!(create.failure().is_some());
        context = result.into_context();
        for syntax in parsed {
            let result =
                SemAst::apply_ast_node(syntax?.node(), context, &mut create_cache_context())?;
            let SemAst::DropCollation(drop) = result.ast() else {
                panic!("expected DROP COLLATION")
            };
            assert!(!drop.applicable());
            assert_eq!(drop.targets()[0].resolved_name(), Some(&name));
            context = result.into_context();
            assert_eq!(context.collation_definition(&name), Some(copied));
        }
        let child = schema_creation::apply(
            context,
            "DROP COLLATION public.copied CASCADE;
             CREATE COLLATION public.copied (locale='C');",
        )?;
        assert_eq!(
            child
                .collation_definition(&name)
                .unwrap()
                .collate()
                .as_deref(),
            Some("C")
        );
        assert_eq!(child.collation_definition(&name).unwrap().encoding(), 6);
        assert_eq!(parent.collation_definition(&name), Some(copied));
        Ok(())
    }

    #[test]
    fn collation_ddl_rejects_conflicts_without_requiring_host_metadata() -> testresult::TestResult {
        let context = schema_creation::postgres(
            "CREATE COLLATION public.bad (locale='C', lc_ctype='C');
             CREATE COLLATION public.good (locale='not-installed');
             CREATE COLLATION public.good (locale='C');
             CREATE COLLATION IF NOT EXISTS public.good (locale='C');",
        )?;
        assert!(context.database_collation().is_none());
        assert_eq!(context.problems().len(), 2, "{:?}", context.problems());
        assert_eq!(context.problems()[0].code(), "collation_declaration");
        assert!(
            context
                .collation_definition(&FullName::with_schema("public", "bad"))
                .is_none()
        );
        let declared = context
            .collation_definition(&FullName::with_schema("public", "good"))
            .unwrap();
        assert_eq!(declared.collate().as_deref(), Some("not-installed"));
        Ok(())
    }

    #[test]
    fn collation_ddl_protects_members_until_detached() -> testresult::TestResult {
        let context = schema_creation::apply(
            collation_removal_context(),
            "CREATE EXTENSION locale_probe;
             CREATE COLLATION public.member FROM pg_catalog.\"C\";
             ALTER EXTENSION locale_probe ADD COLLATION public.member;
             DROP COLLATION public.member CASCADE;
             DROP COLLATION IF EXISTS pg_catalog.\"C\" CASCADE;",
        )?;
        assert_eq!(context.problems().len(), 2, "{:?}", context.problems());
        let name = FullName::with_schema("public", "member");
        assert!(context.collation_definition(&name).is_some());
        let context = schema_creation::apply(
            context,
            "ALTER EXTENSION locale_probe DROP COLLATION public.member;
             DROP COLLATION public.member;",
        )?;
        assert!(context.collation_definition(&name).is_none());
        assert_eq!(context.problems().len(), 2);
        Ok(())
    }
}
