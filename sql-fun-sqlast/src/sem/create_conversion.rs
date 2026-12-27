//! Analyze PostgreSQL encoding conversion declarations before publishing them.

use ::sql_fun_core::analysis_problem::{ConversionProblem, DuplicateDefaultConversion};

use crate::{
    AstAndContextPair,
    ast::CreateConversion as Syntax,
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, DefaultConversionKey, EncodingPair, SemAst,
        search_path::{postgres_creation_schema, postgres_local_name},
    },
};

/// Stable identity of a single encoding conversion creation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConversionId(u64);

impl ConversionId {
    fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("conversion identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Catalog definition of a PostgreSQL encoding conversion.
#[derive(Clone, Debug)]
pub struct ConversionDefinition {
    id: ConversionId,
    name: FullName,
    encodings: EncodingPair,
    callback: Vec<String>,
    default: bool,
}

impl ConversionDefinition {
    pub(crate) const fn id(&self) -> ConversionId {
        self.id
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.name = name;
    }

    /// Qualified conversion name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Canonical source and destination encoding names, in that order.
    pub const fn encodings(&self) -> EncodingPair {
        self.encodings
    }

    /// Callback identifier components as written, without routine resolution.
    pub fn callback(&self) -> &[String] {
        &self.callback
    }

    pub(crate) fn default_key(&self) -> Option<DefaultConversionKey> {
        if self.is_default() {
            Some(DefaultConversionKey::new(
                self.name.schema().expect("qualified conversion"),
                self.encodings,
            ))
        } else {
            None
        }
    }

    /// Whether the conversion occupies its schema's default slot.
    pub const fn is_default(&self) -> bool {
        self.default
    }
}

/// Catalog validation failure for a PostgreSQL conversion declaration.
#[derive(Clone, Debug)]
pub enum ConversionFailure {
    /// The written conversion name cannot identify a local object.
    InvalidName(String),
    /// The target namespace is unavailable.
    MissingSchema(FullName),
    /// PostgreSQL does not recognize the source encoding.
    UnknownSourceEncoding(String),
    /// PostgreSQL does not recognize the destination encoding.
    UnknownDestinationEncoding(String),
    /// `SQL_ASCII` cannot be either endpoint of a conversion.
    SqlAscii,
    /// The conversion name is occupied.
    DuplicateName(FullName),
    /// A default already exists for the ordered encoding pair in this schema.
    DuplicateDefault(DefaultConversionKey),
}

impl From<&ConversionFailure> for ConversionProblem {
    fn from(failure: &ConversionFailure) -> Self {
        match failure {
            ConversionFailure::InvalidName(value) => Self::InvalidName(value.clone()),
            ConversionFailure::MissingSchema(value) => Self::MissingSchema(value.into()),
            ConversionFailure::UnknownSourceEncoding(value) => {
                Self::UnknownSourceEncoding(value.clone())
            }
            ConversionFailure::UnknownDestinationEncoding(value) => {
                Self::UnknownDestinationEncoding(value.clone())
            }
            ConversionFailure::DuplicateName(value) => Self::DuplicateName(value.into()),
            ConversionFailure::SqlAscii => Self::SqlAscii,
            ConversionFailure::DuplicateDefault(key) => {
                Self::DuplicateDefault(DuplicateDefaultConversion::new(
                    key.schema().as_str(),
                    key.encodings().source().name(),
                    key.encodings().destination().name(),
                ))
            }
        }
    }
}

impl std::fmt::Display for ConversionFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        ConversionProblem::from(self).fmt(formatter)
    }
}

impl std::error::Error for ConversionFailure {}

/// Analyzed conversion declaration, including its applicability.
#[derive(Clone, Debug)]
pub struct CreateConversion {
    applicability: Result<ConversionDefinition, ConversionFailure>,
}

impl CreateConversion {
    /// Definition to publish or the reason the declaration cannot be applied.
    pub const fn applicability(&self) -> &Result<ConversionDefinition, ConversionFailure> {
        &self.applicability
    }

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let applicability = resolve_target(syntax, context)
            .and_then(|name| conversion_encodings(syntax, context).map(|pair| (name, pair)))
            .and_then(|(name, encodings)| {
                check_duplicate(&name, encodings, syntax.is_default(), context)?;
                Ok(ConversionDefinition {
                    id: ConversionId::allocate(),
                    name,
                    encodings,
                    callback: syntax.function().parts().to_vec(),
                    default: syntax.is_default(),
                })
            });
        if let Err(failure) = &applicability {
            context.report_analysis_problem(AnalysisProblem::InvalidConversionDeclaration(
                ConversionProblem::from(failure),
                None,
            ))?;
        }
        Ok(Self { applicability })
    }

    pub(crate) fn analyze_and_apply<C: ParseContext>(
        syntax: &Syntax,
        mut context: C,
    ) -> Result<AstAndContextPair<C>, AnalysisError> {
        let statement = Self::analyze(syntax, &mut context)?;
        if let Ok(definition) = statement.applicability() {
            context = context.register_conversion(definition);
        }
        Ok(AstAndContextPair::new(
            SemAst::CreateConversion(Box::new(statement)),
            context,
        ))
    }
}

fn resolve_target(
    syntax: &Syntax,
    context: &impl ParseContext,
) -> Result<FullName, ConversionFailure> {
    let written = syntax.name().parts();
    let name = postgres_local_name(written, context)
        .map_err(|_| ConversionFailure::InvalidName(written.join(".")))?;
    let schema = postgres_creation_schema(context, name.schema())
        .ok_or_else(|| ConversionFailure::MissingSchema(name.clone()))?;
    Ok(name.replace_schema(&schema))
}

fn conversion_encodings(
    syntax: &Syntax,
    context: &impl ParseContext,
) -> Result<EncodingPair, ConversionFailure> {
    let major = context.postgres_version().map(|version| version.major());
    let (source, destination) = syntax.encodings();
    EncodingPair::parse(source, destination, major)
}

fn check_duplicate(
    name: &FullName,
    encodings: EncodingPair,
    default: bool,
    context: &impl ParseContext,
) -> Result<(), ConversionFailure> {
    if context.conversion(name).is_some() {
        return Err(ConversionFailure::DuplicateName(name.clone()));
    }
    if default && let Some(schema) = name.schema() {
        let key = DefaultConversionKey::new(schema, encodings);
        if context.default_conversion(&key).is_some() {
            return Err(ConversionFailure::DuplicateDefault(key));
        }
    }
    Ok(())
}
