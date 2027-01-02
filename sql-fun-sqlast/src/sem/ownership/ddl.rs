//! Analysis owned by the semantic definitions in this module.

use crate::{
    ast::{
        Name as AstName, ObjectArgument as AstObjectArgument, ObjectKind,
        ObjectTarget as AstObjectTarget, Role as AstRole, TypeName as AstTypeName,
    },
    catalog_objects::Function,
    context::ParseContext,
    names::{FullName, OperatorName, SchemaName},
    sem::{
        AnalysisError, AnalysisProblem, OperatorKind, OwnerSpecification, OwnershipIdentity,
        OwnershipLookup, TypeReference,
        problem::CreationProblem,
        search_path::{expand_operator_search_path, search_schemas},
    },
};

impl OwnershipIdentity {
    pub(crate) fn argument_type_from_ast(
        ast: &AstTypeName,
        context: &impl ParseContext,
    ) -> Result<Option<TypeReference>, AnalysisError> {
        let requested = FullName::from_ast_name(ast.name())?;
        Ok(context
            .resolve_signature_type(&requested, !ast.array_bounds().is_empty(), false)
            .map(|reference| reference.bind_signature(context))
            .filter(|reference| !reference.binding_failed()))
    }
}

impl OwnerSpecification {
    pub(crate) fn from_ast(
        ast: &AstRole,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        match ast.kind() {
            1 => Self::from_ast_named_role(ast, context),
            2 => Ok(Self::current_role()),
            3 => Ok(Self::current_user()),
            4 => Ok(Self::session_user()),
            _ => AnalysisError::raise_unexpected_input("invalid ALTER OWNER role specification"),
        }
    }
}

#[cfg(test)]
mod test_session_owners_remain_symbolic {
    use crate::{
        sem::OwnerSpecification,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[rstest::rstest]
    #[case::current_role("CURRENT_ROLE", OwnerSpecification::current_role())]
    #[case::current_user("CURRENT_USER", OwnerSpecification::current_user())]
    #[case::session_user("SESSION_USER", OwnerSpecification::session_user())]
    fn session_owners_remain_symbolic(
        #[case] sql: &str,
        #[case] expected: OwnerSpecification,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(ownership_context(), "CREATE SCHEMA app")?.into_context();
        let result = apply_ownership_sql(context, &format!("ALTER SCHEMA app OWNER TO {sql}"))?;
        let owner = result.ast().ownership_change().unwrap().owner();
        assert_eq!(owner, &expected);
        assert!(owner.resolved_role().is_none());
        assert!(owner.name().is_none());
        assert_eq!(
            result
                .context()
                .as_catalog()
                .schema_definition("app")
                .unwrap()
                .owner(),
            Some(&expected)
        );
        Ok(())
    }
}

impl OwnerSpecification {
    fn from_ast_named_role(
        ast: &AstRole,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        if context.role_by_name(ast.name()).is_some() {
            Ok(Self::resolved_named(ast.name()))
        } else {
            context
                .report_analysis_problem(AnalysisProblem::ownership_role_not_found(ast.name()))?;
            Ok(Self::named(ast.name()))
        }
    }
}

#[cfg(test)]
mod test_failure_to_accept_a_diagnostic_aborts_before_any_owner_update {
    use crate::{
        ast::ObjectKind,
        context::OwnershipInfoWrite,
        names::FullName,
        sem::{OwnedObjectDefinition, OwnerSpecification, OwnershipIdentity, SemAst},
        test_helpers::{TestParseContext, create_cache_context, ownership_statement},
    };

    #[test]
    fn failure_to_accept_a_diagnostic_aborts_before_any_owner_update() -> testresult::TestResult {
        let mut context = TestParseContext::default();
        let identity =
            OwnershipIdentity::named(ObjectKind::from(37), &FullName::from_local_name("app"));
        context.insert_owned_object(&OwnedObjectDefinition::new(
            &identity,
            Some(&OwnerSpecification::session_user()),
        ));
        context.reject_diagnostics_after(0);
        let result = SemAst::from_ast_node(
            &ownership_statement("ALTER SCHEMA app OWNER TO missing")?,
            &mut context,
            &mut create_cache_context(),
        );
        assert!(result.is_err());
        assert_eq!(
            context.as_catalog().ownership_definitions(
                ObjectKind::from(37),
                identity.legacy_name().expect("name-based identity")
            )[0]
            .owner(),
            Some(&OwnerSpecification::session_user())
        );
        Ok(())
    }
}

impl OwnershipIdentity {
    pub(crate) fn resolve(&self, context: &impl ParseContext) -> OwnershipLookup {
        if !Self::valid_owner_kind(self.kind()) {
            return OwnershipLookup::invalid_kind(self);
        }
        let names = self.qualified_candidate_names(context);
        if self.needs_visible_routine_resolution() {
            return self.resolve_visible_routines(context, &names);
        }
        for name in names {
            if let Some(outcome) = self.with_name(&name).resolve_qualified_target(context) {
                return outcome;
            }
        }
        OwnershipLookup::not_found(self)
    }
}

#[cfg(test)]
mod test_signatures_resolve_through_search_path_and_preserve_quoted_names {
    use crate::{
        names::FullName,
        sem::Role,
        test_helpers::{
            apply_ownership_sql, ownership_context, set_search_path as configure_search_path,
        },
    };

    #[test]
    fn signatures_resolve_through_search_path_and_preserve_quoted_names() -> testresult::TestResult
    {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION first.f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let mut context = apply_ownership_sql(
            context,
            "CREATE FUNCTION second.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        configure_search_path(&mut context, &["first", "second"]);
        let result = apply_ownership_sql(context, "ALTER FUNCTION f(integer) OWNER TO alice")?;
        assert_eq!(
            result
                .ast()
                .ownership_change()
                .unwrap()
                .target()
                .identity()
                .unwrap()
                .legacy_name()
                .expect("name-based identity"),
            &FullName::with_schema("second", "f")
        );
        let context =
            apply_ownership_sql(result.into_context(), "CREATE SCHEMA \"a.b\"")?.into_context();
        let result =
            apply_ownership_sql(context, "ALTER SCHEMA \"a.b\" OWNER TO \"Quoted Owner\"")?;
        assert_eq!(
            result
                .ast()
                .ownership_change()
                .unwrap()
                .target()
                .identity()
                .unwrap()
                .legacy_name()
                .expect("name-based identity"),
            &FullName::from_local_name("a.b")
        );
        assert_eq!(
            result
                .context()
                .as_catalog()
                .schema_definition("a.b")
                .unwrap()
                .owner()
                .unwrap()
                .resolved_role()
                .map(Role::name),
            Some("Quoted Owner")
        );
        Ok(())
    }
}

impl OwnershipIdentity {
    fn qualified_candidate_names(&self, context: &impl ParseContext) -> Vec<FullName> {
        let Some(name) = self.name(context) else {
            return Vec::new();
        };
        if !Self::owner_schema_scoped(self.kind()) || name.schema().is_some() {
            return vec![name];
        }
        let mut names = Vec::new();
        let catalog = SchemaName::from("pg_catalog");
        // PostgreSQL implicitly searches pg_catalog unless it was explicitly placed.
        if !context.get_search_path().contains(&catalog) {
            names.push(name.replace_schema(&catalog));
        }
        for schema in context.get_search_path() {
            names.push(name.replace_schema(schema));
        }
        names
    }

    fn needs_visible_routine_resolution(&self) -> bool {
        self.arguments().is_none()
            && matches!(
                self.kind(),
                ObjectKind::FUNCTION | ObjectKind::PROCEDURE | ObjectKind::ROUTINE
            )
    }

    fn resolve_qualified_target(&self, context: &impl ParseContext) -> Option<OwnershipLookup> {
        if self.has_incompatible_type_kind(context) {
            return Some(OwnershipLookup::invalid_kind(self));
        }
        let mut identities = self.matching_catalog_identities(context);
        if identities.len() > 1 {
            Some(OwnershipLookup::ambiguous(&identities))
        } else if let Some(identity) = identities.pop() {
            Some(OwnershipLookup::resolved(&identity))
        } else if self.has_incompatible_routine_kind(context) {
            Some(OwnershipLookup::invalid_kind(self))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod test_alter_type_and_alter_domain_refer_to_the_same_domain_identity {
    use crate::{
        ast::ObjectKind,
        sem::Role,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn alter_type_and_alter_domain_refer_to_the_same_domain_identity() -> testresult::TestResult {
        let context =
            apply_ownership_sql(ownership_context(), "CREATE DOMAIN public.d AS integer")?
                .into_context();
        let result = apply_ownership_sql(context, "ALTER TYPE public.d OWNER TO alice")?;
        let identity = result
            .ast()
            .ownership_change()
            .unwrap()
            .target()
            .identity()
            .unwrap()
            .clone();
        assert_eq!(identity.kind(), ObjectKind::from(13));
        let result =
            apply_ownership_sql(result.into_context(), "ALTER DOMAIN public.d OWNER TO bob")?;
        assert_eq!(
            result.ast().ownership_change().unwrap().target().identity(),
            Some(&identity)
        );
        assert_eq!(
            result
                .context()
                .as_catalog()
                .get_type_impl(identity.legacy_name().expect("name-based identity"))
                .unwrap()
                .owner()
                .unwrap()
                .resolved_role()
                .map(Role::name),
            Some("bob")
        );
        Ok(())
    }
}

impl OwnershipIdentity {
    fn has_incompatible_type_kind(&self, context: &impl ParseContext) -> bool {
        if !matches!(self.kind(), ObjectKind::TYPE | ObjectKind::DOMAIN) {
            return false;
        }
        let Some(definition) = context.get_type_impl(self.legacy_name().expect("type identity"))
        else {
            return false;
        };
        match self.kind() {
            ObjectKind::TYPE => {
                definition.is_relation_type() || definition.is_array() == Some(true)
            }
            ObjectKind::DOMAIN => !definition.is_domain(),
            _ => false,
        }
    }

    fn matching_catalog_identities(&self, context: &impl ParseContext) -> Vec<Self> {
        let Some(name) = self.name(context) else {
            return Vec::new();
        };
        context
            .ownership_definitions(self.kind(), &name)
            .into_iter()
            .filter(|definition| self.matches(definition.identity(), context))
            .map(|definition| definition.identity().clone())
            .collect()
    }

    fn has_incompatible_routine_kind(&self, context: &impl ParseContext) -> bool {
        if !matches!(self.kind(), ObjectKind::FUNCTION | ObjectKind::PROCEDURE) {
            return false;
        }
        let requested = if let Some(arguments) = self.arguments() {
            Self::with_arguments(ObjectKind::ROUTINE, self.routine_name(), arguments)
        } else {
            Self::named(ObjectKind::ROUTINE, self.routine_name())
        };
        !requested.matching_catalog_identities(context).is_empty()
    }

    fn resolve_visible_routines(
        &self,
        context: &impl ParseContext,
        names: &[FullName],
    ) -> OwnershipLookup {
        let mut visible = Vec::new();
        for name in names {
            for definition in context.ownership_definitions(ObjectKind::ROUTINE, name) {
                let identity = definition.identity();
                if !Self::contains_signature(&visible, identity, context) {
                    visible.push(identity.clone());
                }
            }
        }
        let found_other_kind = !visible.is_empty();
        let mut matching: Vec<_> = visible
            .into_iter()
            .filter(|identity| Self::accepts_owner_kind(self.kind(), identity.kind()))
            .collect();
        if matching.len() > 1 {
            OwnershipLookup::ambiguous(&matching)
        } else if let Some(identity) = matching.pop() {
            OwnershipLookup::resolved(&identity)
        } else if found_other_kind {
            OwnershipLookup::invalid_kind(self)
        } else {
            OwnershipLookup::not_found(self)
        }
    }
}

#[cfg(test)]
mod test_omitted_routine_signatures_consider_all_visible_search_path_candidates {
    use crate::{
        ast::ObjectKind,
        names::FullName,
        test_helpers::{
            apply_ownership_sql, ownership_context, set_search_path as configure_search_path,
        },
    };

    #[rstest::rstest]
    #[case::distinct_signatures("text", "ownership_target_ambiguous")]
    #[case::shadowed_signature("integer", "resolved")]
    fn omitted_routine_signatures_consider_all_visible_search_path_candidates(
        #[case] second_type: &str,
        #[case] expected: &str,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION first.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let mut context = apply_ownership_sql(context,
            &format!("CREATE FUNCTION second.f({second_type}) RETURNS {second_type} LANGUAGE sql AS 'SELECT $1'"))?
            .into_context();
        configure_search_path(&mut context, &["first", "second"]);
        let result = apply_ownership_sql(context, "ALTER FUNCTION f OWNER TO alice")?;
        let change = result.ast().ownership_change().unwrap();
        assert_eq!(change.target().code(), expected);
        let second = result
            .context()
            .as_catalog()
            .ownership_definitions(ObjectKind::from(20), &FullName::with_schema("second", "f"));
        assert!(second[0].owner().is_none());
        Ok(())
    }
}

impl OwnershipIdentity {
    pub(crate) fn routine_schema_problem(
        schema: &SchemaName,
        context: &impl ParseContext,
    ) -> Option<AnalysisProblem> {
        let schema = schema.as_str();
        if context.schema_definition(schema).is_some() {
            return None;
        }
        let missing = Self::named(ObjectKind::SCHEMA, &FullName::from_local_name(schema));
        Some(AnalysisProblem::ownership_target(
            OwnershipLookup::not_found(&missing).diagnostic(context),
        ))
    }

    pub(crate) fn routine_destination_problem(
        &self,
        destination: &FullName,
        context: &impl ParseContext,
    ) -> Option<AnalysisProblem> {
        let moved = self.with_name(destination);
        if !moved.conflicts_with_routine(context) {
            return None;
        }
        let span = context
            .get_source_path_with_span()
            .map(|s| *s.span())
            .unwrap_or_default();
        Some(AnalysisProblem::creation(CreationProblem::routine(
            destination,
            moved.diagnostic(context),
            &span,
        )))
    }

    fn conflicts_with_routine(&self, context: &impl ParseContext) -> bool {
        context
            .routine_definitions(self.routine_name())
            .into_iter()
            .any(|definition| {
                let existing = definition.ownership_identity(self.routine_name());
                existing.same_signature(self, context)
            })
    }

    fn same_signature(&self, other: &Self, context: &impl ParseContext) -> bool {
        self.arguments()
            .zip(other.arguments())
            .is_some_and(|(left, right)| context.same_catalog_signature(left, right))
    }

    fn contains_signature(
        identities: &[Self],
        candidate: &Self,
        context: &impl ParseContext,
    ) -> bool {
        for identity in identities {
            if identity.same_signature(candidate, context) {
                return true;
            }
        }
        false
    }
}

#[derive(Default)]
struct VisibleRoutines {
    candidates: Vec<OwnershipIdentity>,
}

impl VisibleRoutines {
    fn into_candidates(self) -> Vec<OwnershipIdentity> {
        self.candidates
    }

    fn candidate(name: &FullName, definition: &Function) -> OwnershipIdentity {
        let candidate = definition.ownership_identity(name);
        if definition.catalog_aggregate() {
            OwnershipIdentity::with_arguments(
                ObjectKind::AGGREGATE,
                name,
                candidate
                    .arguments()
                    .expect("routine identity has arguments"),
            )
        } else {
            candidate
        }
    }

    fn collect_named(
        &mut self,
        name: &FullName,
        identity: &OwnershipIdentity,
        context: &impl ParseContext,
        include_outputs: bool,
    ) {
        for definition in context.routine_definitions(name) {
            let candidate = Self::candidate(name, &definition);
            if identity.arguments().is_none_or(|args| {
                candidate
                    .arguments()
                    .is_some_and(|candidate| context.same_catalog_signature(candidate, args))
                    || (include_outputs
                        && definition.matches_all_procedure_arguments(args, context))
            }) && !OwnershipIdentity::contains_signature(&self.candidates, &candidate, context)
            {
                self.candidates.push(candidate);
            }
        }
    }

    fn find(
        identity: &OwnershipIdentity,
        context: &impl ParseContext,
        include_outputs: bool,
    ) -> Self {
        let names = if identity.routine_name().schema().is_some() {
            vec![identity.routine_name().clone()]
        } else {
            search_schemas(context, false)
                .iter()
                .map(|schema| identity.routine_name().replace_schema(schema))
                .collect()
        };
        let mut visible = Self::default();
        for name in names {
            visible.collect_named(&name, identity, context, include_outputs);
        }
        visible
    }
}

pub(crate) struct RequestedIdentity {
    identity: OwnershipIdentity,
    missing_types: Vec<FullName>,
}

impl RequestedIdentity {
    pub(crate) fn new(identity: &OwnershipIdentity, missing_types: &[FullName]) -> Self {
        Self {
            identity: identity.clone(),
            missing_types: missing_types.to_vec(),
        }
    }

    pub(crate) fn resolve(&self, context: &impl ParseContext) -> OwnershipLookup {
        if self.missing_types.is_empty() {
            self.identity.resolve(context)
        } else {
            OwnershipLookup::argument_type_not_found(&self.identity, &self.missing_types)
        }
    }

    pub(crate) fn resolve_extension_operator(
        &self,
        context: &impl ParseContext,
    ) -> OwnershipLookup {
        let identity = &self.identity;
        if !self.missing_types.is_empty() {
            return OwnershipLookup::argument_type_not_found(identity, &self.missing_types);
        }
        let Some([left, right]) = identity.arguments() else {
            return OwnershipLookup::invalid_kind(identity);
        };
        let operator =
            OperatorName::from_full_name(identity.legacy_name().expect("name-based identity"));
        let resolved = expand_operator_search_path(context, &operator, |key| {
            let definition = context.get_operator_op(
                key,
                OperatorKind::from_operands(left.is_some(), right.is_some())?,
            )?;
            if definition.has_operands(left.as_ref(), right.as_ref()) {
                key.full_name()
            } else {
                None
            }
        });
        resolved.map_or_else(
            || OwnershipLookup::not_found(identity),
            |name| OwnershipLookup::resolved(&identity.with_name(&name)),
        )
    }

    pub(crate) fn resolve_routine(&self, context: &impl ParseContext) -> OwnershipLookup {
        self.resolve_routine_signature(context, false)
    }

    pub(crate) fn resolve_procedure(
        &self,
        target: &AstObjectTarget,
        context: &impl ParseContext,
    ) -> OwnershipLookup {
        // Without mode markers PostgreSQL also considers the full parameter list,
        // including OUT parameters. Both interpretations must identify one routine.
        self.resolve_routine_signature(context, target.has_modeless_signature())
    }

    fn resolve_routine_signature(
        &self,
        context: &impl ParseContext,
        include_outputs: bool,
    ) -> OwnershipLookup {
        let identity = &self.identity;
        if !self.missing_types.is_empty() {
            return OwnershipLookup::argument_type_not_found(identity, &self.missing_types);
        }
        let mut visible =
            VisibleRoutines::find(identity, context, include_outputs).into_candidates();
        let accepts_kind = |candidate: &OwnershipIdentity| match identity.kind() {
            ObjectKind::FUNCTION => matches!(
                candidate.kind(),
                ObjectKind::FUNCTION | ObjectKind::AGGREGATE
            ),
            ObjectKind::ROUTINE => true,
            kind => kind == candidate.kind(),
        };
        if identity.arguments().is_none() {
            visible.retain(accepts_kind);
        }
        if visible.len() > 1 {
            return OwnershipLookup::ambiguous(&visible);
        }
        let Some(candidate) = visible.pop() else {
            return OwnershipLookup::not_found(identity);
        };
        if accepts_kind(&candidate) {
            OwnershipLookup::resolved(&candidate)
        } else {
            OwnershipLookup::invalid_kind(identity)
        }
    }

    pub(crate) fn from_ast_object_target(
        ast: &AstObjectTarget,
        kind: ObjectKind,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let (name, access_method) = if matches!(
            kind,
            ObjectKind::OPERATOR_CLASS | ObjectKind::OPERATOR_FAMILY
        ) {
            let Some((method, name)) = ast.name().split_first() else {
                return AnalysisError::raise_unexpected_input("operator class/family identity");
            };
            (
                FullName::from_ast_name(&AstName::from_parts(name))?,
                Some(method.as_str()),
            )
        } else if let Some(type_name) = &ast.type_name() {
            (FullName::from_ast_name(type_name.name())?, None)
        } else {
            (
                FullName::from_ast_name(&AstName::from_parts(ast.name()))?,
                None,
            )
        };
        if let Some(method) = access_method {
            let identity = OwnershipIdentity::with_access_method(kind, &name, method);
            return Ok(Self::new(&identity, &[]));
        }
        if let Some(arguments) = &ast.argument_types() {
            return Self::from_ast_arguments(kind, &name, arguments, context);
        }
        Ok(Self::new(&OwnershipIdentity::named(kind, &name), &[]))
    }

    fn from_ast_arguments(
        kind: ObjectKind,
        name: &FullName,
        arguments: &[AstObjectArgument],
        context: &impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut missing = Vec::new();
        let mut types = Vec::new();
        for argument in arguments {
            if argument.is_output_only() {
                continue;
            }
            if let Some(ty) = &argument.type_name() {
                let reference = OwnershipIdentity::argument_type_from_ast(ty, context)?;
                if reference.is_none() {
                    missing.push(FullName::from_ast_name(ty.name())?);
                }
                types.push(reference);
            } else {
                types.push(None);
            }
        }
        let identity = OwnershipIdentity::with_arguments(kind, name, &types);
        Ok(Self::new(&identity, &missing))
    }
}
