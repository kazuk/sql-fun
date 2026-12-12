use crate::sem::cast_resolution::CastResolution;
#[cfg(test)]
use crate::sem::{AnalysisError, traversal::SemanticVisitor};
use crate::{
    ast::{Dialect, ObjectKind},
    names::FullName,
    parse_statements,
    sem::{
        CastContext, CastDefinition, OwnershipIdentity, PgBuiltInType, SemAst, TypeReference,
        cast::CastFunction,
    },
    test_helpers::{
        create_cache_context,
        scalar_catalog::{items_catalog, schema_from_base},
    },
};
use std::path::Path;

pub(crate) fn cast_catalog(
    context: &str,
    preferred: Option<bool>,
) -> Result<::tempfile::NamedTempFile, Box<dyn std::error::Error>> {
    let mut record = ::serde_json::json!({"func": "0", "method": "b", "context": context});
    if let Some(preferred) = preferred {
        record["is_prefferd"] = ::serde_json::json!(preferred);
    }
    let file = ::tempfile::NamedTempFile::new()?;
    ::serde_json::to_writer(
        file.as_file(),
        &::serde_json::json!({"source": {"target": record}}),
    )?;
    Ok(file)
}

pub(crate) fn analyze_with_nullable_assignment(sql: &str) -> SemAst {
    let dialect = Dialect::postgres();
    let base = items_catalog(dialect, Some(true));
    let mut context = schema_from_base(base, Path::new("assignment.sql"));
    let source = PgBuiltInType::int4();
    let target = PgBuiltInType::text();
    context.set_test_cast(
        &source,
        &target,
        function_cast(&source, CastContext::assignment()),
    );
    assert!(context.get_implicit_cast(&source, &target).is_none());
    let statement = parse_statements(sql, dialect).next().unwrap().unwrap();
    let mut cache = create_cache_context();
    let result =
        SemAst::from_ast_node(&statement.into_test_node(), &mut context, &mut cache).unwrap();
    assert!(context.problems().is_empty(), "{:?}", context.problems());
    result
}

/// A schema function with no established non-NULL return guarantee.
pub(crate) fn function_cast(source: &TypeReference, context: CastContext) -> CastDefinition {
    let identity = OwnershipIdentity::with_arguments(
        ObjectKind::FUNCTION,
        &FullName::with_schema("public", "cast_value"),
        &[Some(source.clone())],
    );
    CastDefinition::function(context, CastFunction::Schema(identity.into()))
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct RoutineReferences(Vec<OwnershipIdentity>);

#[cfg(test)]
impl RoutineReferences {
    pub(crate) fn routines(&self) -> &[OwnershipIdentity] {
        &self.0
    }
}

#[cfg(test)]
impl SemanticVisitor for RoutineReferences {
    fn schema_routine(&mut self, identity: &OwnershipIdentity) -> Result<(), AnalysisError> {
        self.0.push(identity.clone());
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn assert_same_cast_structure<T>(left: &T, right: &T) -> testresult::TestResult
where
    T: std::fmt::Debug + Eq + std::hash::Hash + serde::Serialize,
{
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

    assert_eq!(left, right);
    let hasher = BuildHasherDefault::<DefaultHasher>::default();
    assert_eq!(hasher.hash_one(left), hasher.hash_one(right));
    assert_eq!(
        ::serde_json::to_value(left)?,
        ::serde_json::to_value(right)?
    );
    Ok(())
}
