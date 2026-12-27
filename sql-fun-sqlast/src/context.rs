//! Catalog contexts, shared interfaces, and services for SQL analysis.

mod access_method_info;
mod base_context;
mod base_parse_context;
mod cast_info;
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
mod object_info;
mod operator_family_info;
mod operator_info;
mod ownership;
mod ownership_info;
mod rule_info;
mod schema_file_context;
mod search_path;
mod sequence_info;
mod source;
mod table_info;
mod text_search_configuration_info;
mod text_search_dictionary_info;
mod text_search_parser_info;
mod text_search_template_info;
mod transformation_info;
mod trigger_info;
mod type_hint;
mod type_info;
mod view_info;

#[cfg(test)]
pub(crate) use self::schema_file_context::layered_map::ConfigurationCatalog;

#[cfg(test)]
pub(crate) use self::schema_file_context::{DictionaryCatalog, ParserCatalog};

pub use self::{
    access_method_info::{AccessMethodInfoRead, AccessMethodInfoWrite},
    base_context::{BaseContext, PgBuiltInFunctions, PgBuiltinCasts, PgBuiltinOperators},
    base_parse_context::{BaseParseContext, NamedCatalogKind, OperatorSignatureVisitor},
    cast_info::{CastCatalogLayer, CastDeclarationLayer, CastInfoRead},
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
    function_info::{FunctionInfoRead, FunctionInfoWrite},
    index_info::IndexInfoRead,
    object_info::{ExtensionDefinition, ExtensionInfoRead, ObjectInfoRead},
    operator_family_info::{
        OperatorFamilyInfoRead, OperatorFamilyInfoWrite, OperatorRegistration, SearchRegistration,
    },
    operator_info::OperatorInfoRead,
    ownership_info::{OwnershipInfoRead, RoleInfoRead},
    rule_info::{RuleInfoRead, RuleInfoWrite},
    schema_file_context::SchemaFileContext,
    search_path::SearchPathRead,
    sequence_info::{SequenceInfoRead, SequenceInfoWrite},
    source::{
        DefaultSourceAccessService, GetSourcePathWithSpan, GetSourcePathWithSpanOpt,
        MutSourcePathWithSpan, SourceAccessService,
    },
    table_info::{
        AlterTableApplication, AlterTableApplicationError, TableInfoRead, TableInfoWrite,
    },
    text_search_configuration_info::{
        TextSearchConfigurationInfoRead, TextSearchConfigurationInfoWrite,
    },
    text_search_dictionary_info::{TextSearchDictionaryInfoRead, TextSearchDictionaryInfoWrite},
    text_search_parser_info::{
        TextSearchParserDeletion, TextSearchParserInfoRead, TextSearchParserInfoWrite,
    },
    text_search_template_info::{TextSearchTemplateInfoRead, TextSearchTemplateInfoWrite},
    transformation_info::{TransformationInfoRead, TransformationInfoWrite},
    trigger_info::{
        GeneratedTriggerMember, InlineTriggerConstraint, InternalTriggerGenerator,
        InternalTriggerIdentity, InternalTriggerRole, NamedTriggerConstraint, NamedTriggerMember,
        TriggerInfoRead, TriggerInfoWrite, TriggerInventoryMember, TriggerInventoryScope,
    },
    type_hint::{ParameterTypeHintRead, ParameterTypeHintWrite},
    type_info::{TypeId, TypeInfoRead, TypeInfoWrite},
    view_info::{
        ViewDeleteInfoRead, ViewDependents, ViewInfoRead, ViewInfoWrite, ViewInsertInfoRead,
        ViewMergeInfoRead, ViewUpdateInfoRead,
    },
};
pub(crate) use self::{
    conflict_masters::ConflictMasters,
    cursor_bindings::CursorBindings,
    frozen_base_context::FrozenCatalog,
    schema_file_context::{
        DependentOperator, DependentOperatorClass, DependentOperatorFamily,
        IndexRenameTargetUpdate, OwnedIndex, event_trigger_removal,
        layered_map::{
            EventTriggerCatalog, LargeObjectCatalog, RuleCatalog, TransformCatalog, TriggerCatalog,
            fdw::WrapperCatalog, server::ServerCatalog, user_mapping::MappingCatalog,
        },
    },
    trigger_info::{bind_trigger_relation, trigger_relation_name},
    type_hint::ParameterTypeHints,
};
#[cfg(test)]
pub(crate) use self::{frozen_base_context::forward_catalog_reads, ownership::OwnershipCatalog};

use crate::{catalog_objects::Type, sem::TypeReference};

use crate::{
    AstAndContextPair, CacheContext, StringSpan,
    ast::Dialect,
    catalog_objects::Table,
    names::{FullName, SchemaName, TableName},
    sem::{
        AlterIndex, AlterOperator, AlterOwner, AnalysisError, AnalysisState, CollationDefinition,
        Comment, CreateCast, CreateCompositeType, CreateDomain, CreateEnum, CreateExtension,
        CreateFunction, CreateIndex, CreateOperator, CreateSchema, CreateTable, CursorInfo,
        DropCast, DropCollation, DropExtension, DropIndex, DropOperator, DropOperatorClass,
        DropOperatorFamily, DropSchema, ExtensionMembershipChange, InputTypeConstraint, Kind,
        LanguageDefinition, ObjectPrivilegeChange, OwnedObjectDefinition, ParameterConstraints,
        ParameterResolution, RenameSchema, Role, RoleMembershipDeclaration, SamplingMethodLookup,
        SelectStatement, SemScalarExpr, VariableSet, problem::CreationProblem,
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
    ParameterTypeHintRead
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
    + OperatorFamilyInfoWrite
    + TriggerInfoWrite
    + SequenceInfoWrite
    + TypeInfoWrite
    + TableInfoWrite
    + ViewInfoWrite
    + FunctionInfoWrite
    + BaseParseContext
    + MutSourcePathWithSpan
    + DiagnosticContext
    + std::fmt::Debug
where
    Self: Sized,
{
    /// Install a validated PostgreSQL collation.
    fn install_collation(self, definition: &CollationDefinition) -> Self;
    /// Apply a preflighted DROP COLLATION.
    fn apply_drop_collation(self, drop: &DropCollation) -> Result<Self, AnalysisError>;
    /// Apply a validated DROP OPERATOR CLASS.
    fn apply_drop_operator_class(self, drop: &DropOperatorClass) -> Result<Self, AnalysisError>;
    /// Apply a validated DROP OPERATOR FAMILY.
    fn apply_drop_operator_family(self, drop: &DropOperatorFamily) -> Result<Self, AnalysisError>;
    /// Identity of the declaration visible under a resolved catalog name.
    fn catalog_type_id(&self, name: &FullName) -> Option<TypeId> {
        self.type_id_impl(name)
    }

    /// Current scalar declaration name in this analysis catalog.
    fn catalog_type_name(&self, id: TypeId) -> Option<&FullName> {
        self.type_name_impl(id)
    }

    /// Definition of the nominal type in this analysis catalog.
    fn catalog_type_definition(&self, id: TypeId) -> Option<&Type> {
        self.type_definition_impl(id)
    }

    /// Look up an installed type. Structural references own their definitions.
    fn type_reference_definition<'a>(&'a self, reference: &'a TypeReference) -> Option<&'a Type> {
        type_info::type_reference_definition(self, reference)
    }

    /// Follow domains to the type that determines member projection.
    fn composite_member_base<'a>(
        &'a self,
        reference: &'a TypeReference,
    ) -> Option<&'a TypeReference> {
        type_info::composite_member_base(self, reference)
    }

    /// Resolve a written type with the existing dialect and search-path rules.
    fn resolve_bound_type(&self, written: &TypeReference) -> Option<TypeReference> {
        self.canonicalize_type_ref(written)
            .map(|reference| reference.bind_in(self))
            .filter(|reference| !reference.binding_failed())
    }

    /// Cast declarations supplied by the current catalog layer.
    #[doc(hidden)]
    fn cast_declaration_layer(&self) -> CastDeclarationLayer<'_> {
        CastDeclarationLayer::new(self)
    }

    /// Check an exact cast after binding its endpoints in this analysis catalog.
    fn has_bound_cast(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.has_declared_cast(&source.bind_if_known(self), &target.bind_if_known(self))
    }

    /// Resolve a SQLite database name, including attached databases known to this catalog.
    fn sqlite_database(&self, name: &str) -> Option<SchemaName>;

    /// Resolve a SQLite index in SQLite index search order, independently of table lookup.
    fn sqlite_maintenance_index(&self, name: &FullName) -> Option<FullName>;

    /// Resolve a built-in collation shared by SQLite and Turso.
    fn builtin_sqlite_collation(&self, name: &FullName) -> Option<FullName> {
        ["binary", "nocase", "rtrim"]
            .into_iter()
            .find(|builtin| name.name().as_str().eq_ignore_ascii_case(builtin))
            .map(FullName::from_local_name)
    }

    /// Resolve a user-registered SQLite collation.
    fn sqlite_registered_collation(&self, name: &FullName) -> Option<FullName>;

    /// Resolve the identity of a Turso locale collation.
    fn turso_locale_collation(&self, name: &FullName) -> Option<FullName>;

    /// Whether any rebuildable catalog index references this collation.
    fn index_uses_collation(&self, collation: &FullName) -> bool;

    /// Whether the index has a custom index method.
    fn index_has_custom_method(&self, name: &FullName) -> bool;

    /// Whether the index backs an index method with a B-tree.
    fn index_is_backing_btree(&self, name: &FullName) -> bool;

    /// Publish an analyzed cast declaration.
    ///
    /// # Errors
    /// Returns an error if this context has no writable cast catalog.
    fn apply_create_cast(self, _statement: &CreateCast) -> Result<Self, AnalysisError> {
        AnalysisError::raise_unexpected_input("catalog does not support CREATE CAST")
    }

    /// Apply a validated DROP CAST statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply an applicable statement.
    fn apply_drop_cast(self, statement: &DropCast) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input("catalog does not support DROP CAST");
        }
        Ok(self)
    }

    /// Publish an analyzed operator declaration.
    ///
    /// # Errors
    /// Returns an error when the context cannot publish an applicable declaration.
    fn apply_create_operator(self, statement: &CreateOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input(
                "catalog does not support CREATE OPERATOR",
            );
        }
        Ok(self)
    }

    /// Apply a validated DROP OPERATOR statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply an applicable statement.
    fn apply_drop_operator(self, statement: &DropOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input("catalog does not support DROP OPERATOR");
        }
        Ok(self)
    }

    /// Apply a validated ALTER OPERATOR SET statement.
    ///
    /// # Errors
    /// Returns an error when the context cannot apply a valid statement.
    fn apply_alter_operator(self, statement: &AlterOperator) -> Result<Self, AnalysisError> {
        if statement.applicable() {
            return AnalysisError::raise_unexpected_input(
                "catalog does not support ALTER OPERATOR",
            );
        }
        Ok(self)
    }

    /// Extension whose installation or update script is being analyzed, if any.
    fn active_extension(&self) -> Option<&str> {
        None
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

    /// Validate a separate PostgreSQL type-name namespace without publishing a definition.
    fn permits_type_creation(&mut self, name: &FullName) -> Result<bool, AnalysisError> {
        if self.get_type_impl(name).is_some() {
            let span = self
                .get_source_path_with_span()
                .map_or(StringSpan::default(), |source| *source.span());
            self.report_problem(AnalysisProblem::creation(CreationProblem::named(
                name, "type", &span,
            )))?;
            Ok(false)
        } else {
            Ok(true)
        }
    }
    /// Dialect of the explicitly supplied metadata for this analysis.
    /// Engine identity and SQL dialect are independent metadata fields.
    /// Historical configuration retained by a frozen catalog is not consulted.
    fn dialect(&self) -> Dialect {
        Dialect::from(self.metadata())
    }

    /// Resolve a TABLESAMPLE handler using the active qualification/search path rules.
    /// Providers must distinguish conclusive absence from unavailable metadata and
    /// return verified `(internal) RETURNS tsm_handler` facts on success. No source
    /// discovery is authorized here. Production acquisition is tracked by #895.
    fn lookup_sampling_method(&self, _name: &FullName) -> SamplingMethodLookup {
        SamplingMethodLookup::unavailable()
    }

    /// Resolve an explicit SQLite COLLATE name from the loaded analysis metadata.
    /// This is separate from conflict-target catalog services. Registration is
    /// not implemented yet, so every name is currently absent, including builtins.
    /// No connection or ambient registry is inspected.
    fn resolve_sqlite_collation(&self, _name: &FullName) -> Option<FullName> {
        None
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

    /// Replace the search path for this parse context without updating its base.
    fn set_search_path(&mut self, search_path: &[SchemaName]);

    /// Update location for the current statement.
    fn set_statement_span(&mut self, statement_span: StringSpan);

    /// Set the source access service used to render diagnostics.
    fn set_source_file(&mut self, source_access_service: Box<dyn SourceAccessService>);

    /// apply `create type` (composite type) to current schema
    fn apply_create_comp_type(
        mut self,
        create_comp_type: &CreateCompositeType,
    ) -> Result<Self, AnalysisError> {
        let Some(name) = create_comp_type.name() else {
            create_comp_type.raise_registration_error()?;
            #[allow(
                unreachable_code,
                reason = "Rust 1.100 recognizes the preceding Infallible result"
            )]
            AnalysisError::never()
        };
        if self.dialect() == Dialect::postgres() && !create_comp_type.declarations_can_apply() {
            return Ok(self);
        }
        let name = self.apply_default_schema(name)?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        if !self.permits_relation_creation(&name, Kind::composite_type(), false, false)? {
            return Ok(self);
        }
        let definition = create_comp_type
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_composite_type(&name, &definition);
        Ok(self)
    }

    /// apply `create domain` to current schema
    fn apply_create_domain(mut self, create_domain: &CreateDomain) -> Result<Self, AnalysisError> {
        if self.dialect() == Dialect::postgres() && !create_domain.declarations_can_apply() {
            return Ok(self);
        }
        let name = self.apply_default_schema(create_domain.name())?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        let definition = create_domain
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_domain(&name, &definition);
        Ok(self)
    }

    /// Register a role explicitly supplied by the caller's catalog inventory.
    fn insert_role(&mut self, role: &Role);

    /// Register an existing object of a class without a richer retained DDL model.
    /// This establishes existence, never an implicit consequence of ALTER OWNER.
    fn insert_owned_object(&mut self, definition: &OwnedObjectDefinition);

    /// Store a validated language definition and synchronize its dependencies.
    fn publish_language_definition(&mut self, _definition: &LanguageDefinition, _is_new: bool) {}

    /// Publish a validated membership declaration.
    fn apply_extension_membership(&mut self, change: &ExtensionMembershipChange);

    /// Apply a resolved ownership change. Invalid outcomes leave the catalog unchanged.
    fn apply_alter_owner(self, alter_owner: &AlterOwner) -> Result<Self, AnalysisError>;

    /// Apply role membership after complete semantic validation.
    fn apply_role_membership(
        self,
        _declaration: &RoleMembershipDeclaration,
    ) -> Result<Self, AnalysisError> {
        Ok(self)
    }

    /// Apply object privilege declarations after complete semantic validation.
    fn apply_object_privileges(
        self,
        _change: &ObjectPrivilegeChange,
    ) -> Result<Self, AnalysisError> {
        Ok(self)
    }

    /// apply `comment` statement to current schema
    fn apply_comment(self, comment: &Comment) -> Result<Self, AnalysisError>;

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

    /// apply `create type as enum` statement to  current schema
    fn apply_create_enum(mut self, create_enum_type: &CreateEnum) -> Result<Self, AnalysisError> {
        let name = self.apply_default_schema(create_enum_type.name())?;
        if !self.permits_type_creation(&name)? {
            return Ok(self);
        }
        let definition = create_enum_type
            .clone()
            .with_creation_location(self.get_source_path_with_span());
        self.insert_create_enum(&name, &definition);
        Ok(self)
    }

    /// apply `create table` statement to current schema
    fn apply_create_table(mut self, create_table: &CreateTable) -> Result<Self, AnalysisError> {
        let create_table = &Table::from_create_table(create_table, &self);
        if self.dialect() == Dialect::postgres() && !create_table.declarations_can_apply() {
            return Ok(self);
        }
        let name = self.creation_name(create_table.name().full_name(), create_table.temporary())?;
        if !self.permits_relation_creation(
            &name,
            Kind::table(),
            create_table.mode().if_not_exists(),
            false,
        )? {
            return Ok(self);
        }
        let indexes = if self.dialect() == Dialect::postgres() {
            create_table.declared_indexes(&name)?
        } else {
            Vec::new()
        };
        for index in &indexes {
            if index.name() == &name {
                let span = *GetSourcePathWithSpan::get_source_path_with_span(create_table).span();
                self.report_problem(AnalysisProblem::creation(CreationProblem::relation(
                    &name,
                    Kind::index(),
                    Kind::table(),
                    &span,
                )))?;
                return Ok(self);
            }
            if !self.permits_relation_creation(index.name(), Kind::index(), false, false)? {
                return Ok(self);
            }
        }
        let placement = if self.dialect() == Dialect::postgres() {
            let inherited = create_table
                .partition_parent()
                .and_then(|parent| self.relation_tablespace(parent));
            let Some(placement) = self.resolve_creation_tablespace(
                create_table.tablespace(),
                create_table.temporary(),
                inherited,
                create_table.is_partitioned(),
            )?
            else {
                return Ok(self);
            };
            for index in &indexes {
                if index.tablespace().is_some()
                    && self
                        .resolve_creation_tablespace(
                            index.tablespace(),
                            create_table.temporary(),
                            None,
                            index.target().is_partitioned(),
                        )?
                        .is_none()
                {
                    return Ok(self);
                }
            }
            Some(placement)
        } else {
            None
        };
        for sequence in create_table.staged_generated_sequences() {
            self = self.apply_create_sequence(sequence)?;
        }
        self.insert_create_table(&name, create_table);
        // when create table, define composite type as table
        if self.dialect() == Dialect::postgres() {
            self.insert_table_ref_type(&TableName::from(name.clone()), create_table.id());
            if let Some(placement) = placement {
                self.place_relation(
                    crate::context::dependency::DependencyIdentity::Table(create_table.id()),
                    placement,
                );
            }
        }
        for index in indexes {
            self = self.apply_create_index(&index)?;
        }
        self.register_created_table_dependencies(&name, create_table)?;
        Ok(self)
    }

    /// apply `create extension` to current schema
    fn apply_create_extension(
        self,
        create_extension: &CreateExtension,
    ) -> Result<Self, AnalysisError>;

    /// Apply a validated PostgreSQL DROP EXTENSION statement.
    fn apply_drop_extension(self, statement: &DropExtension) -> Result<Self, AnalysisError>;
    /// Apply a validated PostgreSQL DROP INDEX statement.
    fn apply_drop_index(self, statement: &DropIndex) -> Result<Self, AnalysisError>;

    /// Apply a validated PostgreSQL schema rename.
    fn apply_rename_schema(self, statement: &RenameSchema) -> Result<Self, AnalysisError>;
    /// Apply a validated PostgreSQL DROP SCHEMA statement.
    fn apply_drop_schema(self, statement: &DropSchema) -> Result<Self, AnalysisError>;

    /// apply `create function` statement to current schema
    fn apply_create_function(
        self,
        create_function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError> {
        if !create_function.is_applicable() {
            return Ok(self);
        }
        let name = self.apply_default_schema(create_function.name())?;
        self.apply_create_function_impl(&name, create_function, preserves_rows)
    }

    /// Explicit default placement configured by the current schema input.
    fn configured_tablespace(
        &self,
        _temporary: bool,
    ) -> Option<crate::catalog_objects::TablespaceId> {
        None
    }

    /// Resolve a placement clause or apply the current relation default.
    fn resolve_tablespace(
        &mut self,
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<crate::catalog_objects::TablespaceId>,
    ) -> Result<Option<crate::catalog_objects::TablespaceId>, AnalysisError> {
        use crate::catalog_objects::TablespaceId;
        let id = if let Some(name) = declared {
            let Some(tablespace) = self.tablespace(name) else {
                self.report_analysis_problem(AnalysisProblem::Tablespace(format!(
                    "tablespace {name:?} does not exist"
                )))?;
                return Ok(None);
            };
            tablespace.id()
        } else {
            inherited
                .filter(|id| *id != TablespaceId::DATABASE_DEFAULT)
                .or_else(|| self.configured_tablespace(temporary))
                .unwrap_or(TablespaceId::DATABASE_DEFAULT)
        };
        if id == TablespaceId::GLOBAL {
            self.report_analysis_problem(AnalysisProblem::Tablespace(
                "only shared relations can be placed in pg_global".to_owned(),
            ))?;
            return Ok(None);
        }
        Ok(Some(id))
    }

    /// Resolve creation placement and reject the database default when
    /// a partitioned relation explicitly selects it.
    fn resolve_creation_tablespace(
        &mut self,
        declared: Option<&str>,
        temporary: bool,
        inherited: Option<crate::catalog_objects::TablespaceId>,
        partitioned: bool,
    ) -> Result<Option<crate::catalog_objects::TablespaceId>, AnalysisError> {
        use crate::catalog_objects::TablespaceId;
        let placement = self.resolve_tablespace(declared, temporary, inherited)?;
        if partitioned
            && placement == Some(TablespaceId::DATABASE_DEFAULT)
            && (declared.is_some() || self.configured_tablespace(temporary).is_some())
        {
            self.report_analysis_problem(AnalysisProblem::Tablespace(
                "cannot specify default tablespace for partitioned relations".to_owned(),
            ))?;
            return Ok(None);
        }
        Ok(placement)
    }

    /// Place a published relation in its effective tablespace.
    fn place_relation(
        &mut self,
        _member: crate::context::dependency::DependencyIdentity,
        _tablespace: crate::catalog_objects::TablespaceId,
    ) {
    }

    /// Apply a validated PostgreSQL tablespace statement.
    fn apply_tablespace(
        self,
        statement: &crate::sem::TablespaceChange,
    ) -> Result<Self, AnalysisError>;

    /// apply `set` statement to current schema
    fn apply_variable_set(self, variable_set: &VariableSet) -> Result<Self, AnalysisError>;

    /// apply `create schema` to current schema
    fn apply_create_schema(self, create_schema: &CreateSchema) -> Result<Self, AnalysisError>;

    /// Publish the recorded atomic ALTER INDEX replacement; rejected or skipped statements do nothing.
    fn apply_alter_index(self, index: &AlterIndex) -> Result<Self, AnalysisError>;

    /// apply `create index` statement to current schema
    fn apply_create_index(self, create_index: &CreateIndex) -> Result<Self, AnalysisError>;
}

#[cfg(test)]
mod type_declaration_name_tests {
    use crate::{
        context::ParseContext,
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
