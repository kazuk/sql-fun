//! Retained PostgreSQL privilege declarations on catalog definitions.

use ::sql_fun_core::analysis_problem::PrivilegeProblem;

use crate::{
    ast::{
        DropBehavior, ObjectKind, PrivilegeGrantee,
        privileges::{
            ObjectPrivileges, PrivilegeAction, PrivilegeTarget, PrivilegeTargetKind,
            PrivilegeTargets, RoleMembership,
        },
    },
    context::{
        ParseContext,
        dependency::{DependencyIdentity, DependencyKind},
    },
    names::{ColumnName, FullName},
    sem::{
        AnalysisError, AnalysisProblem, OwnerSpecification, OwnershipIdentity,
        ownership::RequestedIdentity, search_path::expand_relation_search_path,
    },
};

/// A grantee or grantor retained after role lookup.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PrivilegeRole {
    /// The PostgreSQL pseudo-role PUBLIC.
    Public,
    /// A resolved named role or a symbolic session role.
    Role(OwnerSpecification),
}

/// The operation declared by a privilege statement.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum PrivilegeOperation {
    /// GRANT and its grant-option flag.
    Grant(bool),
    /// REVOKE, its grant-option-only flag and CASCADE flag.
    Revoke(bool, bool),
}

/// A privilege name and its explicitly listed columns.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DeclaredPrivilege {
    name: String,
    columns: Vec<String>,
}

impl DeclaredPrivilege {
    fn permitted_for(
        &self,
        kind: PrivilegeTargetKind,
        targets: &[OwnershipIdentity],
        version: Option<u32>,
    ) -> bool {
        let sequence_usage = kind == PrivilegeTargetKind::Table
            && self.name() == "usage"
            && self.columns().is_empty()
            && !targets.is_empty()
            && targets
                .iter()
                .all(|target| target.kind() == ObjectKind::SEQUENCE);
        sequence_usage || kind.permits(self.name(), !self.columns().is_empty(), version)
    }

    fn validate_columns(
        &self,
        identity: &OwnershipIdentity,
        context: &impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) {
        for column in self.columns() {
            if identity.kind() == ObjectKind::SEQUENCE
                && matches!(column.as_str(), "last_value" | "log_cnt" | "is_called")
            {
                continue;
            }
            let column_name = ColumnName::from(column.as_str());
            let Some(ref name) = identity.name(context) else {
                continue;
            };
            if !context
                .get_table_impl(name)
                .is_some_and(|table| table.has_column(&column_name))
                && !context
                    .get_view_impl(name)
                    .is_some_and(|view| view.has_column(&column_name))
            {
                problems.push(PrivilegeProblem::missing_column(
                    &identity.diagnostic(context),
                    &(&column_name).into(),
                ));
            }
        }
    }

    /// The retained name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The retained columns.
    #[must_use]
    pub fn columns(&self) -> &[String] {
        &self.columns
    }
}

/// One object privilege declaration in source order.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ObjectPrivilegeDeclaration {
    operation: PrivilegeOperation,
    privileges: Vec<DeclaredPrivilege>,
    grantees: Vec<PrivilegeRole>,
    grantor: Option<PrivilegeRole>,
}

impl ObjectPrivilegeDeclaration {
    /// The retained operation.
    #[must_use]
    pub const fn operation(&self) -> &PrivilegeOperation {
        &self.operation
    }

    /// The retained privileges.
    #[must_use]
    pub fn privileges(&self) -> &[DeclaredPrivilege] {
        &self.privileges
    }

    /// The retained grantees.
    #[must_use]
    pub fn grantees(&self) -> &[PrivilegeRole] {
        &self.grantees
    }

    /// The retained grantor.
    #[must_use]
    pub const fn grantor(&self) -> Option<&PrivilegeRole> {
        self.grantor.as_ref()
    }
}

/// A validated object privilege declaration with its resolved targets.
#[derive(Clone, Debug)]
pub struct ObjectPrivilegeChange {
    targets: Vec<OwnershipIdentity>,
    large_object_targets: Vec<u32>,
    schemas: Option<Vec<String>>,
    declaration: ObjectPrivilegeDeclaration,
    problems: Vec<PrivilegeProblem>,
}

impl ObjectPrivilegeChange {
    /// Failures recorded independently of diagnostic delivery.
    #[must_use]
    pub fn problems(&self) -> &[PrivilegeProblem] {
        &self.problems
    }

    /// Whether the whole declaration may update the catalog.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.problems.is_empty()
    }

    /// Schema names in an ALL IN SCHEMA selector.
    #[must_use]
    pub fn schemas(&self) -> Option<&[String]> {
        self.schemas.as_deref()
    }

    /// The retained named targets.
    #[must_use]
    pub fn targets(&self) -> &[OwnershipIdentity] {
        &self.targets
    }

    /// The retained database-local large-object OIDs.
    #[must_use]
    pub fn large_object_targets(&self) -> &[u32] {
        &self.large_object_targets
    }

    /// The retained declaration.
    #[must_use]
    pub const fn declaration(&self) -> &ObjectPrivilegeDeclaration {
        &self.declaration
    }
}

impl From<&PrivilegeAction> for PrivilegeOperation {
    fn from(action: &PrivilegeAction) -> Self {
        if let Some(behavior) = action.revoke_behavior() {
            Self::Revoke(
                action.revokes_grant_option_only(),
                behavior == DropBehavior::Cascade,
            )
        } else {
            Self::Grant(action.grants_with_grant_option())
        }
    }
}

fn postgres_major(context: &impl ParseContext) -> Option<u32> {
    context
        .get_args()
        .postgres_version(context.metadata())
        .ok()?
        .to_string()
        .parse::<::sql_fun_core::PostgresVersion>()
        .ok()
        .map(|version| version.major())
}

fn report(
    context: &mut impl ParseContext,
    problems: &[PrivilegeProblem],
) -> Result<(), AnalysisError> {
    for problem in problems {
        context.report_analysis_problem(AnalysisProblem::Privilege(problem.clone()))?;
    }
    Ok(())
}

impl PrivilegeRole {
    pub(super) fn display_name(&self) -> String {
        match self {
            Self::Public => "PUBLIC".to_owned(),
            Self::Role(role) => match role.name() {
                Some(name) => format!("{name:?}"),
                None => role.session_keyword().expect("symbolic role").to_owned(),
            },
        }
    }

    fn resolve(
        ast: &PrivilegeGrantee,
        public_allowed: bool,
        context: &impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) -> Self {
        let role = Self::lookup(ast, context);
        if role == Self::Public && !public_allowed {
            problems.push(PrivilegeProblem::PublicNotAllowed);
        }
        if let Some(name) = role.missing_name() {
            problems.push(PrivilegeProblem::MissingRole(name.to_owned()));
        }
        role
    }

    pub(super) const fn missing_name(&self) -> Option<&str> {
        match self {
            Self::Role(role) if role.resolved_role().is_none() => role.name(),
            _ => None,
        }
    }

    pub(super) fn lookup(ast: &PrivilegeGrantee, context: &impl ParseContext) -> Self {
        let specification = match ast.keyword() {
            Some("CURRENT_ROLE") => OwnerSpecification::current_role(),
            Some("CURRENT_USER") => OwnerSpecification::current_user(),
            Some("SESSION_USER") => OwnerSpecification::session_user(),
            _ => {
                let Some(name) = ast.name() else {
                    return Self::Public;
                };
                if let Some(role) = context.role_by_name(name) {
                    OwnerSpecification::role(role)
                } else {
                    OwnerSpecification::named(name)
                }
            }
        };
        Self::Role(specification)
    }
}

impl PrivilegeTargetKind {
    const fn object_kind(self) -> Option<ObjectKind> {
        Some(match self {
            Self::Table => ObjectKind::TABLE,
            Self::Sequence => ObjectKind::SEQUENCE,
            Self::Database => ObjectKind::DATABASE,
            Self::Domain => ObjectKind::DOMAIN,
            Self::ForeignDataWrapper => ObjectKind::FOREIGN_DATA_WRAPPER,
            Self::ForeignServer => ObjectKind::FOREIGN_SERVER,
            Self::Function => ObjectKind::FUNCTION,
            Self::Procedure => ObjectKind::PROCEDURE,
            Self::Routine => ObjectKind::ROUTINE,
            Self::Language => ObjectKind::LANGUAGE,
            Self::Schema => ObjectKind::SCHEMA,
            Self::Tablespace => ObjectKind::TABLESPACE,
            Self::Type => ObjectKind::TYPE,
            Self::LargeObject | Self::Parameter => return None,
        })
    }

    fn permits(self, name: &str, has_columns: bool, version: Option<u32>) -> bool {
        if has_columns {
            return self == Self::Table
                && matches!(name, "" | "select" | "insert" | "update" | "references");
        }
        if name.is_empty() {
            return true;
        }
        match self {
            Self::Table => {
                matches!(
                    name,
                    "select"
                        | "insert"
                        | "update"
                        | "delete"
                        | "truncate"
                        | "references"
                        | "trigger"
                ) || (name == "maintain" && version.is_none_or(|version| version >= 17))
            }
            Self::Sequence => matches!(name, "usage" | "select" | "update"),
            Self::Database => matches!(name, "create" | "connect" | "temporary" | "temp"),
            Self::Function | Self::Procedure | Self::Routine => name == "execute",
            Self::LargeObject => matches!(name, "select" | "update"),
            Self::Parameter => matches!(name, "set" | "alter system"),
            Self::Schema => matches!(name, "usage" | "create"),
            Self::Tablespace => name == "create",
            _ => name == "usage",
        }
    }
}

fn parse_large_object_oid(id: &str) -> Option<u32> {
    let (negative, digits) = id
        .strip_prefix('-')
        .map_or((false, id), |digits| (true, digits));
    // The syntax AST normalizes int32 literals to decimal. Larger literals
    // retain the spelling that PostgreSQL passes to its OID input routine.
    let (digits, radix) = match digits.as_bytes() {
        [b'0', b'x' | b'X', ..] => (&digits[2..], 16),
        [b'0', b'b' | b'B', ..] => (&digits[2..], 2),
        [b'0', ..] => (digits, 8),
        _ => (digits, 10),
    };
    let magnitude = u64::from_str_radix(digits, radix).ok()?;
    // PostgreSQL's unsigned input applies the sign at the input width and
    // accepts both zero- and sign-extended 32-bit results.
    let value = if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    };
    if let Ok(oid) = u32::try_from(value) {
        return Some(oid);
    }
    let signed = i32::try_from(value.cast_signed()).ok()?;
    Some(signed.cast_unsigned())
}

#[cfg(test)]
mod test_large_object_oid_conversion {
    use ::sql_fun_core::analysis_problem::PrivilegeProblem;

    use crate::{
        sem::SemAst,
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
    };

    // Exercise parser normalization as well as OID input. In-range int32
    // literals arrive as integers, while larger values keep their spelling.
    #[rstest::rstest]
    #[case::zero("0", Some(0))]
    #[case::signed_max("2147483647", Some(2147483647))]
    #[case::signed_min("-2147483648", Some(2147483648))]
    #[case::below_signed_min("-2147483649", None)]
    #[case::negative_one("-1", Some(u32::MAX))]
    #[case::explicit_plus("+2147483648", Some(2147483648))]
    #[case::unsigned_max("4294967295", Some(u32::MAX))]
    #[case::decimal_overflow("4294967296", None)]
    #[case::decimal_separator("2_147_483_647", Some(2147483647))]
    #[case::decimal_separator_in_large_literal("2_147_483_648", None)]
    #[case::negative_decimal_separator("-2_147_483_648", None)]
    #[case::hex_signed_max("0x7fff_ffff", Some(2147483647))]
    #[case::hex_unsigned_max("0xffffffff", Some(u32::MAX))]
    #[case::hex_separator_in_large_literal("0xffff_ffff", None)]
    #[case::hex_overflow("0x100000000", None)]
    #[case::binary_separator("0b111_111", Some(63))]
    #[case::binary_first_unsigned("0b10000000000000000000000000000000", Some(2147483648))]
    #[case::binary_unsigned_max("0b11111111111111111111111111111111", Some(u32::MAX))]
    #[case::binary_separator_in_large_literal("0b1111_1111111111111111111111111111", None)]
    #[case::binary_overflow("0b100000000000000000000000000000000", None)]
    #[case::prefixed_octal_separator("0o1_777", Some(1023))]
    #[case::prefixed_octal_signed_max("0o17777777777", Some(2147483647))]
    #[case::prefixed_octal_first_unsigned("0o20000000000", None)]
    #[case::prefixed_octal_unsigned_max("0o37777777777", None)]
    #[case::prefixed_octal_overflow("0o40000000000", None)]
    #[case::leading_zero_normalization("012", Some(12))]
    #[case::legacy_octal_unsigned_max("037777777777", Some(u32::MAX))]
    #[case::legacy_octal_overflow("040000000000", None)]
    #[case::extended_sign_boundary("18446744071562067968", Some(2147483648))]
    #[case::outside_extended_sign_boundary("18446744071562067967", None)]
    #[case::unsigned_input_max("18446744073709551615", Some(u32::MAX))]
    #[case::negative_unsigned_input_max("-18446744073709551615", Some(1))]
    #[case::unsigned_input_overflow("-18446744073709551616", None)]
    fn resolves_postgres_oid_literals(
        #[case] literal: &str,
        #[case] expected: Option<u32>,
    ) -> ::testresult::TestResult {
        let sql = format!("GRANT SELECT ON LARGE OBJECT {literal} TO PUBLIC");
        let analysis = apply_ownership_sql(ownership_context(), &sql)?;
        let SemAst::ObjectPrivileges(change) = analysis.ast() else {
            panic!("expected large-object privileges");
        };
        match expected {
            Some(oid) => {
                assert!(change.is_applicable(), "{:?}", change.problems());
                assert_eq!(change.large_object_targets(), &[oid]);
            }
            None => {
                assert!(!change.is_applicable());
                assert!(change.large_object_targets().is_empty());
                assert_eq!(
                    change.problems(),
                    &[PrivilegeProblem::invalid_large_object_id(literal)]
                );
            }
        }
        Ok(())
    }
}

impl ObjectPrivilegeChange {
    pub(crate) fn analyze(
        ast: &ObjectPrivileges,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut problems = Vec::new();
        let (targets, large_object_targets) =
            Self::resolve_privilege_targets(ast, context, &mut problems)?;
        let grantees = ast
            .grantees()
            .iter()
            .map(|role| {
                PrivilegeRole::resolve(
                    role,
                    !ast.action().grants_with_grant_option(),
                    context,
                    &mut problems,
                )
            })
            .collect();
        let grantor = ast
            .grantor()
            .map(|role| PrivilegeRole::resolve(role, false, context, &mut problems));
        let privileges: Vec<_> = ast
            .privileges()
            .iter()
            .map(|privilege| DeclaredPrivilege {
                name: privilege.name().to_owned(),
                columns: privilege.columns().to_vec(),
            })
            .collect();
        Self::validate_privileges(ast.kind(), &privileges, &targets, context, &mut problems);
        report(context, &problems)?;
        Ok(Self {
            targets,
            large_object_targets,
            schemas: match ast.targets() {
                PrivilegeTargets::AllInSchemas(schemas) => Some(schemas.clone()),
                PrivilegeTargets::Objects(_) => None,
            },
            declaration: ObjectPrivilegeDeclaration {
                operation: ast.action().into(),
                privileges,
                grantees,
                grantor,
            },
            problems,
        })
    }

    fn resolve_privilege_targets(
        ast: &ObjectPrivileges,
        context: &mut impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) -> Result<(Vec<OwnershipIdentity>, Vec<u32>), AnalysisError> {
        Ok(match (ast.kind(), ast.kind().object_kind()) {
            (PrivilegeTargetKind::LargeObject, _) => (
                Vec::new(),
                Self::resolve_large_object_targets(ast.targets(), problems),
            ),
            (_, Some(kind)) => (
                Self::resolve_targets(ast.targets(), kind, context, problems)?,
                Vec::new(),
            ),
            (kind, None) => {
                let targets: Vec<_> = match ast.targets() {
                    PrivilegeTargets::Objects(targets) => targets
                        .iter()
                        .filter_map(|target| match target {
                            PrivilegeTarget::Name(name) => Some(name.parts().join(".")),
                            _ => None,
                        })
                        .collect(),
                    PrivilegeTargets::AllInSchemas(schemas) => schemas.clone(),
                };
                problems.push(PrivilegeProblem::unsupported_targets(
                    &format!("{kind:?}"),
                    &targets,
                ));
                (Vec::new(), Vec::new())
            }
        })
    }

    fn resolve_large_object_targets(
        targets: &PrivilegeTargets,
        problems: &mut Vec<PrivilegeProblem>,
    ) -> Vec<u32> {
        let PrivilegeTargets::Objects(targets) = targets else {
            unreachable!("large object privileges always list explicit OIDs");
        };
        let mut oids = Vec::new();
        for target in targets {
            let PrivilegeTarget::LargeObjectId(id) = target else {
                unreachable!("large object privileges only target OIDs");
            };
            if let Some(oid) = parse_large_object_oid(id) {
                if !oids.contains(&oid) {
                    oids.push(oid);
                }
            } else {
                problems.push(PrivilegeProblem::invalid_large_object_id(id));
            }
        }
        oids
    }

    fn validate_privileges(
        kind: PrivilegeTargetKind,
        privileges: &[DeclaredPrivilege],
        targets: &[OwnershipIdentity],
        context: &impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) {
        let version = postgres_major(context);
        for privilege in privileges {
            if !privilege.permitted_for(kind, targets, version) {
                problems.push(PrivilegeProblem::invalid_privilege(
                    privilege.name(),
                    &format!("{kind:?}"),
                ));
            }
        }
        for identity in targets {
            if let OwnershipIdentity::Legacy(key) = identity
                && matches!(key.kind(), ObjectKind::TYPE | ObjectKind::DOMAIN)
                && context
                    .get_type_impl(key.name())
                    .is_some_and(|definition| definition.is_array() == Some(true))
            {
                problems.push(PrivilegeProblem::ArrayTarget(identity.diagnostic(context)));
            }
            for privilege in privileges {
                privilege.validate_columns(identity, context, problems);
            }
        }
    }

    fn relation_target(name: &FullName, context: &impl ParseContext) -> Option<OwnershipIdentity> {
        expand_relation_search_path(context, name, |key| {
            let kind = if context.get_table_impl(key).is_some() {
                ObjectKind::TABLE
            } else if let Some(view) = context.get_view_impl(key) {
                if view.is_materialized() {
                    ObjectKind::MATERIALIZED_VIEW
                } else {
                    ObjectKind::VIEW
                }
            } else if context.get_sequence_impl(key).is_some() {
                ObjectKind::SEQUENCE
            } else {
                return None;
            };
            Some(OwnershipIdentity::named(kind, key))
        })
    }

    fn resolve_targets(
        ast: &PrivilegeTargets,
        kind: ObjectKind,
        context: &mut impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) -> Result<Vec<OwnershipIdentity>, AnalysisError> {
        let mut targets = ResolvedTargets::default();
        match ast {
            PrivilegeTargets::Objects(objects) => {
                targets.resolve_objects(objects, kind, context, problems)?
            }
            PrivilegeTargets::AllInSchemas(schemas) => {
                targets.resolve_schemas(schemas, kind, context, problems)
            }
        }
        Ok(targets.0)
    }
}

#[derive(Default)]
struct ResolvedTargets(Vec<OwnershipIdentity>);

impl ResolvedTargets {
    fn insert(&mut self, identity: OwnershipIdentity) {
        if !self.0.contains(&identity) {
            self.0.push(identity);
        }
    }

    fn resolve_objects(
        &mut self,
        objects: &[PrivilegeTarget],
        kind: ObjectKind,
        context: &mut impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) -> Result<(), AnalysisError> {
        for target in objects {
            if let PrivilegeTarget::Name(name) = target
                && kind == ObjectKind::TABLE
            {
                let name = FullName::from_ast_name(name)?;
                let Some(identity) = ObjectPrivilegeChange::relation_target(&name, context) else {
                    problems.push(PrivilegeProblem::MissingRelation((&name).into()));
                    continue;
                };
                self.insert(identity);
                continue;
            }
            let requested = match target {
                PrivilegeTarget::Name(name) => RequestedIdentity::new(
                    &OwnershipIdentity::named(kind, &FullName::from_ast_name(name)?),
                    &[],
                ),
                PrivilegeTarget::Routine(routine) => {
                    RequestedIdentity::from_ast_object_target(routine, kind, context)?
                }
                PrivilegeTarget::LargeObjectId(_) => {
                    unreachable!("large objects have no catalog kind")
                }
            };
            let outcome = requested.resolve(context);
            let Some(identity) = outcome.identity() else {
                problems.extend(outcome.privilege_problem(context));
                continue;
            };
            self.insert(identity.clone());
        }
        Ok(())
    }

    fn resolve_schemas(
        &mut self,
        schemas: &[String],
        kind: ObjectKind,
        context: &mut impl ParseContext,
        problems: &mut Vec<PrivilegeProblem>,
    ) {
        for schema in schemas {
            let name = FullName::from_local_name(schema);
            if RequestedIdentity::new(&OwnershipIdentity::named(ObjectKind::SCHEMA, &name), &[])
                .resolve(context)
                .identity()
                .is_none()
            {
                problems.push(PrivilegeProblem::MissingSchema(schema.clone()));
                continue;
            }

            self.expand_schema(schema, kind, context);
        }
    }

    fn expand_schema(&mut self, schema: &str, kind: ObjectKind, context: &impl ParseContext) {
        let names = match kind {
            ObjectKind::TABLE => context.schema_privilege_targets(schema),
            ObjectKind::SEQUENCE => return self.expand_sequences(schema, context),
            _ => {
                for identity in context.schema_routine_targets(schema) {
                    if OwnershipIdentity::accepts_owner_kind(kind, identity.kind()) {
                        self.insert(identity);
                    }
                }
                return;
            }
        };
        for name in names {
            if !name
                .schema()
                .is_some_and(|part| part.canonical().as_str() == schema)
            {
                continue;
            }
            if let Some(identity) = ObjectPrivilegeChange::relation_target(&name, context)
                && identity.kind() != ObjectKind::SEQUENCE
            {
                self.insert(identity);
            }
        }
    }
    fn expand_sequences(&mut self, schema: &str, context: &impl ParseContext) {
        for edge in context.registered_dependents(&DependencyIdentity::Schema(schema.to_owned())) {
            if let DependencyIdentity::Sequence(id) = edge.dependent()
                && edge.kind() == DependencyKind::Normal
                && let Some((key, _)) = context.get_sequence_by_id(*id)
                && key
                    .schema()
                    .is_some_and(|part| part.canonical().as_str() == schema)
            {
                self.insert(OwnershipIdentity::named(ObjectKind::SEQUENCE, key));
            }
        }
    }
}

#[cfg(test)]
mod routine_privileges {
    use crate::{
        context::{OwnershipInfoRead, ParseContext},
        names::FullName,
        test_helpers::schema_creation::{apply, child, postgres},
    };

    #[test]
    fn grants_reach_only_live_overloads_of_the_requested_kind_and_schema() -> testresult::TestResult
    {
        let parent = postgres(
            "CREATE SCHEMA app;
            CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 1';
            CREATE FUNCTION app.f(text) RETURNS integer LANGUAGE sql AS 'SELECT 2';
            CREATE FUNCTION app.f() RETURNS integer LANGUAGE sql AS 'SELECT 3';
            CREATE FUNCTION app.g() RETURNS integer LANGUAGE sql AS 'SELECT 4';
            CREATE PROCEDURE app.p() LANGUAGE sql AS 'SELECT 1';
            CREATE FUNCTION public.f() RETURNS integer LANGUAGE sql AS 'SELECT 5';",
        )?
        .freeze();
        let granted = apply(
            child(parent.clone()),
            "CREATE OR REPLACE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT 6';
            DROP FUNCTION app.f(text), app.f();
            CREATE FUNCTION app.f(text) RETURNS integer LANGUAGE sql AS 'SELECT 7';
            GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA app TO PUBLIC;",
        )?;
        assert!(granted.problems().is_empty(), "{:?}", granted.problems());
        for (schema, name, count, grants) in [
            ("app", "f", 2, 1),
            ("app", "g", 1, 1),
            ("app", "p", 1, 0),
            ("public", "f", 1, 0),
        ] {
            let key = FullName::with_schema(schema, name);
            let definitions = granted.routine_definitions(&key);
            assert_eq!(definitions.len(), count);
            for definition in definitions {
                assert_eq!(definition.privilege_declarations().len(), grants);
            }
            assert!(
                parent
                    .routine_definitions(&key)
                    .iter()
                    .all(|definition| definition.privilege_declarations().is_empty())
            );
        }
        assert_eq!(
            parent
                .routine_definitions(&FullName::with_schema("app", "f"))
                .len(),
            3
        );
        Ok(())
    }
}

#[cfg(test)]
mod sequence_privileges {
    use crate::context::ParseContext;
    use crate::sem::privileges::ResolvedTargets;
    use crate::{
        ast::ObjectKind,
        names::FullName,
        sem::OwnershipIdentity,
        test_helpers::{
            schema_creation::{apply, child},
            serial,
        },
    };
    #[test]
    fn schema_targets_follow_generated_sequence_moves_and_name_reuse() -> testresult::TestResult {
        let parent = apply(
            serial::context(),
            "CREATE SCHEMA dst; CREATE TABLE public.items(id serial);",
        )?
        .freeze();
        let moved = apply(
            child(parent.clone()),
            "ALTER TABLE public.items SET SCHEMA dst; CREATE SEQUENCE public.items_id_seq;",
        )?;
        assert!(moved.problems().is_empty(), "{:?}", moved.problems());
        for schema in ["dst", "public"] {
            let mut targets = ResolvedTargets::default();
            targets.expand_schema(schema, ObjectKind::SEQUENCE, &moved);
            assert_eq!(
                targets.0,
                vec![OwnershipIdentity::named(
                    ObjectKind::SEQUENCE,
                    &FullName::with_schema(schema, "items_id_seq")
                )]
            );
        }
        let mut targets = ResolvedTargets::default();
        targets.expand_schema("dst", ObjectKind::SEQUENCE, &child(parent));
        assert!(targets.0.is_empty());
        Ok(())
    }
}

/// Validated role membership declaration, retained on each granted role.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RoleMembershipDeclaration {
    operation: PrivilegeOperation,
    roles: Vec<String>,
    members: Vec<PrivilegeRole>,
    grantor: Option<PrivilegeRole>,
    options: Vec<(String, bool)>,
    problems: Vec<PrivilegeProblem>,
}

impl RoleMembershipDeclaration {
    /// Failures recorded independently of diagnostic delivery.
    #[must_use]
    pub fn problems(&self) -> &[PrivilegeProblem] {
        &self.problems
    }

    /// Whether the whole declaration may update the catalog.
    #[must_use]
    pub const fn is_applicable(&self) -> bool {
        self.problems.is_empty()
    }

    /// The retained operation.
    #[must_use]
    pub const fn operation(&self) -> &PrivilegeOperation {
        &self.operation
    }

    /// The retained roles.
    #[must_use]
    pub fn roles(&self) -> &[String] {
        &self.roles
    }

    /// The retained members.
    #[must_use]
    pub fn members(&self) -> &[PrivilegeRole] {
        &self.members
    }

    /// The retained grantor.
    #[must_use]
    pub const fn grantor(&self) -> Option<&PrivilegeRole> {
        self.grantor.as_ref()
    }

    /// The retained options.
    #[must_use]
    pub fn options(&self) -> &[(String, bool)] {
        &self.options
    }
}

impl RoleMembershipDeclaration {
    pub(crate) fn analyze(
        ast: &RoleMembership,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut problems = Vec::new();
        let mut roles = Vec::new();
        for role in ast.roles() {
            let name = role.name();
            if !role.columns().is_empty() {
                problems.push(PrivilegeProblem::GrantedRoleColumns(name.to_owned()));
            }
            if context.role_by_name(name).is_none() {
                problems.push(PrivilegeProblem::MissingRole(name.to_owned()));
            }
            if !roles.iter().any(|role| role == name) {
                roles.push(name.to_owned());
            }
        }
        let members = ast
            .members()
            .iter()
            .map(|role| PrivilegeRole::resolve(role, false, context, &mut problems))
            .collect();
        let grantor = ast
            .grantor()
            .map(|role| PrivilegeRole::resolve(role, false, context, &mut problems));
        let version = postgres_major(context);
        let mut options = Vec::new();
        for option in ast.options() {
            let name = option.name();
            if !matches!(name, "admin" | "inherit" | "set")
                || (version.is_some_and(|version| version < 16)
                    && (name != "admin"
                        || option.uses_explicit_boolean()
                        || (ast.is_grant() && !option.value())))
                || options.iter().any(|(existing, _)| existing == name)
            {
                problems.push(PrivilegeProblem::MembershipOption(name.to_owned()));
            }
            options.push((name.to_owned(), option.value()));
        }
        report(context, &problems)?;
        Ok(Self {
            operation: ast.action().into(),
            roles,
            members,
            grantor,
            options,
            problems,
        })
    }
}
