use crate::{
    ast::{ExtensionMembership as AstMembership, Name, ObjectKind},
    context::{ExtensionId, ParseContext},
    names::FullName,
    sem::{
        AnalysisError, AnalysisProblem, CatalogNameLookup, Kind, LanguageDefinition,
        OperatorFamilyKey, OwnershipIdentity, OwnershipLookup, SourcePathWithSpan,
        TransformIdentity,
        ownership::RequestedIdentity,
        search_path::{
            expand_relation_search_path, expand_search_path_inst, postgres_local_name,
            resolve_conversion,
        },
    },
};
use ::sql_fun_core::analysis_problem::QueryAnalysisStage;

/// Why a membership declaration did not apply.
#[derive(Clone, Debug)]
pub enum ExtensionMembershipRejection {
    /// The named extension is absent.
    MissingExtension,
    /// The requested object could not be resolved.
    MemberLookup,
    /// The object already belongs to this extension or another extension.
    AlreadyMember(String),
    /// The object does not belong to the extension named by DROP.
    NotMember,
    /// The extension's own schema cannot be added.
    ExtensionSchema,
}

/// Analyzed membership declaration and its application outcome.
#[derive(Clone, Debug)]
pub struct ExtensionMembershipChange {
    extension: String,
    extension_id: Option<ExtensionId>,
    lookup: OwnershipLookup,
    rejection: Option<ExtensionMembershipRejection>,
    add: bool,
    source: Option<SourcePathWithSpan>,
}

impl ExtensionMembershipChange {
    /// Extension named by the declaration.
    pub fn extension(&self) -> &str {
        &self.extension
    }

    /// Bound extension installation, absent after a failed lookup.
    pub const fn extension_id(&self) -> Option<ExtensionId> {
        self.extension_id
    }

    pub(crate) const fn bind_extension(&mut self, id: ExtensionId) {
        self.extension_id = Some(id);
    }

    /// Exact identity of the existing object.
    pub const fn member(&self) -> Option<&OwnershipIdentity> {
        self.lookup.identity()
    }

    /// Completed member lookup, including lookup failures.
    pub const fn lookup(&self) -> &OwnershipLookup {
        &self.lookup
    }

    /// Reason the declaration was rejected, if any.
    pub const fn rejection(&self) -> Option<&ExtensionMembershipRejection> {
        self.rejection.as_ref()
    }

    /// Whether the declaration can change the catalog.
    pub const fn applicable(&self) -> bool {
        self.rejection.is_none()
    }

    /// Whether this operation establishes membership.
    pub const fn is_add(&self) -> bool {
        self.add
    }

    /// Source location, if the input has one.
    pub const fn source(&self) -> Option<&SourcePathWithSpan> {
        self.source.as_ref()
    }

    pub(crate) fn analyze(
        ast: &AstMembership,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut change = Self {
            extension: ast.extension().to_owned(),
            extension_id: context
                .extension_definition(ast.extension())
                .map(|extension| extension.id()),
            lookup: Self::resolve(ast, context)?,
            rejection: None,
            add: ast.is_add(),
            source: context.get_source_path_with_span().cloned(),
        };
        change.rejection = change.validate(context);
        if let Some(problem) = change.problem(context) {
            context.report_analysis_problem(problem)?;
        }
        Ok(change)
    }

    fn validate(&self, context: &impl ParseContext) -> Option<ExtensionMembershipRejection> {
        use self::ExtensionMembershipRejection as Rejection;
        if self.extension_id.is_none() {
            return Some(Rejection::MissingExtension);
        }
        let Some(member) = self.member() else {
            return Some(Rejection::MemberLookup);
        };
        let current = context.extension_membership_id(member);
        if self.add {
            if let Some(existing) = current {
                return Some(Rejection::AlreadyMember(
                    context
                        .extension_name_by_id(existing)
                        .expect("live extension identity")
                        .to_owned(),
                ));
            }
            if member.kind() == ObjectKind::SCHEMA
                && context.extension_schema(&self.extension)
                    == Some(member.name(context)?.name().as_str())
            {
                return Some(Rejection::ExtensionSchema);
            }
        } else if current != self.extension_id {
            return Some(Rejection::NotMember);
        }
        None
    }

    fn problem(&self, context: &impl ParseContext) -> Option<AnalysisProblem> {
        use self::ExtensionMembershipRejection as Rejection;
        let extension = &self.extension;
        let message = match self.rejection.as_ref()? {
            Rejection::MissingExtension => format!("extension {extension:?} does not exist"),
            Rejection::MemberLookup => {
                return Some(AnalysisProblem::ownership_target(
                    self.lookup.diagnostic(context),
                ));
            }
            Rejection::AlreadyMember(existing) => {
                let member = self.member()?.display(context)?;
                format!("{member} is already a member of extension {existing:?}")
            }
            Rejection::NotMember => {
                let member = self.member()?.display(context)?;
                format!("{member} is not a member of extension {extension:?}")
            }
            Rejection::ExtensionSchema => {
                format!("cannot add the extension's own schema to extension {extension:?}")
            }
        };
        Some(AnalysisProblem::query_analysis(
            QueryAnalysisStage::Analysis,
            &message,
        ))
    }

    fn resolve(
        ast: &AstMembership,
        context: &mut impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        match ast.kind() {
            ObjectKind::TRANSFORM => {
                let (ty, language) = ast.transform_target().expect("transform target");
                TransformIdentity::lookup(ty, language, context)
            }
            ObjectKind::CAST => Self::resolve_cast(ast, context),
            ObjectKind::DOMAIN | ObjectKind::TYPE => Self::resolve_type(ast, context),
            ObjectKind::TABLE => Self::resolve_relation(ast, context, Kind::Table),
            ObjectKind::FOREIGN_TABLE => Self::resolve_relation(ast, context, Kind::ForeignTable),
            ObjectKind::VIEW => Self::resolve_relation(ast, context, Kind::View),
            ObjectKind::MATERIALIZED_VIEW => {
                Self::resolve_relation(ast, context, Kind::MaterializedView)
            }
            ObjectKind::SEQUENCE => Self::resolve_relation(ast, context, Kind::Sequence),
            ObjectKind::OPERATOR_FAMILY => Self::resolve_operator_family(ast, context),
            ObjectKind::OPERATOR_CLASS => Self::resolve_operator_class(ast, context),
            ObjectKind::EVENT_TRIGGER => Self::resolve_event_trigger(ast, context),
            ObjectKind::ACCESS_METHOD => Self::resolve_access_method(ast, context),
            ObjectKind::LANGUAGE => Self::resolve_language(ast, context),
            ObjectKind::CONVERSION => {
                let target = ast.object_target().expect("named conversion target");
                Ok(
                    resolve_conversion(target.name(), context).unwrap_or_else(|_| {
                        OwnershipLookup::not_found(&OwnershipIdentity::named(
                            ObjectKind::CONVERSION,
                            &FullName::from_local_name(&target.name().join(".")),
                        ))
                    }),
                )
            }
            ObjectKind::TEXT_SEARCH_TEMPLATE => {
                Ok(Self::resolve_catalog_member(ast, context, |name| {
                    context
                        .text_search_template(name)
                        .map(|item| OwnershipIdentity::text_search_template(item.id()))
                }))
            }
            ObjectKind::TEXT_SEARCH_CONFIGURATION | ObjectKind::TEXT_SEARCH_DICTIONARY => {
                Ok(Self::resolve_text_search(ast, context))
            }
            ObjectKind::TEXT_SEARCH_PARSER => {
                Ok(Self::resolve_catalog_member(ast, context, |name| {
                    context
                        .text_search_parser(name)
                        .map(|item| OwnershipIdentity::text_search_parser(item.id()))
                }))
            }
            ObjectKind::COLLATION => Self::resolve_collation(ast, context),
            ObjectKind::AGGREGATE
            | ObjectKind::FOREIGN_DATA_WRAPPER
            | ObjectKind::FOREIGN_SERVER
            | ObjectKind::FUNCTION
            | ObjectKind::OPERATOR
            | ObjectKind::PROCEDURE
            | ObjectKind::ROUTINE
            | ObjectKind::SCHEMA => Self::resolve_named_target(ast, context),
            _ => todo!("extension membership object resolution (#1189)"),
        }
    }

    fn resolve_operator_family(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let (name, method) = ast.access_method_target().expect("operator family target");
        let identity = |name| OwnershipIdentity::with_access_method(ast.kind(), name, method);
        Ok(
            if let Some(key) = OperatorFamilyKey::resolve(name, method, context)? {
                OwnershipLookup::resolved(&identity(key.name()))
            } else {
                OwnershipLookup::not_found(&identity(&FullName::from_ast_name(name)?))
            },
        )
    }

    fn resolve_operator_class(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let (name, method) = ast.access_method_target().expect("operator class target");
        let name = FullName::from_ast_name(name)?;
        let lookup = context.lookup_operator_class(&name, method);
        Ok(Self::from_name_lookup(&lookup, |name| {
            context.operator_class_id(name, method).map_or_else(
                || OwnershipIdentity::with_access_method(ast.kind(), name, method),
                OwnershipIdentity::OperatorClass,
            )
        }))
    }

    fn resolve_event_trigger(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("event trigger target");
        let name = FullName::from_ast_name(&Name::from_parts(target.name()))?;
        let identity = OwnershipIdentity::named(ast.kind(), &name);
        Ok(
            if name.schema().is_none() && context.event_trigger(name.name().as_str()).is_some() {
                OwnershipLookup::resolved(&identity)
            } else {
                OwnershipLookup::not_found(&identity)
            },
        )
    }

    fn resolve_access_method(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("access method target");
        let name = FullName::from_ast_name(&Name::from_parts(target.name()))?;
        let identity = OwnershipIdentity::named(ast.kind(), &name);
        Ok(if context.access_method(name.name().as_str()).is_some() {
            OwnershipLookup::resolved(&identity)
        } else {
            OwnershipLookup::not_found(&identity)
        })
    }

    fn resolve_language(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("language target");
        let name = FullName::from_ast_name(&Name::from_parts(target.name()))?;
        Ok(LanguageDefinition::resolve(&name, context))
    }

    fn resolve_text_search(ast: &AstMembership, context: &impl ParseContext) -> OwnershipLookup {
        let target = ast.object_target().expect("text search target");
        let name = postgres_local_name(target.name(), context);
        if let Ok(name) = &name
            && let Some(member) = expand_search_path_inst(context, name, |key| {
                if ast.kind() == ObjectKind::TEXT_SEARCH_CONFIGURATION {
                    context.text_search_configuration(key).map(|definition| {
                        OwnershipIdentity::TextSearchConfiguration(definition.id())
                    })
                } else {
                    context
                        .text_search_dictionary(key)
                        .map(|definition| OwnershipIdentity::TextSearchDictionary(definition.id()))
                }
            })
        {
            return OwnershipLookup::resolved(&member);
        }
        OwnershipLookup::not_found(&OwnershipIdentity::named(
            ast.kind(),
            &name.unwrap_or_else(|_| FullName::from_local_name(&target.name().join("."))),
        ))
    }

    fn resolve_collation(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("collation target");
        let name = FullName::from_ast_name(&Name::from_parts(target.name()))?;
        let lookup = context.lookup_collation(&name);
        Ok(Self::from_name_lookup(&lookup, |name| {
            OwnershipIdentity::named(ast.kind(), name)
        }))
    }

    fn resolve_named_target(
        ast: &AstMembership,
        context: &mut impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let kind = ast.kind();
        let target = ast
            .object_target()
            .expect("named or signature-based membership target");
        let requested = RequestedIdentity::from_ast_object_target(target, kind, context)?;
        Ok(match kind {
            ObjectKind::OPERATOR => requested.resolve_extension_operator(context),
            ObjectKind::AGGREGATE
            | ObjectKind::FUNCTION
            | ObjectKind::PROCEDURE
            | ObjectKind::ROUTINE => requested.resolve_routine(context),
            _ => requested.resolve(context),
        })
    }

    fn resolve_catalog_member(
        ast: &AstMembership,
        context: &impl ParseContext,
        lookup: impl Fn(&FullName) -> Option<OwnershipIdentity>,
    ) -> OwnershipLookup {
        let target = ast.object_target().expect("named catalog target");
        let kind = ast.kind();
        let Ok(name) = postgres_local_name(target.name(), context) else {
            return OwnershipLookup::not_found(&OwnershipIdentity::named(
                kind,
                &FullName::from_local_name(&target.name().join(".")),
            ));
        };
        match expand_search_path_inst(context, &name, lookup) {
            Some(resolved) => OwnershipLookup::resolved(&resolved),
            None => OwnershipLookup::not_found(&OwnershipIdentity::named(kind, &name)),
        }
    }

    fn from_name_lookup(
        lookup: &CatalogNameLookup,
        identity: impl Fn(&FullName) -> OwnershipIdentity,
    ) -> OwnershipLookup {
        if let Some(name) = lookup.resolved_name() {
            OwnershipLookup::resolved(&identity(name))
        } else if let Some(candidates) = lookup.ambiguous_candidates() {
            OwnershipLookup::ambiguous(&candidates.iter().map(identity).collect::<Vec<_>>())
        } else {
            OwnershipLookup::not_found(&identity(lookup.requested()))
        }
    }

    fn resolve_relation(
        ast: &AstMembership,
        context: &impl ParseContext,
        expected: Kind,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("relation target");
        let name = FullName::from_ast_name(&Name::from_parts(target.name()))?;
        let class = ast.kind();
        let resolved = expand_relation_search_path(context, &name, |key| {
            context.object_kind(key).map(|kind| (key.clone(), kind))
        });
        Ok(match resolved {
            Some((key, kind)) if kind == expected => {
                OwnershipLookup::resolved(&OwnershipIdentity::named(class, &key))
            }
            Some((key, _)) => OwnershipLookup::invalid_kind(&OwnershipIdentity::named(class, &key)),
            None => OwnershipLookup::not_found(&OwnershipIdentity::named(class, &name)),
        })
    }

    fn resolve_type(
        ast: &AstMembership,
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let target = ast.object_target().expect("type target");
        let ty = target.type_name().as_ref().expect("type name");
        if !ty.array_bounds().is_empty() {
            todo!("extension membership for array types by element spelling (#1189)");
        }
        let name = FullName::from_ast_name(ty.name())?;
        let requested = OwnershipIdentity::named(ast.kind(), &name);
        let Some(resolved) = context.resolve_type_name(&name) else {
            return Ok(OwnershipLookup::not_found(&requested));
        };
        let Some(definition) = context.get_type_impl(&resolved) else {
            return Ok(OwnershipLookup::not_found(&requested));
        };
        let kind = if definition.is_domain() {
            ObjectKind::DOMAIN
        } else if ast.kind() == ObjectKind::DOMAIN {
            return Ok(OwnershipLookup::invalid_kind(&requested));
        } else {
            ObjectKind::TYPE
        };
        Ok(OwnershipLookup::resolved(&OwnershipIdentity::named(
            kind, &resolved,
        )))
    }

    fn resolve_cast(
        ast: &AstMembership,
        context: &mut impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        let (source, target) = ast.cast_types().expect("cast target");
        let mut missing = Vec::new();
        let mut types = [None, None];
        for (slot, ty) in types.iter_mut().zip([source, target]) {
            let resolved = OwnershipIdentity::argument_type_from_ast(ty, context)?;
            if resolved.is_none() {
                missing.push(FullName::from_ast_name(ty.name())?);
            }
            *slot = resolved;
        }
        let identity = OwnershipIdentity::cast(&types);
        Ok(match &types {
            [Some(source), Some(target)] if context.has_bound_cast(source, target) => {
                OwnershipLookup::resolved(&identity)
            }
            _ if !missing.is_empty() => {
                OwnershipLookup::argument_type_not_found(&identity, &missing)
            }
            _ => OwnershipLookup::not_found(&identity),
        })
    }

    pub(crate) fn removed(
        extension: &str,
        member: &OwnershipIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self {
            add: false,
            ..Self::created(extension, member, source)
        }
    }

    pub(crate) fn created(
        extension: &str,
        member: &OwnershipIdentity,
        source: Option<&SourcePathWithSpan>,
    ) -> Self {
        Self {
            extension: extension.to_owned(),
            extension_id: None,
            lookup: OwnershipLookup::resolved(member),
            rejection: None,
            add: true,
            source: source.cloned(),
        }
    }
}

#[cfg(test)]
mod test_membership_validation {
    use crate::{
        context::ExtensionInfoRead,
        sem::SemAst,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[rstest::rstest]
    #[case::duplicate("ALTER EXTENSION one ADD FUNCTION f()", "query_analysis")]
    #[case::cross_extension("ALTER EXTENSION two ADD FUNCTION f()", "query_analysis")]
    #[case::wrong_extension("ALTER EXTENSION two DROP FUNCTION f()", "query_analysis")]
    #[case::unknown_extension("ALTER EXTENSION missing DROP FUNCTION f()", "query_analysis")]
    #[case::missing_object(
        "ALTER EXTENSION one ADD FUNCTION missing()",
        "ownership_target_not_found"
    )]
    #[case::ambiguous("ALTER EXTENSION one DROP FUNCTION f", "ownership_target_ambiguous")]
    #[case::wrong_relation_kind("ALTER EXTENSION one ADD TABLE v", "ownership_invalid_target_kind")]
    fn rejected_change_keeps_existing_membership(
        #[case] statement: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE EXTENSION one",
            "CREATE EXTENSION two",
            "CREATE VIEW public.v AS SELECT 1 AS value",
            "CREATE FUNCTION f() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let added = apply_ownership_sql(context, "ALTER EXTENSION one ADD FUNCTION f()")?;
        let SemAst::ExtensionMembership(change) = added.ast() else {
            panic!("membership ADD must succeed");
        };
        let member = change.member().unwrap().clone();
        let rejected = apply_ownership_sql(added.into_context(), statement)?;
        let SemAst::ExtensionMembership(change) = rejected.ast() else {
            panic!("rejected membership must retain its analysis");
        };
        assert!(!change.applicable());
        assert!(change.rejection().is_some());
        if diagnostic == "query_analysis" {
            assert_eq!(change.member(), Some(&member));
        } else {
            assert_eq!(change.lookup().code(), diagnostic);
        }
        assert_eq!(rejected.context().problems().len(), 1);
        assert_eq!(rejected.context().problems()[0].code(), diagnostic);
        assert_eq!(
            rejected.context().extension_membership(&member),
            Some("one")
        );
        assert_eq!(
            rejected
                .context()
                .extension_membership_history(&member)
                .len(),
            1
        );
        Ok(())
    }
}
