//! Construct named type references directly, without a statement or expression AST.
use crate::ast::Dialect;
use crate::context::ParseContext;
use crate::sem::{AnalysisError, TypeReference, parse_client_type};

pub(super) fn resolve_parameter_hint(
    slot: usize,
    hint: &str,
    context: &impl ParseContext,
) -> Result<Option<TypeReference>, AnalysisError> {
    let reference = parse_client_type(hint, context).map_err(|error| {
        AnalysisError::unexpected_input_error(&format!(
            "parameter ${} type hint '{hint}': {error}",
            slot + 1,
        ))
    })?;
    let Some(canonical) = context.canonicalize_type_ref(&reference) else {
        return Err(AnalysisError::unexpected_input_error(&format!(
            "parameter ${} type hint '{hint}': SQL type {reference} not found",
            slot + 1,
        )));
    };
    // PostgreSQL treats an explicitly declared unknown parameter as unspecified.
    if context.dialect() == Dialect::postgres()
        && canonical == TypeReference::from_master_type_name("unknown")
    {
        Ok(None)
    } else {
        Ok(Some(canonical))
    }
}

#[cfg(test)]
mod test_resolve_parameter_hint {
    use crate::{
        ast::Dialect, context::type_hint::resolve::resolve_parameter_hint, names::FullName,
        sem::TypeReference, test_helpers::TestParseContext,
    };

    #[test]
    fn resolves_only_the_complete_postgres_type_name() {
        let mut context = TestParseContext::default().with_dialect(Dialect::postgres());
        let prefix = "a".repeat(63);
        let first = format!("{prefix}x");
        let second = format!("{prefix}y");
        let prefix_type = TypeReference::from_full_name(FullName::with_schema("public", &prefix));
        let first_type = TypeReference::from_full_name(FullName::with_schema("public", &first));
        let second_type = TypeReference::from_full_name(FullName::with_schema("public", &second));
        context.setup_type(prefix_type);
        context.setup_type(first_type.clone());
        let first_hint = format!(r#"public."{first}""#);
        let second_hint = format!(r#"public."{second}""#);

        assert_eq!(
            resolve_parameter_hint(0, &first_hint, &context).unwrap(),
            Some(first_type)
        );
        let error = resolve_parameter_hint(1, &second_hint, &context).unwrap_err();
        assert!(error.to_string().contains("not found"));

        context.setup_type(second_type.clone());
        assert_eq!(
            resolve_parameter_hint(1, &second_hint, &context).unwrap(),
            Some(second_type)
        );
    }
}
