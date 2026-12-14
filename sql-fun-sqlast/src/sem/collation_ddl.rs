//! Resolve standalone PostgreSQL collation DDL before changing the effective catalog.

use crate::{
    AstAndContextPair,
    ast::{
        self, Literal, ObjectKind,
        option_declaration::{DeclarationOptionValue as Value, OptionDeclaration as Declaration},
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
use std::collections::BTreeMap;

/// PostgreSQL collation declaration and its application decision.
#[derive(Debug, Clone)]
pub struct CreateCollation {
    target: Option<FullName>,
    source: Option<CatalogNameLookup>,
    definition: Option<CollationDefinition>,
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
        self.definition.as_ref()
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
        let schema = postgres_creation_schema(context, target.schema())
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
            let options = declaration_options(ast)?;
            let (provider, deterministic) = provider_settings(&options, context)?;
            CollationDefinition::declared(
                &name,
                context.database_collation(),
                provider,
                deterministic,
                &options,
            )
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
            self.definition = Some(definition)
        }
        Ok(())
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        ast: &Declaration,
        if_not_exists: bool,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(ast, if_not_exists, &mut context)?;
        if let Some(definition) = statement.definition() {
            context = context.install_collation(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateCollation(Box::new(statement)),
            context,
        ))
    }
}

fn declaration_options(
    ast: &Declaration,
) -> Result<BTreeMap<String, String>, Box<AnalysisProblem>> {
    let mut options = BTreeMap::new();
    for option in ast.options() {
        let key = option.key();
        if !matches!(
            key,
            "locale"
                | "lc_collate"
                | "lc_ctype"
                | "provider"
                | "deterministic"
                | "rules"
                | "version"
        ) {
            return Err(invalid(format!("unknown option {key}")));
        }
        let value = match option.value() {
            Some(Value::Name(n)) => n.parts().join("."),
            Some(Value::Literal(
                Literal::String(s) | Literal::Numeric(s) | Literal::Keyword(s),
            )) => s.clone(),
            Some(Value::Literal(Literal::Boolean(b))) => b.to_string(),
            Some(Value::Literal(Literal::Integer(i))) => i.to_string(),
            None if key == "deterministic" => "true".into(),
            _ => return Err(invalid(format!("missing or invalid {key}"))),
        };
        if options.insert(key.to_owned(), value).is_some() {
            return Err(invalid(format!("duplicate option {key}")));
        }
    }
    if options.contains_key("locale") {
        if options.contains_key("lc_collate") || options.contains_key("lc_ctype") {
            return Err(invalid(
                "LOCALE conflicts with LC_COLLATE or LC_CTYPE".into(),
            ));
        }
    } else if !options.contains_key("lc_collate") || !options.contains_key("lc_ctype") {
        return Err(invalid(
            "expected LOCALE or both LC_COLLATE and LC_CTYPE".into(),
        ));
    }
    Ok(options)
}

fn provider_settings(
    options: &BTreeMap<String, String>,
    context: &impl ParseContext,
) -> Result<(&'static str, bool), Box<AnalysisProblem>> {
    let major = context.postgres_version().map(|v| v.major());
    let provider = match options
        .get("provider")
        .map_or("libc", String::as_str)
        .to_ascii_lowercase()
        .as_str()
    {
        "libc" => "c",
        "icu" => "i",
        "builtin" if major.is_none_or(|v| v >= 17) => "b",
        other => return Err(invalid(format!("unknown provider {other}"))),
    };
    if provider != "c" && !options.contains_key("locale") {
        return Err(invalid("this provider requires LOCALE".into()));
    }
    if options.contains_key("rules") && (provider != "i" || major.is_some_and(|v| v < 16)) {
        return Err(invalid(
            "RULES requires ICU and PostgreSQL 16 or later".into(),
        ));
    }
    let deterministic = match options
        .get("deterministic")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        None | Some("true" | "on" | "1") => true,
        Some("false" | "off" | "0") if provider == "i" => false,
        Some("false" | "off" | "0") => {
            return Err(invalid("nondeterministic collations require ICU".into()));
        }
        _ => return Err(invalid("DETERMINISTIC requires a boolean".into())),
    };
    Ok((provider, deterministic))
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
