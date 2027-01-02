//! SQL-visible text search mappings. Token names are opaque parser inputs.
use crate::{
    AstAndContextPair,
    ast::{Action, Mapping},
    catalog_objects::TextSearchConfiguration,
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, SemAst, TextSearchConfigurationDefinition,
        TextSearchConfigurationId, TextSearchDictionaryId,
        search_path::{expand_search_path_inst, postgres_local_name},
    },
};
use std::collections::{HashMap, HashSet};

/// Requested change, retained even when the statement is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappingOperation {
    /// Install a mapping for an unmapped token.
    Add,
    /// Set the ordered list regardless of prior presence.
    Set,
    /// Substitute a dictionary in selected or all mappings.
    Replace,
    /// Remove mappings. The flag records IF EXISTS.
    Drop(bool),
}

impl MappingOperation {
    const fn add() -> Self {
        Self::Add
    }
    const fn set() -> Self {
        Self::Set
    }
    const fn replace() -> Self {
        Self::Replace
    }
    const fn drop_mapping(if_exists: bool) -> Self {
        Self::Drop(if_exists)
    }

    fn check_token(self, token: &str, mapped: bool) -> Result<(), MappingFailure> {
        match (self, mapped) {
            (Self::Add, true) => return Err(MappingFailure::already_mapped(token)),
            (Self::Drop(false), false) => return Err(MappingFailure::not_mapped(token)),
            _ => {}
        }
        Ok(())
    }

    const fn replaces_dictionary(self) -> bool {
        matches!(self, Self::Replace)
    }
}

impl From<&Action> for MappingOperation {
    fn from(action: &Action) -> Self {
        match action {
            Action::Add => Self::add(),
            Action::Set => Self::set(),
            Action::Replace => Self::replace(),
            Action::Drop(if_exists) => Self::drop_mapping(*if_exists),
        }
    }
}

#[derive(Default)]
pub(crate) struct DictionaryReferences(HashSet<TextSearchDictionaryId>);

impl DictionaryReferences {
    pub(crate) fn added_since<'a>(
        &'a self,
        previous: &'a Self,
    ) -> impl Iterator<Item = &'a TextSearchDictionaryId> {
        self.0.difference(&previous.0)
    }
    pub(crate) fn removed_since<'a>(
        &'a self,
        previous: &'a Self,
    ) -> impl Iterator<Item = &'a TextSearchDictionaryId> {
        previous.0.difference(&self.0)
    }
}

impl From<&MappingState> for DictionaryReferences {
    fn from(state: &MappingState) -> Self {
        Self(
            state
                .entries
                .values()
                .flatten()
                .map(|dictionary| dictionary.id)
                .collect(),
        )
    }
}

/// Ordered dictionary lists for mapped tokens.
#[derive(Clone, Debug, Default)]
pub struct MappingState {
    entries: HashMap<String, Vec<DictionaryBinding>>,
}

#[derive(Clone, Debug)]
struct DictionaryBinding {
    name: FullName,
    id: TextSearchDictionaryId,
}

impl MappingState {
    /// Names captured when the token's ordered dictionary bindings were analyzed.
    pub fn lookup(&self, token: &str) -> impl ExactSizeIterator<Item = &FullName> {
        self.entries
            .get(token)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|dictionary| &dictionary.name)
    }

    pub(crate) fn dictionaries(&self) -> DictionaryReferences {
        DictionaryReferences::from(self)
    }

    fn edit(
        &mut self,
        operation: MappingOperation,
        tokens: &[String],
        dictionaries: &[DictionaryBinding],
    ) -> Result<(), MappingFailure> {
        if operation.replaces_dictionary() {
            self.replace_dictionaries(tokens, dictionaries);
            return Ok(());
        }
        self.validate_tokens(operation, tokens)?;
        for token in tokens {
            if dictionaries.is_empty() {
                self.entries.remove(token);
            } else {
                self.entries.insert(token.clone(), dictionaries.to_vec());
            }
        }
        Ok(())
    }

    fn replace_dictionaries(&mut self, tokens: &[String], dictionaries: &[DictionaryBinding]) {
        for (token, list) in &mut self.entries {
            if tokens.is_empty() || tokens.contains(token) {
                for dictionary in list {
                    if dictionary.id == dictionaries[0].id {
                        dictionary.clone_from(&dictionaries[1]);
                    }
                }
            }
        }
    }

    fn validate_tokens(
        &self,
        operation: MappingOperation,
        tokens: &[String],
    ) -> Result<(), MappingFailure> {
        for token in tokens {
            operation.check_token(token, self.entries.contains_key(token))?;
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
    const fn configuration(message: String) -> Self {
        Self::Configuration(message)
    }
    const fn dictionary(message: String) -> Self {
        Self::Dictionary(message)
    }
    fn already_mapped(token: &str) -> Self {
        Self::AlreadyMapped(token.to_owned())
    }
    fn not_mapped(token: &str) -> Self {
        Self::NotMapped(token.to_owned())
    }

    fn message(&self) -> String {
        match self {
            Self::Configuration(message) | Self::Dictionary(message) => message.clone(),
            Self::AlreadyMapped(token) => format!("mapping for token type {token} already exists"),
            Self::NotMapped(token) => format!("mapping for token type {token} does not exist"),
        }
    }
}

fn resolve_target<'a>(
    parts: &[String],
    context: &'a impl ParseContext,
) -> Result<&'a TextSearchConfiguration, MappingFailure> {
    let name = postgres_local_name(parts, context)
        .map_err(|error| MappingFailure::configuration(error.to_string()))?;
    expand_search_path_inst(context, &name, |key| context.text_search_configuration(key))
        .ok_or_else(|| {
            MappingFailure::configuration(format!(
                "text search configuration {name} does not exist"
            ))
        })
}

fn resolve_dictionary(
    parts: &[String],
    context: &impl ParseContext,
) -> Result<DictionaryBinding, MappingFailure> {
    let name = postgres_local_name(parts, context)
        .map_err(|error| MappingFailure::dictionary(error.to_string()))?;
    expand_search_path_inst(context, &name, |key| context.text_search_dictionary(key))
        .map(|dictionary| DictionaryBinding {
            name: dictionary.name().clone(),
            id: dictionary.id(),
        })
        .ok_or_else(|| {
            MappingFailure::dictionary(format!("text search dictionary {name} does not exist"))
        })
}

/// Bindings and staged catalog result of ALTER TEXT SEARCH CONFIGURATION.
#[derive(Clone, Debug)]
pub struct AlterTextSearchConfiguration {
    operation: MappingOperation,
    tokens: Vec<String>,
    target: Result<TextSearchConfigurationId, MappingFailure>,
    dictionaries: Vec<Result<FullName, MappingFailure>>,
    outcome: Result<TextSearchConfigurationDefinition, MappingFailure>,
}

impl AlterTextSearchConfiguration {
    /// Analyzed operation independent of application success.
    pub const fn operation(&self) -> MappingOperation {
        self.operation
    }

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
    /// Updated definition or the reason the edit was rejected.
    pub const fn outcome(&self) -> &Result<TextSearchConfigurationDefinition, MappingFailure> {
        &self.outcome
    }

    pub(crate) fn analyze(
        syntax: &Mapping,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let operation = MappingOperation::from(syntax.action());
        let target = resolve_target(syntax.target(), context);
        let dictionaries: Vec<_> = syntax
            .dictionaries()
            .map(|parts| resolve_dictionary(parts, context))
            .collect();
        let binding = target
            .as_ref()
            .map(|definition| definition.id())
            .map_err(Clone::clone);
        let outcome = target.and_then(|definition| {
            let names = dictionaries
                .iter()
                .cloned()
                .collect::<Result<Vec<_>, _>>()?;
            let mut mappings = definition.mappings().clone();
            mappings.edit(operation, syntax.tokens(), &names)?;
            Ok(definition.with_mappings(mappings))
        });
        if let Err(failure) = &outcome {
            context.report_analysis_problem(AnalysisProblem::InvalidTextSearchConfiguration(
                failure.message(),
                context.get_span().map(Into::into),
            ))?;
        }
        Ok(Self {
            operation,
            tokens: syntax.tokens().to_vec(),
            target: binding,
            dictionaries: dictionaries
                .into_iter()
                .map(|binding| binding.map(|dictionary| dictionary.name))
                .collect(),
            outcome,
        })
    }

    fn apply<C: ParseContext>(&self, context: C) -> C {
        match self.outcome() {
            Ok(definition) => context.update_text_search_configuration(definition),
            Err(_) => context,
        }
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Mapping,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        context = statement.apply(context);
        Ok(AstAndContextPair::new(
            SemAst::AlterTextSearchConfiguration(Box::new(statement)),
            context,
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ast::{Dialect, StatementNode},
        context::{ParseContext, dependency::DependencyIdentity},
        names::FullName,
        parse_statements,
        sem::{AlterTextSearchConfiguration, MappingFailure, MappingOperation, SemAst},
        test_helpers::{
            apply, create_cache_context, mapping_context, schema_creation_child as child,
            with_mapping_dictionaries,
        },
    };

    #[test]
    fn suppressed_failure_preserves_mappings_and_dictionary_edges() -> testresult::TestResult {
        let context = with_mapping_dictionaries(mapping_context())?;
        let mut context = apply(
            context,
            "
            CREATE TEXT SEARCH PARSER public.opaque (START = a, GETTOKEN = b, END = c, LEXTYPES = d);
             CREATE TEXT SEARCH CONFIGURATION public.src (PARSER = opaque);
            ALTER TEXT SEARCH CONFIGURATION src ADD MAPPING FOR word WITH d;",
        )?;
        assert!(context.problems().is_empty());
        let src = FullName::with_schema("public", "src");
        let d = FullName::with_schema("public", "d");
        let dictionary = DependencyIdentity::TextSearchDictionary(
            context
                .as_catalog()
                .text_search_dictionary(&d)
                .unwrap()
                .id(),
        );
        let edges = context.as_catalog().direct_dependents(&dictionary);
        assert_eq!(edges.len(), 1);
        let syntax = parse_statements(
            "ALTER TEXT SEARCH CONFIGURATION src DROP MAPPING FOR word, missing",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let StatementNode::AlterTextSearchConfiguration(mapping) = syntax.node() else {
            panic!("expected mapping")
        };
        context.begin_parameter_type_analysis();
        let edit = AlterTextSearchConfiguration::analyze(mapping, &mut context)?;
        let suppressed = context.analysis_state_mut().take_problems();
        assert_eq!(suppressed.len(), 1);
        assert_eq!(suppressed[0].code(), "invalid_text_search_configuration");
        context.finish_analysis(Ok(()))?;
        assert!(matches!(edit.operation(), MappingOperation::Drop(false)));
        assert!(
            matches!(edit.outcome(), Err(MappingFailure::NotMapped(token)) if token == "missing")
        );
        let context = edit.apply(context);
        assert!(context.problems().is_empty());
        assert_eq!(context.as_catalog().direct_dependents(&dictionary), edges);
        let state = context
            .as_catalog()
            .text_search_configuration(&src)
            .unwrap()
            .mappings();
        assert_eq!(
            state.lookup("word").cloned().collect::<Vec<_>>(),
            [d].as_slice()
        );
        assert!(state.lookup("missing").next().is_none());
        let syntax = parse_statements(
            "ALTER TEXT SEARCH CONFIGURATION src DROP MAPPING IF EXISTS FOR word, missing",
            Dialect::postgres(),
        )
        .next()
        .unwrap()?;
        let result = SemAst::apply_ast_node(syntax.node(), context, &mut create_cache_context())?;
        let SemAst::AlterTextSearchConfiguration(drop) = result.ast() else {
            panic!("expected mapping")
        };
        assert!(matches!(drop.operation(), MappingOperation::Drop(true)));
        assert!(drop.outcome().is_ok());
        assert!(
            result
                .into_context()
                .as_catalog()
                .direct_dependents(&dictionary)
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn builtin_snapshot_retains_edits_and_copy_dependencies() -> testresult::TestResult {
        let mut builtin = mapping_context();
        builtin.enter_builtin_snapshot();
        let builtin = apply(
            with_mapping_dictionaries(builtin)?,
            "CREATE TEXT SEARCH PARSER public.opaque (START = a, GETTOKEN = b, END = c, LEXTYPES = d);
             CREATE TEXT SEARCH CONFIGURATION public.src (PARSER = opaque);
             ALTER TEXT SEARCH CONFIGURATION src ADD MAPPING FOR initial WITH e;",
        )?
        .freeze();
        let context = child(builtin.clone());
        let context = apply(context, "CREATE EXTENSION owner_probe;")?;
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        let src = FullName::with_schema("public", "src");
        let original = builtin.catalog().text_search_configuration(&src).unwrap();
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
        assert!(matches!(edit.operation(), MappingOperation::Add));
        assert_eq!(edit.target(), &Ok(original.id()));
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
        let source = parent.catalog().text_search_configuration(&src).unwrap();
        assert_eq!(
            source
                .mappings()
                .lookup("word")
                .cloned()
                .collect::<Vec<_>>(),
            [e.clone(), e.clone(), e.clone()].as_slice()
        );
        assert_eq!(
            source
                .mappings()
                .lookup("custom")
                .cloned()
                .collect::<Vec<_>>(),
            [d.clone(), e.clone(), d.clone()].as_slice()
        );
        let dictionary = DependencyIdentity::TextSearchDictionary(
            parent.catalog().text_search_dictionary(&d).unwrap().id(),
        );
        assert_eq!(parent.catalog().direct_dependents(&dictionary).len(), 2);
        assert!(original.mappings().lookup("word").next().is_none());
        let context = apply(
            child(parent.clone()),
            "
            ALTER TEXT SEARCH CONFIGURATION src ADD MAPPING FOR fresh, word WITH d;
            ALTER TEXT SEARCH CONFIGURATION src DROP MAPPING FOR custom;
            ALTER TEXT SEARCH CONFIGURATION src ALTER MAPPING REPLACE e WITH d;
            ALTER TEXT SEARCH CONFIGURATION src ALTER MAPPING FOR word, initial WITH e;",
        )?;
        assert_eq!(context.problems().len(), 1, "{:?}", context.problems());
        let edited = context
            .as_catalog()
            .text_search_configuration(&src)
            .unwrap();
        assert_eq!(edited.id(), original.id());
        assert!(edited.mappings().lookup("fresh").next().is_none());
        assert!(edited.mappings().lookup("custom").next().is_none());
        assert_eq!(
            edited
                .mappings()
                .lookup("word")
                .cloned()
                .collect::<Vec<_>>(),
            [e].as_slice()
        );
        assert_eq!(context.as_catalog().direct_dependents(&dictionary).len(), 1);
        let snapshot = FullName::with_schema("public", "snapshot");
        let copied = context
            .as_catalog()
            .text_search_configuration(&snapshot)
            .unwrap();
        assert_eq!(
            copied
                .mappings()
                .lookup("initial")
                .cloned()
                .collect::<Vec<_>>(),
            [FullName::with_schema("public", "e")]
        );
        let context = apply(
            context,
            "ALTER EXTENSION owner_probe ADD TEXT SEARCH DICTIONARY public.d; DROP EXTENSION owner_probe RESTRICT;",
        )?;
        assert!(
            context
                .as_catalog()
                .text_search_configuration(&snapshot)
                .is_some()
        );
        assert_eq!(context.problems().len(), 2);
        let context = apply(context, "DROP EXTENSION owner_probe CASCADE;")?;
        assert!(
            context
                .as_catalog()
                .text_search_configuration(&snapshot)
                .is_none()
        );
        assert!(
            context
                .as_catalog()
                .text_search_configuration(&src)
                .is_some()
        );
        assert_eq!(parent.catalog().direct_dependents(&dictionary).len(), 2);
        Ok(())
    }
}
