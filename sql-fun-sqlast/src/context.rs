//! Catalog contexts, shared interfaces, and services for SQL analysis.

mod access_method_info;
mod base_context;
mod base_parse_context;
mod cast_info;
mod collation_info;
mod conflict_info;
mod conflict_masters;
mod conversion_info;
mod cursor_bindings;
pub mod dependency;
mod diagnostic;
mod event_trigger_info;
mod foreign_data_wrapper_info;
mod foreign_server_info;
mod foreign_table_info;
mod frozen_base_context;
mod function_info;
mod index_info;
mod language_info;
mod large_object_info;
mod object_info;
mod operator_class_info;
mod operator_family_info;
mod operator_info;
mod ownership;
mod ownership_info;
mod rule_info;
mod schema_file_context;
mod schema_info;
mod search_path;
mod sequence_info;
mod source;
mod table_info;
mod tablespace_info;
mod text_search_configuration_info;
mod text_search_dictionary_info;
mod text_search_parser_info;
mod text_search_template_info;
mod transformation_info;
mod trigger_info;
mod type_hint;
mod type_info;
mod user_mapping_info;
mod view_info;

#[cfg(test)]
pub(crate) use self::{rule_info::DependentRule, trigger_info::DependentTrigger};

#[cfg(test)]
pub(crate) use self::schema_file_context::layered_map::ConfigurationCatalog;

#[cfg(test)]
pub(crate) use self::schema_file_context::{DictionaryCatalog, ParserCatalog};

#[cfg(test)]
pub(crate) use self::operator_info::OperatorIdentities;
#[cfg(test)]
pub(crate) use self::schema_file_context::layered_map::{
    EventTriggerCatalog, RuleCatalog, TransformCatalog, TriggerCatalog,
};
#[doc(hidden)]
pub use self::table_info::FrozenPendingSqliteForeignKeys;
pub(crate) use self::{
    schema_file_context::layered_map::{
        fdw::WrapperCatalog, server::ServerCatalog, user_mapping::MappingCatalog,
    },
    search_path::{
        expand_operator_search_path, expand_relation_search_path, expand_type_search_path,
        operator_search_keys, search_schemas,
    },
};

pub use self::{
    access_method_info::{AccessMethodInfoRead, AccessMethodInfoWrite},
    base_context::{BaseContext, PgBuiltInFunctions, PgBuiltinCasts, PgBuiltinOperators},
    base_parse_context::{
        BaseParseContext, CatalogMetadataRead, NamedCatalogKind, OperatorSignatureVisitor,
    },
    cast_info::{CastCatalogLayer, CastDeclarationLayer, CastInfoRead, CastInfoWrite},
    collation_info::{CollationInfoRead, CollationInfoWrite},
    conflict_info::ConflictInfoRead,
    conversion_info::{ConversionInfoRead, ConversionInfoWrite},
    diagnostic::DiagnosticContext,
    event_trigger_info::{EventTriggerInfoRead, EventTriggerInfoWrite},
    foreign_data_wrapper_info::{
        ForeignDataWrapperId, ForeignDataWrapperInfoRead, ForeignDataWrapperInfoWrite,
    },
    foreign_server_info::{
        ForeignServerBinding, ForeignServerId, ForeignServerInfoRead, ForeignServerInfoWrite,
    },
    foreign_table_info::{ForeignTableBinding, ForeignTableInfoRead, ForeignTableInfoWrite},
    frozen_base_context::FrozenBaseContext,
    function_info::{FunctionInfoRead, FunctionInfoWrite, RoutineId},
    index_info::{IndexInfoRead, IndexInfoWrite},
    language_info::{LanguageInfoRead, LanguageInfoWrite},
    large_object_info::LargeObjectInfoRead,
    object_info::{
        ExtensionDefinition, ExtensionId, ExtensionInfoRead, ExtensionInfoWrite, ObjectInfoRead,
        ObjectInfoWrite,
    },
    operator_class_info::{OperatorClassInfoRead, OperatorClassInfoWrite},
    operator_family_info::{
        OperatorFamilyInfoRead, OperatorFamilyInfoWrite, OperatorRegistration, SearchRegistration,
    },
    operator_info::{OperatorInfoRead, OperatorInfoWrite},
    ownership_info::{OwnershipInfoRead, OwnershipInfoWrite, RoleInfoRead, RoleInfoWrite},
    rule_info::{RuleInfoRead, RuleInfoWrite},
    schema_file_context::SchemaFileContext,
    schema_info::{SchemaInfoRead, SchemaInfoWrite, SchemaMember},
    search_path::{SearchPathRead, expand_search_path_inst},
    sequence_info::{SequenceInfoRead, SequenceInfoWrite},
    source::{
        DefaultSourceAccessService, GetSourcePathWithSpan, GetSourcePathWithSpanOpt,
        MutSourcePathWithSpan, SourceAccessService,
    },
    table_info::{
        AlterTableApplication, AlterTableApplicationError, TableInfoRead, TableInfoWrite,
    },
    tablespace_info::{TablespaceInfoRead, TablespaceInfoWrite},
    text_search_configuration_info::{
        TextSearchConfigurationInfoRead, TextSearchConfigurationInfoWrite,
    },
    text_search_dictionary_info::{TextSearchDictionaryInfoRead, TextSearchDictionaryInfoWrite},
    text_search_parser_info::{TextSearchParserInfoRead, TextSearchParserInfoWrite},
    text_search_template_info::{TextSearchTemplateInfoRead, TextSearchTemplateInfoWrite},
    transformation_info::{TransformationInfoRead, TransformationInfoWrite},
    trigger_info::{
        GeneratedTriggerMember, InlineTriggerConstraint, InternalTriggerGenerator,
        InternalTriggerIdentity, InternalTriggerRole, NamedTriggerConstraint, NamedTriggerMember,
        TriggerInfoRead, TriggerInfoWrite, TriggerInventoryMember, TriggerInventoryScope,
    },
    type_hint::{ParameterTypeHintRead, ParameterTypeHintWrite},
    type_info::{TypeId, TypeInfoRead, TypeInfoWrite},
    user_mapping_info::UserMappingInfoRead,
    view_info::{
        ViewDeleteInfoRead, ViewDependents, ViewInfoRead, ViewInfoWrite, ViewInsertInfoRead,
        ViewMergeInfoRead, ViewUpdateInfoRead,
    },
};
pub(crate) use self::{
    conflict_masters::ConflictMasters,
    cursor_bindings::CursorBindings,
    schema_file_context::{
        DependentForeignData, DependentOperator, DependentOperatorClass, DependentOperatorFamily,
        IndexRenameTargetUpdate, OwnedIndex, PendingSqliteForeignKeys, event_trigger_removal,
        layered_map::{
            CollationBinding, EventTriggerBinding, ExtensionBinding, ForeignDataWrapperBinding,
            LanguageBinding, OperatorClassBinding, OperatorFamilyBinding, OperatorRecord,
            RuleBinding, RuleId, TransformBinding, TransformId, TriggerBinding, TriggerId,
            routine_catalog::{RoutineCandidates, RoutineEntry, RoutineKey},
        },
    },
    trigger_info::{bind_trigger_relation, trigger_relation_name},
    type_hint::ParameterTypeHints,
};
#[cfg(test)]
pub(crate) use self::{frozen_base_context::forward_catalog_reads, ownership::OwnershipCatalog};

/// Restricts access to internal catalog binding operations.
#[doc(hidden)]
pub struct CatalogLayerAccess(());

use crate::{
    AstAndContextPair, CacheContext, StringSpan,
    ast::Dialect,
    context::dependency::DependencyIdentity,
    names::{FullName, SchemaName},
    sem::{
        AnalysisError, AnalysisState, CursorInfo, InputTypeConstraint, Kind, ParameterConstraints,
        ParameterResolution, SearchPathAssignment, SearchPathValue, SelectStatement, SemScalarExpr,
        VariableSet, problem::CreationProblem,
    },
};

use ::sql_fun_core::analysis_problem::AnalysisProblem;

/// Common environment for SQL analysis and mutable schema loading.
///
/// Configuration, catalog services, diagnostic policy, and published results
/// come from this context. Local name scopes and inference graphs remain separate.
/// Implementations receive current args and explicitly selected metadata at
/// initialization; a frozen catalog does not supply their configuration.
///
pub trait ParseContext:
    TablespaceInfoWrite
    + ParameterTypeHintRead
    + ParameterTypeHintWrite
    + RuleInfoWrite
    + EventTriggerInfoWrite
    + ForeignDataWrapperInfoWrite
    + ForeignServerInfoWrite
    + ForeignTableInfoWrite
    + TransformationInfoWrite
    + AccessMethodInfoWrite
    + TextSearchTemplateInfoWrite
    + TextSearchParserInfoWrite
    + ConversionInfoWrite
    + TextSearchConfigurationInfoWrite
    + TextSearchDictionaryInfoWrite
    + TriggerInfoWrite
    + SequenceInfoWrite
    + TypeInfoWrite
    + TableInfoWrite
    + ViewInfoWrite
    + FunctionInfoWrite
    + BaseParseContext
    + LanguageInfoWrite
    + SchemaInfoWrite
    + ObjectInfoWrite
    + OwnershipInfoWrite
    + RoleInfoWrite
    + ExtensionInfoWrite
    + OperatorInfoWrite
    + CastInfoWrite
    + CollationInfoWrite
    + IndexInfoWrite
    + OperatorClassInfoWrite
    + OperatorFamilyInfoWrite
    + MutSourcePathWithSpan
    + DiagnosticContext
    + std::fmt::Debug
where
    Self: Sized,
{
    /// Set the explicitly selected search path for subsequent analysis.
    fn set_search_path(&mut self, path: &[SchemaName]);

    /// Apply a SQL search path assignment to subsequent statements in the current context.
    fn apply_search_path_assignment(mut self, assignment: &SearchPathAssignment) -> Self {
        if !assignment.is_local()
            && let SearchPathValue::Names(names) = assignment.value()
            && !names.iter().any(|name| name == "$user")
        {
            // Each argument is one name, even when it contains commas.
            let path: Vec<_> = names.iter().map(|name| SchemaName::from(name)).collect();
            self.set_search_path(&path);
        }
        self
    }

    /// Immutable project lint declarations supplied for this analysis.
    fn lint_configuration(&self) -> &::sql_fun_core::LintConfigurations;

    /// Active byte limit for newly assigned PostgreSQL identifiers.
    fn long_identifier_limit(&self) -> Option<u64> {
        self.lint_configuration().long_identifier_limit()
    }

    /// Apply nested schema declarations as one publication group.
    /// Implementations retain diagnostics while discarding catalog writes when a
    /// nested declaration is rejected. The closure keeps using this ParseContext.
    fn apply_creation_group<F>(
        self,
        operation: F,
    ) -> Result<AstAndContextPair<Self>, AnalysisError>
    where
        F: FnOnce(Self) -> Result<AstAndContextPair<Self>, AnalysisError>;

    /// Effective creation identity, including explicitly requested temporary storage.
    fn creation_name(&self, name: &FullName, temporary: bool) -> Result<FullName, AnalysisError> {
        if temporary && name.schema().is_none() {
            let schema = if self.dialect() == Dialect::sqlite() {
                "temp"
            } else {
                "pg_temp"
            };
            Ok(name.clone().set_schema(SchemaName::from(schema)))
        } else {
            self.apply_default_schema(name)
        }
    }

    /// Validate creation against the exact shared relation namespace.
    /// Returns false for an accepted no-op or a diagnosed conflict.
    #[allow(
        clippy::needless_bool,
        reason = "Keep namespace rejection as an explicit guard"
    )]
    fn permits_relation_creation(
        &mut self,
        name: &FullName,
        kind: Kind,
        if_not_exists: bool,
        replace: bool,
    ) -> Result<bool, AnalysisError> {
        if self.dialect() == Dialect::sqlite()
            && name
                .name()
                .as_str()
                .to_ascii_lowercase()
                .starts_with("sqlite_")
        {
            let span = self
                .get_source_path_with_span()
                .map_or(StringSpan::default(), |source| *source.span());
            self.report_problem(AnalysisProblem::creation(CreationProblem::named(
                name,
                "reserved SQLite name",
                &span,
            )))?;
            return Ok(false);
        }
        if let Some(existing) = self.object_kind(name) {
            if if_not_exists
                && (self.dialect() != Dialect::sqlite() || kind.permits_sqlite_noop(existing))
            {
                return Ok(false);
            }
            if replace && kind == Kind::view() && existing == kind {
                return Ok(true);
            }
            let span = self
                .get_source_path_with_span()
                .map_or_else(StringSpan::default, |source| *source.span());
            self.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                name, kind, existing, &span,
            )))?;
            return Ok(false);
        }
        if self.dialect() == Dialect::postgres()
            && kind.creates_row_type()
            && !self.permits_type_creation(name)?
        {
            return Ok(false);
        }
        Ok(true)
    }

    /// Dialect of the explicitly supplied metadata for this analysis.
    /// Engine identity and SQL dialect are independent metadata fields.
    /// Historical configuration retained by a frozen catalog is not consulted.
    fn dialect(&self) -> Dialect {
        Dialect::from(self.metadata())
    }

    /// Resolve an exact portal name in the current session scope.
    /// An absent binding is an unresolved cursor, including in an empty scope.
    /// Portal names are distinct from procedural refcursor variable names.
    fn resolve_cursor(&self, name: &str) -> Option<&CursorInfo>;

    /// Establish or replace a portal binding in the current session scope.
    /// Providers own storage and lifecycle bookkeeping; analysis only looks up bindings.
    /// Session bindings are independent of schema catalogs and are not frozen into them.
    fn bind_cursor(&mut self, name: &str, info: &CursorInfo);

    /// Remove a portal binding from the current session scope.
    fn remove_cursor(&mut self, name: &str);

    /// Bookkeeping for the current outer analysis, independent of local scopes.
    fn analysis_state(&self) -> &AnalysisState;

    /// Mutable bookkeeping for the current outer analysis.
    fn analysis_state_mut(&mut self) -> &mut AnalysisState;

    /// Start parameter type analysis for an independent statement or expression.
    /// Nested queries must not call this operation.
    fn begin_parameter_type_analysis(&mut self) {
        self.analysis_state_mut().begin();
        self.set_parameter_constraints(&ParameterConstraints::default());
    }

    /// Complete analysis and deliver ordered structured findings, even on error.
    ///
    /// Diagnostic rejection takes precedence over the analysis result and stops
    /// delivery. This is the completion boundary for future expectation checks;
    /// policy at emission sites is provided by this same context.
    ///
    /// # Errors
    /// Returns diagnostic delivery failures before the supplied analysis error.
    fn finish_analysis<T>(&mut self, result: Result<T, AnalysisError>) -> Result<T, AnalysisError> {
        let problems = self.analysis_state_mut().take_problems();
        for problem in problems {
            self.report_problem(problem)?;
        }
        result
    }

    /// Queue a structured finding in this analysis's diagnostic lifecycle.
    /// Direct semantic helper calls outside an active run deliver immediately.
    ///
    /// # Errors
    /// Returns diagnostic delivery errors for calls outside an active analysis.
    fn report_analysis_problem(&mut self, problem: AnalysisProblem) -> Result<(), AnalysisError> {
        if self.analysis_state().active() {
            self.analysis_state_mut().report(problem);
            Ok(())
        } else {
            self.report_problem(problem)
        }
    }

    /// Whether parameter operands have been encountered in the current analysis.
    fn parameter_inference_needed(&self) -> bool {
        self.analysis_state().has_parameters()
    }

    /// Record a parameter operand without starting constraint collection.
    fn parameter(&mut self, position: u32) -> SemScalarExpr {
        self.analysis_state_mut().parameter();
        let constraint = if let Some(ty) = self.get_parameter_typehint(position as usize) {
            InputTypeConstraint::exact(&ty.bind_if_known(self))
        } else {
            InputTypeConstraint::any()
        };
        SemScalarExpr::parameter(position, usize::MAX, &constraint)
    }

    /// Infer parameters over an already name-resolved query, when required.
    ///
    /// # Errors
    /// Propagates the supplied result or constraint-analysis errors.
    fn infer_query_parameter_types(
        &mut self,
        result: Result<SelectStatement, AnalysisError>,
        cache: &mut CacheContext,
    ) -> Result<SelectStatement, AnalysisError> {
        let mut query = result?;
        if self.parameter_inference_needed() {
            let constraints = ParameterResolution::infer_query(&mut query, self, cache)?;
            self.set_parameter_constraints(&constraints);
        } else {
            query.expand_pending_stars(self)?;
        }
        Ok(query)
    }

    /// Infer parameters over an already name-resolved standalone expression.
    ///
    /// # Errors
    /// Propagates the supplied result or constraint-analysis errors.
    fn infer_expression_parameter_types(
        &mut self,
        result: Result<SemScalarExpr, AnalysisError>,
        cache: &mut CacheContext,
    ) -> Result<SemScalarExpr, AnalysisError> {
        let mut expression = result?;
        expression.complete_grouping(self)?;
        if self.parameter_inference_needed() {
            let constraints = ParameterResolution::infer_expression(&mut expression, self, cache)?;
            self.set_parameter_constraints(&constraints);
        }
        Ok(expression)
    }

    /// Constraints derived from the most recently reported semantic analysis.
    /// Parameter-free analyses skip inference and leave this result empty.
    /// These retain explicit SQL input types but do not perform Rust type mapping.
    /// Conflicts are reported through [`DiagnosticContext::report_problem`]; a
    /// returned analysis result does not imply satisfiable constraints.
    fn parameter_constraints(&self) -> &ParameterConstraints;

    /// Replace the current analysis constraints, including an empty result.
    fn set_parameter_constraints(&mut self, constraints: &ParameterConstraints);

    /// Consume this builder and share its completed catalog as an immutable base.
    ///
    /// Earlier successful edits, the effective search path, and final source
    /// provenance remain readable. Statement parameter constraints are discarded;
    /// inspect them before freezing. Diagnostic collection and source rendering
    /// services are also discarded; inspect problems before freezing or use a
    /// schema-file loader to retain diagnostics on its parsed result.
    ///
    /// Freezing consumes the builder; it cannot be reused afterwards:
    ///
    /// ```compile_fail
    /// use ::sql_fun_sqlast::context::{ParseContext, SchemaFileContext};
    ///
    /// fn reuse_builder(mut builder: SchemaFileContext) {
    ///     let _frozen = builder.freeze();
    ///     builder.set_search_path(&[]);
    /// }
    /// ```
    fn freeze(self) -> FrozenBaseContext;

    /// Retain the effective immutable catalog for later assignment inspection.
    /// Query-local diagnostics, bindings and inferred constraints are excluded.
    fn retain_catalog(&self) -> FrozenBaseContext;

    /// Update location for the current statement.
    fn set_statement_span(&mut self, statement_span: StringSpan);

    /// Set the source access service used to render diagnostics.
    fn set_source_file(&mut self, source_access_service: Box<dyn SourceAccessService>);

    /// apply default schema when name not specify schema
    fn apply_default_schema(&self, name: &FullName) -> Result<FullName, AnalysisError> {
        let name = if name.schema().is_none() {
            let Some(schema) = self.get_default_schema() else {
                AnalysisError::raise_unexpected_none("context.get_default_schema")?
            };
            name.clone().set_schema(schema)
        } else {
            name.clone()
        };
        Ok(name)
    }

    /// Read a configuration value replayed from schema statements.
    fn replayed_setting(&self, name: &str) -> Option<&SemScalarExpr>;

    /// apply `set` statement to current schema
    fn apply_variable_set(self, variable_set: &VariableSet) -> Result<Self, AnalysisError>;
}

#[cfg(test)]
mod type_declaration_name_tests {
    use crate::{
        context::TypeInfoRead,
        names::FullName,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[rstest::rstest]
    #[case::base("CREATE TYPE public._demo")]
    #[case::enum_type("CREATE TYPE public._demo AS ENUM ('example')")]
    #[case::composite("CREATE TYPE public._demo AS (id integer)")]
    #[case::table("CREATE TABLE public._demo (id integer)")]
    #[case::view("CREATE VIEW public._demo AS SELECT 1 AS id")]
    #[case::domain("CREATE DOMAIN public._demo AS integer")]
    fn accepts_underscore_prefixed_type_identity(
        #[case] statement: &str,
    ) -> testresult::TestResult {
        let result = apply_ownership_sql(ownership_context(), statement)?;
        assert!(result.context().problems().is_empty());
        assert!(
            result
                .context()
                .catalog_type_id(&FullName::with_schema("public", "_demo"))
                .is_some()
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_subsequent_analysis_replaces_context_constraints {
    use crate::{
        ast::Dialect,
        context::ParseContext,
        parse_statements,
        sem::SemAst,
        test_helpers::{create_cache_context, public_analysis_analyze as analyze},
    };

    #[test]
    fn subsequent_analysis_replaces_context_constraints() {
        let mut cache_context = create_cache_context();
        let first = analyze("select $7 + 1 as n", Dialect::postgres()).unwrap();
        assert!(
            first
                .context()
                .parameter_constraints()
                .parameter(7)
                .is_some()
        );
        let second = SemAst::from_ast(
            &parse_statements("select 1 as n", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            first.into_context(),
            &mut cache_context,
        )
        .unwrap();
        assert!(
            second
                .context()
                .parameter_constraints()
                .parameter(7)
                .is_none()
        );
        assert!(
            second
                .context()
                .parameter_constraints()
                .result_column(0)
                .is_none()
        );
    }

    #[test]
    fn parameter_state_restarts_after_parameter_free_analysis() {
        let mut cache_context = create_cache_context();
        let first = analyze("select $7 + 1", Dialect::postgres()).unwrap();
        let plain = SemAst::from_ast(
            &parse_statements("select 1", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            first.into_context(),
            &mut cache_context,
        )
        .unwrap();
        let third = SemAst::from_ast(
            &parse_statements("select $2 + 1", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            plain.into_context(),
            &mut cache_context,
        )
        .unwrap();
        assert!(
            third
                .context()
                .parameter_constraints()
                .parameter(7)
                .is_none()
        );
        assert!(
            third
                .context()
                .parameter_constraints()
                .parameter(2)
                .is_some()
        );
    }
}

#[cfg(test)]
mod test_diagnostic_sink_failure_still_aborts_parameter_analysis {
    use crate::{
        ast::Dialect,
        parse_statements,
        sem::SemAst,
        test_helpers::{create_cache_context, public_analysis_context as context},
    };

    #[test]
    fn diagnostic_sink_failure_still_aborts_parameter_analysis() {
        let mut cache_context = create_cache_context();
        let mut context = context();
        context.reject_diagnostics_after(0);
        let error = SemAst::from_ast(
            &parse_statements("select $1 + 1, lower($1)", Dialect::postgres())
                .next()
                .unwrap()
                .unwrap(),
            context,
            &mut cache_context,
        )
        .err()
        .expect("diagnostic reporting must fail");
        assert_eq!(error.to_string(), "diagnostic sink rejected a problem");
    }
}

#[cfg(test)]
mod test_rejected_serial_does_not_publish_objects {
    use crate::{
        context::{SequenceInfoRead, TableInfoRead},
        names::FullName,
        test_helpers,
        test_helpers::apply_ownership_sql,
    };

    #[rstest::rstest]
    #[case::nullable("serial NULL", "serial_nullable")]
    #[case::default("serial DEFAULT 1", "serial_default_conflict")]
    #[case::identity("serial GENERATED ALWAYS AS IDENTITY", "serial_identity_conflict")]
    #[case::array("serial[]", "serial_array")]
    #[case::modifier("serial(3)", "serial_modifier")]
    fn rejected_serial_does_not_publish_objects(
        #[case] declaration: &str,
        #[case] expected_code: &str,
    ) -> testresult::TestResult {
        let pair = apply_ownership_sql(
            test_helpers::serial_context(),
            &format!("CREATE TABLE users(id {declaration})"),
        )?;
        assert!(
            !pair
                .ast()
                .as_create_table()
                .unwrap()
                .declarations_can_apply()
        );
        let context = pair.into_context();
        assert!(
            context
                .get_table_impl(&FullName::with_schema("public", "users"))
                .is_none()
        );
        assert!(
            context
                .get_sequence_impl(&FullName::with_schema("public", "users_id_seq"))
                .is_none()
        );
        assert!(context.problems().iter().any(|p| p.code() == expected_code));
        let context = apply_ownership_sql(context, "CREATE TABLE good(id integer)")?.into_context();
        assert!(
            context
                .get_table_impl(&FullName::with_schema("public", "good"))
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn index_conflict_leaves_no_serial_sequence() -> testresult::TestResult {
        let pair = apply_ownership_sql(
            test_helpers::serial_context(),
            "CREATE TABLE users(id serial CONSTRAINT users_id_seq PRIMARY KEY)",
        )?;
        let context = pair.into_context();
        assert!(
            context
                .get_table_impl(&FullName::with_schema("public", "users"))
                .is_none()
        );
        assert!(
            context
                .get_sequence_impl(&FullName::with_schema("public", "users_id_seq"))
                .is_none()
        );
        assert!(
            context
                .problems()
                .iter()
                .any(|p| p.code() == "conflicting_creation")
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_parameter_hint_initialization {

    use crate::{
        context::{ParameterTypeHintWrite, ParseContext},
        sem::PgBuiltInType,
        test_helpers::type_hint_context as context,
    };

    #[test]
    fn hinted_type_is_assigned_before_constraint_collection() {
        let mut context = context();
        context.setup_typehinting(&[Some("int4")]).unwrap();
        context.begin_parameter_type_analysis();
        assert_eq!(context.parameter(1).get_type(), Some(PgBuiltInType::int4()));
        assert_eq!(context.parameter(2).get_type(), None);
    }
}
