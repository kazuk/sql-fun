//! Analyze PostgreSQL encoding conversion declarations before publishing them.

use ::sql_fun_core::analysis_problem::{ConversionProblem, DuplicateDefaultConversion};

use crate::{
    AstAndContextPair,
    ast::{ObjectKind, conversion::CreateConversion as Syntax},
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, DefaultConversionKey, EncodingPair, OwnershipIdentity,
        SemAst, TypeReference,
        search_path::{postgres_creation_schema, postgres_local_name},
    },
};

/// Catalog definition of a PostgreSQL encoding conversion.
#[derive(Clone, Debug)]
pub struct ConversionDefinition {
    name: FullName,
    encodings: EncodingPair,
    routine: OwnershipIdentity,
    default: bool,
}

impl ConversionDefinition {
    /// Qualified conversion name.
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Canonical source and destination encoding names, in that order.
    pub const fn encodings(&self) -> EncodingPair {
        self.encodings
    }

    /// The exact routine overload that implements the conversion.
    pub const fn routine(&self) -> &OwnershipIdentity {
        &self.routine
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
    /// The written routine name cannot identify a local object.
    InvalidRoutineName(String),
    /// No routine matches the fixed conversion function signature.
    MissingRoutine(FullName),
    /// The routine exists but does not return integer.
    InvalidReturnType(FullName),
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
            ConversionFailure::InvalidRoutineName(value) => Self::InvalidRoutineName(value.clone()),
            ConversionFailure::MissingRoutine(value) => Self::MissingRoutine(value.into()),
            ConversionFailure::InvalidReturnType(value) => Self::InvalidReturnType(value.into()),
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

/// Analyzed conversion declaration, including its bound routine and applicability.
#[derive(Clone, Debug)]
pub struct CreateConversion {
    routine: Option<OwnershipIdentity>,
    applicability: Result<ConversionDefinition, ConversionFailure>,
}

impl CreateConversion {
    /// Exact overload, when resolved, even if the declaration is inapplicable.
    pub const fn routine(&self) -> Option<&OwnershipIdentity> {
        self.routine.as_ref()
    }

    /// Definition to publish or the reason the declaration cannot be applied.
    pub const fn applicability(&self) -> &Result<ConversionDefinition, ConversionFailure> {
        &self.applicability
    }

    pub(crate) fn analyze(
        syntax: &Syntax,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let routine = resolve_routine(syntax, context);
        let identity = match &routine {
            Ok((identity, _)) => Some(identity.clone()),
            Err(_) => None,
        };
        let applicability = resolve_target(syntax, context)
            .and_then(|name| conversion_encodings(syntax, context).map(|pair| (name, pair)))
            .and_then(|(name, encodings)| {
                let (routine, correct_return_type) = routine?;
                if !correct_return_type {
                    return Err(ConversionFailure::InvalidReturnType(routine.name().clone()));
                }
                check_duplicate(&name, encodings, syntax.is_default(), context)?;
                Ok(ConversionDefinition {
                    name,
                    encodings,
                    routine,
                    default: syntax.is_default(),
                })
            });
        if let Err(failure) = &applicability {
            context.report_analysis_problem(AnalysisProblem::InvalidConversionDeclaration(
                ConversionProblem::from(failure),
                None,
            ))?;
        }
        Ok(Self {
            routine: identity,
            applicability,
        })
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

fn resolve_routine(
    syntax: &Syntax,
    context: &impl ParseContext,
) -> Result<(OwnershipIdentity, bool), ConversionFailure> {
    let written = syntax.function().parts();
    let name = postgres_local_name(written, context)
        .map_err(|_| ConversionFailure::InvalidRoutineName(written.join(".")))?;
    let builtin =
        |name| TypeReference::concrete_type_ref(&FullName::with_schema("pg_catalog", name), false);
    let arguments =
        ["int4", "int4", "cstring", "internal", "int4", "bool"].map(|name| Some(builtin(name)));
    let resolved = context
        .find_exact_function(&name, &arguments)
        .ok_or(ConversionFailure::MissingRoutine(name))?;
    let identity = OwnershipIdentity::with_arguments(
        ObjectKind::FUNCTION,
        resolved.name(),
        &resolved.overload().identity_arguments(),
    );
    let correct_return_type = resolved
        .overload()
        .ret_type()
        .as_ref()
        .is_some_and(|ty| ty.same_catalog_type(&builtin("int4"), context));
    Ok((identity, correct_return_type))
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
