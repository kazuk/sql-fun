//! SQL-visible text search mappings. Token names are opaque parser inputs.
use crate::{
    AstAndContextPair,
    ast::mapping::{Action, Mapping},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, SemAst, TextSearchConfigurationDefinition,
        TextSearchConfigurationId,
        search_path::{expand_search_path_inst, postgres_local_name},
    },
};
use std::collections::{HashMap, HashSet};

/// Known lists and explicit deletions over a possibly incomplete baseline.
#[derive(Clone, Debug, Default)]
pub struct MappingState {
    incomplete: bool,
    entries: HashMap<String, Vec<FullName>>,
}

impl MappingState {
    pub(super) const fn mark_incomplete(&mut self) {
        self.incomplete = true;
    }

    /// Whether all dictionary uses are known.
    pub const fn is_complete(&self) -> bool {
        !self.incomplete
    }

    /// None means unknown. An empty slice means known absent.
    pub fn lookup(&self, token: &str) -> Option<&[FullName]> {
        match self.entries.get(token) {
            Some(list) => Some(list),
            None if self.incomplete => None,
            None => Some(&[]),
        }
    }

    pub(crate) fn dictionaries(&self) -> HashSet<FullName> {
        self.entries.values().flatten().cloned().collect()
    }

    fn edit(
        &mut self,
        syntax: &Mapping,
        dictionaries: &[FullName],
        unchecked: &mut Vec<String>,
    ) -> Result<(), MappingFailure> {
        if matches!(syntax.action(), Action::Replace) {
            for (token, list) in &mut self.entries {
                if syntax.tokens().is_empty() || syntax.tokens().contains(token) {
                    for entry in list {
                        if entry == &dictionaries[0] {
                            entry.clone_from(&dictionaries[1]);
                        }
                    }
                }
            }
            return Ok(());
        }
        for token in syntax.tokens() {
            match (syntax.action(), self.lookup(token)) {
                (Action::Add, Some([_, ..])) => {
                    return Err(MappingFailure::AlreadyMapped(token.clone()));
                }
                (Action::Drop(false), Some([])) => {
                    return Err(MappingFailure::NotMapped(token.clone()));
                }
                (Action::Add | Action::Drop(false), None) => unchecked.push(token.clone()),
                _ => {}
            }
        }
        for token in syntax.tokens() {
            self.entries.insert(token.clone(), dictionaries.to_vec());
        }
        Ok(())
    }
}

/// Reason a mapping edit was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MappingFailure {
    /// Configuration lookup failed.
    Configuration(String),
    /// Dictionary lookup failed.
    Dictionary(String),
    /// ADD would overwrite an existing mapping.
    AlreadyMapped(String),
    /// DROP requires an existing mapping.
    NotMapped(String),
}

impl MappingFailure {
    fn message(&self) -> String {
        match self {
            Self::Configuration(message) | Self::Dictionary(message) => message.clone(),
            Self::AlreadyMapped(token) => format!("mapping for token type {token} already exists"),
            Self::NotMapped(token) => format!("mapping for token type {token} does not exist"),
        }
    }
}

/// Bindings and staged catalog result of ALTER TEXT SEARCH CONFIGURATION.
#[derive(Clone, Debug)]
pub struct AlterTextSearchConfiguration {
    tokens: Vec<String>,
    target: Result<TextSearchConfigurationId, MappingFailure>,
    dictionaries: Vec<Result<FullName, MappingFailure>>,
    unchecked: Vec<String>,
    outcome: Result<TextSearchConfigurationDefinition, MappingFailure>,
}

impl AlterTextSearchConfiguration {
    /// Requested token aliases in statement order. Empty for global replacement.
    pub fn tokens(&self) -> &[String] {
        &self.tokens
    }

    /// Stable configuration binding, independent of edit validity.
    pub const fn target(&self) -> &Result<TextSearchConfigurationId, MappingFailure> {
        &self.target
    }
    /// Ordered dictionary bindings, including failed lookups.
    pub fn dictionaries(&self) -> &[Result<FullName, MappingFailure>] {
        &self.dictionaries
    }
    /// Tokens whose prior mapping presence could not be checked.
    pub fn unchecked_tokens(&self) -> &[String] {
        &self.unchecked
    }
    /// Updated definition on assumed SQL success, or a known rejection.
    pub const fn outcome(&self) -> &Result<TextSearchConfigurationDefinition, MappingFailure> {
        &self.outcome
    }

    pub(crate) fn analyze(
        syntax: &Mapping,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let target = resolve_target(syntax.target(), context);
        let dictionaries: Vec<_> = syntax
            .dictionaries()
            .map(|parts| resolve_dictionary(parts, context))
            .collect();
        let binding = target
            .as_ref()
            .map(|definition| definition.id())
            .map_err(Clone::clone);
        let mut unchecked = Vec::new();
        let outcome = target.and_then(|definition| {
            let names = dictionaries
                .iter()
                .cloned()
                .collect::<Result<Vec<_>, _>>()?;
            let mut mappings = definition.mappings().clone();
            mappings.edit(syntax, &names, &mut unchecked)?;
            Ok(definition.with_mappings(mappings))
        });
        if let Err(failure) = &outcome {
            context.report_analysis_problem(AnalysisProblem::InvalidTextSearchConfiguration(
                failure.message(),
                context.get_span().map(Into::into),
            ))?;
        }
        Ok(Self {
            tokens: syntax.tokens().to_vec(),
            target: binding,
            dictionaries,
            unchecked,
            outcome,
        })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Mapping,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Ok(definition) = statement.outcome() {
            context = context.update_text_search_configuration(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::AlterTextSearchConfiguration(Box::new(statement)),
            context,
        ))
    }
}

fn resolve_target<'a>(
    parts: &[String],
    context: &'a impl ParseContext,
) -> Result<&'a TextSearchConfigurationDefinition, MappingFailure> {
    let name = postgres_local_name(parts, context)
        .map_err(|error| MappingFailure::Configuration(error.to_string()))?;
    expand_search_path_inst(context, &name, |key| context.text_search_configuration(key))
        .ok_or_else(|| {
            MappingFailure::Configuration(format!(
                "text search configuration {name} does not exist"
            ))
        })
}

fn resolve_dictionary(
    parts: &[String],
    context: &impl ParseContext,
) -> Result<FullName, MappingFailure> {
    let name = postgres_local_name(parts, context)
        .map_err(|error| MappingFailure::Dictionary(error.to_string()))?;
    expand_search_path_inst(context, &name, |key| context.text_search_dictionary(key))
        .map(|dictionary| dictionary.name().clone())
        .ok_or_else(|| {
            MappingFailure::Dictionary(format!("text search dictionary {name} does not exist"))
        })
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::Dialect,
        context::{
            BaseParseContext, ParseContext, TextSearchConfigurationInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        parse_statements,
        sem::{SemAst, TypeReference},
        test_helpers::{
            TestParseContext, create_cache_context,
            schema_creation::{apply, child},
            search_path::search_path,
        },
    };

    #[test]
    fn unknown_baseline_retains_edits_and_copy_dependencies() -> testresult::TestResult {
        let mut inventory = TestParseContext::default();
        inventory.set_search_path(&search_path(&["public"]));
        inventory.setup_type(TypeReference::from_master_type_name("internal"));
        let mut builtin = child(inventory.freeze());
        builtin.enter_builtin_snapshot();
        let builtin = apply(
            builtin,
            "CREATE TEXT SEARCH CONFIGURATION public.src (PARSER = opaque);",
        )?
        .freeze();
        let context = apply(
            child(builtin.clone()),
            "
            CREATE EXTENSION owner_probe;
            CREATE FUNCTION public.lexize(internal, internal, internal, internal)
                RETURNS internal AS 'fixture' LANGUAGE C;
            CREATE TEXT SEARCH TEMPLATE public.t (LEXIZE = lexize);
            CREATE TEXT SEARCH DICTIONARY public.d (TEMPLATE = public.t);
            CREATE TEXT SEARCH DICTIONARY public.e (TEMPLATE = public.t);",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let src = FullName::with_schema("public", "src");
        let original = builtin.text_search_configuration(&src).unwrap();
        let syntax = parse_statements(
            "ALTER TEXT SEARCH CONFIGURATION src ADD MAPPING FOR word, custom WITH d,e,d",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let result = SemAst::apply_ast_node(syntax.node(), context, &mut create_cache_context())?;
        let SemAst::AlterTextSearchConfiguration(edit) = result.ast() else {
            panic!("expected mapping")
        };
        assert_eq!(edit.target(), &Ok(original.id()));
        assert_eq!(edit.unchecked_tokens(), ["word", "custom"]);
        let d = FullName::with_schema("public", "d");
        let e = FullName::with_schema("public", "e");
        assert_eq!(
            edit.dictionaries(),
            [Ok(d.clone()), Ok(e.clone()), Ok(d.clone())]
        );
        let context = apply(
            result.into_context(),
            "
            CREATE TEXT SEARCH CONFIGURATION public.snapshot (COPY = src);
            ALTER TEXT SEARCH CONFIGURATION src ALTER MAPPING FOR word REPLACE d WITH e;",
        )?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let parent = context.freeze();
        let source = parent.text_search_configuration(&src).unwrap();
        assert_eq!(
            source.mappings().lookup("word"),
            Some([e.clone(), e.clone(), e.clone()].as_slice())
        );
        assert_eq!(
            source.mappings().lookup("custom"),
            Some([d.clone(), e.clone(), d.clone()].as_slice())
        );
        let dictionary = DependencyIdentity::TextSearchDictionary(d);
        assert_eq!(parent.direct_dependents(&dictionary).len(), 2);
        assert_eq!(original.mappings().lookup("word"), None);
        let context = apply(
            child(parent.clone()),
            "
            ALTER TEXT SEARCH CONFIGURATION src ADD MAPPING FOR fresh, word WITH d;
            ALTER TEXT SEARCH CONFIGURATION src DROP MAPPING FOR custom;
            ALTER TEXT SEARCH CONFIGURATION src ALTER MAPPING REPLACE e WITH d;
            ALTER TEXT SEARCH CONFIGURATION src ALTER MAPPING FOR word WITH e;",
        )?;
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        let edited = context.text_search_configuration(&src).unwrap();
        assert_eq!(edited.id(), original.id());
        assert_eq!(edited.mappings().lookup("fresh"), None);
        assert_eq!(edited.mappings().lookup("custom"), Some([].as_slice()));
        assert_eq!(edited.mappings().lookup("word"), Some([e].as_slice()));
        assert_eq!(context.direct_dependents(&dictionary).len(), 1);
        let snapshot = FullName::with_schema("public", "snapshot");
        assert!(
            !context
                .text_search_configuration(&snapshot)
                .unwrap()
                .mappings()
                .is_complete()
        );
        let context = apply(
            context,
            "ALTER EXTENSION owner_probe ADD TEXT SEARCH DICTIONARY public.d; DROP EXTENSION owner_probe RESTRICT;",
        )?;
        assert!(context.text_search_configuration(&snapshot).is_some());
        assert_eq!(context.problems().len(), 2);
        let context = apply(context, "DROP EXTENSION owner_probe CASCADE;")?;
        assert!(context.text_search_configuration(&snapshot).is_none());
        assert!(context.text_search_configuration(&src).is_some());
        assert_eq!(parent.direct_dependents(&dictionary).len(), 2);
        Ok(())
    }
}
