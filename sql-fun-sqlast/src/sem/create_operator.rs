//! PostgreSQL operator declaration analysis.

mod alter;
mod drop;

pub use self::{
    alter::AlterOperator,
    drop::{CascadeRemoval, CascadeTarget, DropOperator, DropOperatorTarget},
};

use crate::{
    StringSpan, ast,
    ast::{Literal, ObjectKind, OperatorOption, OperatorOptionValue},
    catalog_objects::Operator,
    context::ParseContext,
    names::{FullName, OperatorName, SchemaName},
    sem::{
        AnalysisError, AnalysisProblem, ExactFunction, OperatorKind, OperatorLookupService,
        OwnershipIdentity, SemanticVisitor, TypeReference, operators::OperatorDependents,
        search_path::expand_operator_search_path,
    },
};

/// Identity of one operator declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OperatorId(u64);

impl OperatorId {
    pub(crate) fn allocate() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("operator identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(id) => return Self(id),
                Err(observed) => current = observed,
            }
        }
    }
}

/// Exact PostgreSQL operator signature in its creation namespace.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct OperatorIdentity {
    name: OperatorName,
    left: Option<TypeReference>,
    right: TypeReference,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<OperatorId>,
}

impl PartialEq for OperatorIdentity {
    fn eq(&self, other: &Self) -> bool {
        // Signature indexes compare names and operand types; dependency edges use `id`.
        self.name == other.name && self.left == other.left && self.right == other.right
    }
}

impl Eq for OperatorIdentity {}

impl std::hash::Hash for OperatorIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&(&self.name, &self.left, &self.right), state);
    }
}

/// Borrowed operand types of an exact PostgreSQL operator overload.
pub struct OperatorOperands<'a>(Option<&'a TypeReference>, &'a TypeReference);

impl<'a> OperatorOperands<'a> {
    /// The left operand type, absent for prefix operators.
    pub const fn left(&self) -> Option<&'a TypeReference> {
        self.0
    }

    /// The right operand type.
    pub const fn right(&self) -> &'a TypeReference {
        self.1
    }
}

impl OperatorIdentity {
    pub(crate) fn resolve_binary(
        name: &OperatorName,
        left: &TypeReference,
        right: &TypeReference,
        context: &impl ParseContext,
    ) -> Option<(Self, TypeReference)> {
        let (identity, result) = Self::resolve(name, Some(left), right, context)?;
        Some((identity, result.clone()))
    }

    pub(crate) fn resolve<'a>(
        name: &OperatorName,
        left: Option<&TypeReference>,
        right: &TypeReference,
        context: &'a impl ParseContext,
    ) -> Option<(Self, &'a TypeReference)> {
        OperatorLookupService::new(context).exact(name, left, right)
    }

    /// The qualified operator name.
    pub const fn name(&self) -> &OperatorName {
        &self.name
    }

    /// The exact operand types, with no left operand for prefix operators.
    pub const fn operands(&self) -> OperatorOperands<'_> {
        OperatorOperands(self.left.as_ref(), &self.right)
    }

    pub(crate) const fn kind(&self) -> OperatorKind {
        if self.binary() {
            OperatorKind::Binary
        } else {
            OperatorKind::RightUnary
        }
    }

    pub(crate) const fn binary(&self) -> bool {
        self.left.is_some()
    }

    fn arguments(&self) -> Vec<Option<TypeReference>> {
        self.left
            .iter()
            .chain([&self.right])
            .cloned()
            .map(Some)
            .collect()
    }

    pub(crate) fn builtin_signature(
        name: &str,
        left: Option<TypeReference>,
        right: TypeReference,
    ) -> Self {
        Self::from_signature(
            OperatorName::from_parts(Some("pg_catalog"), name),
            left,
            right,
        )
    }

    pub(crate) const fn from_signature(
        name: OperatorName,
        left: Option<TypeReference>,
        right: TypeReference,
    ) -> Self {
        Self {
            name,
            left,
            right,
            id: None,
        }
    }

    pub(crate) fn builtin_settings<'a>(
        &self,
        lookup: impl FnOnce(&Self) -> Option<&'a Operator>,
    ) -> Option<&'a OperatorLinks> {
        lookup(self)?.settings_for(self)
    }

    pub(crate) fn exact_declaration(&self, group: &Operator) -> Option<Operator> {
        group.exact_declaration(self)
    }

    pub(crate) fn extension_member(&self) -> Option<OwnershipIdentity> {
        let name = self.name.full_name()?;
        Some(OwnershipIdentity::with_arguments(
            ObjectKind::OPERATOR,
            &name,
            &[self.left.clone(), Some(self.right.clone())],
        ))
    }

    pub(crate) fn exists_in<'a>(&self, lookup: impl FnOnce(&Self) -> Option<&'a Operator>) -> bool {
        lookup(self).is_some_and(|definition| {
            definition.has_operands(self.left.as_ref(), Some(&self.right))
        })
    }

    /// Construct an identity from the qualified name and types of a bound overload.
    pub fn bound(name: &OperatorName, left: Option<&TypeReference>, right: &TypeReference) -> Self {
        Self {
            name: name.clone(),
            left: left.cloned(),
            right: right.clone(),
            id: None,
        }
    }

    pub(crate) const fn id(&self) -> Option<OperatorId> {
        self.id
    }

    pub(crate) fn bind_in(mut self, context: &impl ParseContext) -> Self {
        if self.id.is_none() {
            self.id = context.operator_id(&self);
        }
        self
    }

    pub(crate) const fn with_id(mut self, id: Option<OperatorId>) -> Self {
        self.id = id;
        self
    }

    pub(crate) fn renamed(&self, name: &OperatorName) -> Self {
        let mut identity = self.clone();
        identity.name = name.clone();
        identity
    }

    pub(crate) fn dependents<'a>(
        &self,
        definition: &'a Operator,
    ) -> Option<&'a OperatorDependents> {
        definition.dependents_for(self)
    }

    pub(crate) fn update_dependent(
        &self,
        definition: &mut Operator,
        target: &CascadeTarget,
        removal: Option<&dyn CascadeRemoval>,
    ) {
        definition.update_dependent(self, target, removal);
    }

    pub(crate) fn remove_from(&self, definition: &mut Operator) {
        definition.remove_identity(self);
    }

    pub(crate) fn result_type<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Option<&'a TypeReference> {
        let definition = context.get_operator_op(&self.name, self.kind())?;
        definition
            .catalog_match(&self.name, self.left.as_ref(), &self.right, context)
            .map(|(_, result)| result)
    }

    fn related(&self, name: OperatorName, commutator: bool) -> Self {
        if commutator {
            Self {
                name,
                left: Some(self.right.clone()),
                right: self.left.clone().unwrap_or_else(|| self.right.clone()),
                id: None,
            }
        } else {
            Self {
                name,
                left: self.left.clone(),
                right: self.right.clone(),
                id: None,
            }
        }
    }
}

// Written names are planner metadata and carry no SQL routine binding.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
/// Retained planner estimator, without an inferred routine binding.
pub enum EstimatorSetting {
    /// Identifier components as supplied by the declaration.
    Written(Vec<String>),
    /// Catalog name and argument count.
    Builtin(FullName, usize),
}

impl EstimatorSetting {
    fn written(parts: &[String]) -> Self {
        Self::Written(parts.to_vec())
    }

    const fn builtin(name: FullName, arity: usize) -> Self {
        Self::Builtin(name, arity)
    }
}

/// Operator settings retained for subsequent declarations, including links to shells.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OperatorSettings<T> {
    commutator: Option<T>,
    commutator_known: bool,
    negator: Option<T>,
    negator_known: bool,
    // Outer None marks older catalogs that omit the setting entirely.
    restriction: Option<Option<EstimatorSetting>>,
    join: Option<Option<EstimatorSetting>>,
    hashes: bool,
    merges: bool,
    flags_and_links_known: bool,
}

/// Catalog settings whose operator references use stable declaration IDs.
pub type OperatorLinks = OperatorSettings<OperatorId>;

impl<T> Default for OperatorSettings<T> {
    fn default() -> Self {
        Self {
            commutator: None,
            commutator_known: false,
            negator: None,
            negator_known: false,
            restriction: None,
            join: None,
            hashes: false,
            merges: false,
            flags_and_links_known: false,
        }
    }
}

impl<T: Copy + PartialEq> OperatorSettings<T> {
    /// Known commutator setting, including explicit absence.
    #[must_use]
    pub const fn commutator(&self) -> Option<&Option<T>> {
        if self.commutator_known {
            Some(&self.commutator)
        } else {
            None
        }
    }

    /// Known negator setting, including explicit absence.
    #[must_use]
    pub const fn negator(&self) -> Option<&Option<T>> {
        if self.negator_known {
            Some(&self.negator)
        } else {
            None
        }
    }

    /// Whether the operator supports hash joins, when recorded.
    #[must_use]
    pub const fn hashes(&self) -> Option<bool> {
        if self.flags_and_links_known {
            Some(self.hashes)
        } else {
            None
        }
    }

    /// Whether the operator supports merge joins, when recorded.
    #[must_use]
    pub const fn merges(&self) -> Option<bool> {
        if self.flags_and_links_known {
            Some(self.merges)
        } else {
            None
        }
    }

    /// Restriction estimator, distinguishing unknown from unset.
    #[must_use]
    pub const fn restriction_estimator(&self) -> Option<&Option<EstimatorSetting>> {
        self.restriction.as_ref()
    }

    /// Join estimator, distinguishing unknown from unset.
    #[must_use]
    pub const fn join_estimator(&self) -> Option<&Option<EstimatorSetting>> {
        self.join.as_ref()
    }

    pub(crate) fn new(
        restriction: Option<(FullName, usize)>,
        join: Option<(FullName, usize)>,
        commutator: Option<Option<T>>,
        negator: Option<Option<T>>,
        hashes: bool,
        merges: bool,
    ) -> Self {
        Self {
            restriction: Some(
                restriction.map(|(name, arity)| EstimatorSetting::builtin(name, arity)),
            ),
            join: Some(join.map(|(name, arity)| EstimatorSetting::builtin(name, arity))),
            commutator_known: commutator.is_some(),
            commutator: commutator.flatten(),
            negator_known: negator.is_some(),
            negator: negator.flatten(),
            hashes,
            merges,
            flags_and_links_known: true,
        }
    }

    /// Whether the declaration is its own commutator. The inner optional
    /// value distinguishes a missing link from a link to another operator.
    #[must_use]
    pub fn self_commutation(&self, identity: T) -> Option<Option<bool>> {
        if self.commutator_known {
            Some(self.commutator.map(|target| target == identity))
        } else {
            None
        }
    }

    pub(crate) const fn target(&self, commutator: bool) -> Option<T> {
        if commutator {
            self.commutator
        } else {
            self.negator
        }
    }

    pub(crate) fn without_target(mut self, identity: T) -> Self {
        for link in [&mut self.commutator, &mut self.negator] {
            if *link == Some(identity) {
                *link = None;
            }
        }
        self
    }

    pub(crate) const fn with_reciprocal(mut self, commutator: bool, identity: T) -> Self {
        let link = if commutator {
            self.commutator_known = true;
            &mut self.commutator
        } else {
            self.negator_known = true;
            &mut self.negator
        };
        if link.is_none() {
            *link = Some(identity);
        }
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) enum PendingOperatorLink {
    Bound(OperatorId),
    Reserve(Box<OperatorIdentity>),
}

impl OperatorSettings<PendingOperatorLink> {
    pub(crate) fn bind(
        &self,
        mut resolve: impl FnMut(&PendingOperatorLink) -> OperatorId,
    ) -> OperatorLinks {
        OperatorLinks {
            commutator: self.commutator.as_ref().map(&mut resolve),
            commutator_known: self.commutator_known,
            negator: self.negator.as_ref().map(resolve),
            negator_known: self.negator_known,
            restriction: self.restriction.clone(),
            join: self.join.clone(),
            hashes: self.hashes,
            merges: self.merges,
            flags_and_links_known: self.flags_and_links_known,
        }
    }
}

/// An analyzed CREATE OPERATOR declaration.
#[derive(Clone, Debug)]
pub struct CreateOperator {
    identity: Option<OperatorIdentity>,
    implementation: Option<ExactFunction>,
    links: OperatorSettings<PendingOperatorLink>,
    applicable: bool,
}

impl CreateOperator {
    /// Whether the declaration can be published in the analysis catalog.
    pub const fn applicable(&self) -> bool {
        self.applicable
    }

    pub(crate) const fn identity(&self) -> Option<&OperatorIdentity> {
        self.identity.as_ref()
    }

    pub(crate) const fn implementation(&self) -> Option<&ExactFunction> {
        self.implementation.as_ref()
    }

    pub(crate) fn declared_type_references(&self) -> impl Iterator<Item = &TypeReference> {
        let operands = self.identity.as_ref().map(OperatorIdentity::operands);
        let result = match &self.implementation {
            Some(function) => function.overload().ret_type().as_ref(),
            None => None,
        };
        operands
            .into_iter()
            .flat_map(|operands| operands.left().into_iter().chain([operands.right()]))
            .chain(result)
    }

    pub(crate) const fn links(&self) -> &OperatorSettings<PendingOperatorLink> {
        &self.links
    }

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(identity) = &self.identity {
            for operand in identity.left.iter().chain([&identity.right]) {
                visitor.schema_type(operand)?;
            }
        }
        if let Some(function) = &self.implementation {
            visitor.schema_function(function.name())?;
        }
        Ok(())
    }

    pub(crate) fn analyze(
        ast: &ast::CreateOperator,
        context: &mut impl ParseContext,
    ) -> Result<Self, AnalysisError> {
        let mut analysis = Declaration {
            context,
            applicable: true,
        };
        let identity = analysis.identity(ast)?;
        let function = option(ast, &["function", "procedure"]);
        let implementation = if let Some(function) = function {
            if let Some(identity) = &identity {
                analysis.function(function, &identity.arguments())?
            } else {
                None
            }
        } else {
            analysis.reject("an implementation function is required", None)?;
            None
        };
        let restriction = analysis.planner_name(option(ast, &["restrict"]))?;
        let join = analysis.planner_name(option(ast, &["join"]))?;
        let mut links = analysis.attributes(
            ast,
            identity.as_ref(),
            implementation.as_ref(),
            option(ast, &["join"]).is_some(),
        )?;
        links.restriction = Some(restriction);
        links.join = Some(join);
        Ok(Self {
            identity,
            implementation,
            links,
            applicable: analysis.applicable,
        })
    }
}

fn option<'a>(ast: &'a ast::CreateOperator, keys: &[&str]) -> Option<&'a OperatorOption> {
    ast.options()
        .iter()
        .rfind(|option| keys.contains(&option.key()))
}

fn builtin(name: &str) -> TypeReference {
    TypeReference::from_master_type_name(name)
}

struct Declaration<'a, C> {
    context: &'a mut C,
    applicable: bool,
}

impl<C: ParseContext> Declaration<'_, C> {
    fn reject(&mut self, message: &str, span: Option<StringSpan>) -> Result<(), AnalysisError> {
        self.applicable = false;
        self.context
            .report_analysis_problem(AnalysisProblem::InvalidOperatorDeclaration(
                message.to_owned(),
                span.as_ref().map(Into::into),
            ))
    }

    fn identity(
        &mut self,
        ast: &ast::CreateOperator,
    ) -> Result<Option<OperatorIdentity>, AnalysisError> {
        let name = match OperatorName::from_ast_name(ast.name()) {
            Ok(name) => name.full_name(),
            Err(problem) => {
                problem.report_problem_to(self.context)?;
                self.applicable = false;
                None
            }
        };
        let name = if let Some(name) = name {
            if !ast::valid_operator_token(name.name().as_str()) {
                self.reject(
                    "the declaration requires a valid PostgreSQL operator name",
                    None,
                )?;
                return Ok(None);
            }
            self.creation_name(&name, None)?
        } else {
            None
        };
        let left_option = option(ast, &["leftarg"]);
        let left = self.operand(left_option)?;
        let right = self.operand(option(ast, &["rightarg"]))?;
        let identity = if left_option.is_none() || left.is_some() {
            name.zip(right).map(|(name, right)| OperatorIdentity {
                name: OperatorName::from_full_name(&name),
                left,
                right,
                id: None,
            })
        } else {
            None
        };
        if option(ast, &["rightarg"]).is_none() {
            self.reject("a right operand type is required", None)?;
        }
        Ok(identity)
    }

    fn attributes(
        &mut self,
        ast: &ast::CreateOperator,
        identity: Option<&OperatorIdentity>,
        implementation: Option<&ExactFunction>,
        has_join: bool,
    ) -> Result<OperatorSettings<PendingOperatorLink>, AnalysisError> {
        let hashes = self.flag(ast, &["hashes"])?;
        let merges = self.flag(ast, &["merges", "sort1", "sort2", "ltcmp", "gtcmp"])?;
        let mut links = OperatorSettings {
            hashes,
            merges,
            flags_and_links_known: true,
            commutator_known: true,
            negator_known: true,
            ..Default::default()
        };
        if let Some(identity) = identity {
            self.validate_links(ast, identity, implementation, has_join, &mut links)?;
        }
        if let Some(function) = implementation {
            self.validate_implementation(ast, function, has_join, &links)?;
        }
        Ok(links)
    }

    fn validate_links(
        &mut self,
        ast: &ast::CreateOperator,
        identity: &OperatorIdentity,
        implementation: Option<&ExactFunction>,
        has_join: bool,
        links: &mut OperatorSettings<PendingOperatorLink>,
    ) -> Result<(), AnalysisError> {
        let commutator = option(ast, &["commutator"]);
        let negator = option(ast, &["negator"]);
        if identity.result_type(self.context).is_some() {
            self.reject("this operator signature is already defined", None)?;
        }
        let result = if let Some(function) = implementation {
            function.overload().ret_type().as_ref()
        } else {
            None
        };
        links.commutator = self.validated_link(identity, result, commutator, true)?;
        links.negator = self.validated_link(identity, result, negator, false)?;
        if !identity.binary() && (commutator.is_some() || has_join || links.hashes || links.merges)
        {
            self.reject(
                "only binary operators may specify a commutator, JOIN, HASHES, or MERGES",
                None,
            )?;
        }
        Ok(())
    }

    fn validate_implementation(
        &mut self,
        ast: &ast::CreateOperator,
        function: &ExactFunction,
        has_join: bool,
        links: &OperatorSettings<PendingOperatorLink>,
    ) -> Result<(), AnalysisError> {
        let result = function.overload().ret_type().as_ref();
        if self
            .context
            .function_returns_set(function.name(), function.overload())
            && let Some(option) = option(ast, &["function", "procedure"])
        {
            self.reject(
                "analysis of operators implemented by set-returning functions is unsupported",
                option.location(),
            )?;
        }
        if result.is_none() {
            self.reject(
                "the implementation function must have a resolved return type",
                None,
            )?;
        }
        if result.is_none_or(|ty| !ty.same_catalog_type(&builtin("bool"), self.context))
            && (links.negator.is_some()
                || option(ast, &["restrict"]).is_some()
                || has_join
                || links.hashes
                || links.merges)
        {
            self.reject(
                "only boolean operators may specify a negator, estimator, HASHES, or MERGES",
                None,
            )?;
        }
        Ok(())
    }

    fn creation_name(
        &mut self,
        name: &FullName,
        span: Option<StringSpan>,
    ) -> Result<Option<FullName>, AnalysisError> {
        let exists = |schema: &SchemaName| {
            matches!(
                schema.as_str(),
                "public" | "pg_catalog" | "information_schema"
            ) || self.context.schema_definition(schema.as_str()).is_some()
        };
        if let Some(schema) = name.schema() {
            if exists(schema) {
                return Ok(Some(name.clone()));
            }
            self.reject(&format!("schema {schema} does not exist"), span)?;
        } else if let Some(schema) = self
            .context
            .get_search_path()
            .iter()
            .find(|schema| exists(schema))
        {
            return Ok(Some(name.replace_schema(schema)));
        } else {
            self.reject("no existing schema selected for operator creation", span)?;
        }
        Ok(None)
    }

    fn operand(
        &mut self,
        option: Option<&OperatorOption>,
    ) -> Result<Option<TypeReference>, AnalysisError> {
        let Some(option) = option else {
            return Ok(None);
        };
        if let Some(OperatorOptionValue::Type(name)) = option.value()
            && !name.set_of()
            && let Some(reference) = self
                .context
                .resolve_bound_type(&TypeReference::from_ast(name)?)
        {
            return Ok(Some(reference));
        }
        self.reject(
            &format!("{} requires an existing operand type", option.key()),
            option.location(),
        )?;

        Ok(None)
    }

    fn function(
        &mut self,
        option: &OperatorOption,
        signature: &[Option<TypeReference>],
    ) -> Result<Option<ExactFunction>, AnalysisError> {
        let name = if let Some(name) = option.name() {
            match name.parts() {
                [name] => Some(FullName::from_local_name(name)),
                [schema, name] => Some(FullName::with_schema(schema, name)),
                _ => None,
            }
        } else {
            None
        };
        if let Some(name) = name
            && let Some(function) = self.context.find_exact_function(&name, signature)
            && !self.context.is_aggregate_impl(function.name())
        {
            return Ok(Some(function));
        }
        self.reject(
            &format!(
                "{} requires a unique function with the exact input signature",
                option.key()
            ),
            option.location(),
        )?;
        Ok(None)
    }

    fn planner_name(
        &mut self,
        option: Option<&OperatorOption>,
    ) -> Result<Option<EstimatorSetting>, AnalysisError> {
        let Some(option) = option else {
            return Ok(None);
        };
        if let Some(name) = option.name()
            && matches!(name.parts(), [_] | [_, _] | [_, _, _])
        {
            return Ok(Some(EstimatorSetting::written(name.parts())));
        }
        self.reject(
            "operator attribute requires a function name",
            option.location(),
        )?;
        Ok(None)
    }

    fn flag(&mut self, ast: &ast::CreateOperator, keys: &[&str]) -> Result<bool, AnalysisError> {
        let Some(option) = option(ast, keys) else {
            return Ok(false);
        };
        self.flag_value(option)
    }

    fn flag_value(&mut self, option: &OperatorOption) -> Result<bool, AnalysisError> {
        match option.value() {
            _ if !matches!(option.key(), "hashes" | "merges") => Ok(true),
            None => Ok(true),
            Some(OperatorOptionValue::Literal(Literal::Boolean(value))) => Ok(*value),
            Some(OperatorOptionValue::Literal(Literal::Integer(value @ (0 | 1)))) => {
                Ok(*value == 1)
            }
            Some(OperatorOptionValue::Literal(
                Literal::String(value) | Literal::Keyword(value),
            )) if ["true", "on"]
                .iter()
                .any(|expected| value.eq_ignore_ascii_case(expected)) =>
            {
                Ok(true)
            }
            Some(OperatorOptionValue::Literal(
                Literal::String(value) | Literal::Keyword(value),
            )) if ["false", "off"]
                .iter()
                .any(|expected| value.eq_ignore_ascii_case(expected)) =>
            {
                Ok(false)
            }
            _ => {
                self.reject(
                    &format!("{} requires a boolean value", option.key()),
                    option.location(),
                )?;
                Ok(false)
            }
        }
    }

    fn validated_link(
        &mut self,
        identity: &OperatorIdentity,
        result: Option<&TypeReference>,
        option: Option<&OperatorOption>,
        commutator: bool,
    ) -> Result<Option<PendingOperatorLink>, AnalysisError> {
        let requested = self.link(identity, option, commutator)?;
        let inherited = match self.context.operator_links(identity) {
            Some(links) => links.target(commutator),
            None => None,
        };
        let location = match option {
            Some(option) => option.location(),
            None => None,
        };
        if let (Some(requested), Some(inherited)) = (&requested, inherited)
            && self.context.operator_id(requested) != Some(inherited)
        {
            self.reject(
                "cannot replace an existing operator shell relationship",
                location,
            )?;
        }
        if let Some(id) = inherited {
            if let Some(target) = self.context.operator_by_id(id) {
                self.validate_relationship(identity, result, &target, commutator, location)?;
            }
            return Ok(Some(PendingOperatorLink::Bound(id)));
        }
        let Some(target) = requested else {
            return Ok(None);
        };
        self.validate_relationship(identity, result, &target, commutator, location)?;
        Ok(Some(match self.context.operator_id(&target) {
            Some(id) => PendingOperatorLink::Bound(id),
            None => PendingOperatorLink::Reserve(Box::new(target)),
        }))
    }

    fn validate_relationship(
        &mut self,
        identity: &OperatorIdentity,
        result: Option<&TypeReference>,
        target: &OperatorIdentity,
        commutator: bool,
        location: Option<StringSpan>,
    ) -> Result<(), AnalysisError> {
        if let Some(links) = self.context.operator_links(target)
            && let Some(reciprocal) = links.target(commutator)
            && Some(reciprocal) != self.context.operator_id(identity)
        {
            self.reject(
                "the referenced operator already has a different reciprocal relationship",
                location,
            )?;
        }
        if let (Some(result), Some(other_result)) = (result, target.result_type(self.context))
            && result != other_result
        {
            self.reject("related operators must have the same return type", location)?;
        }
        Ok(())
    }

    fn link(
        &mut self,
        identity: &OperatorIdentity,
        option: Option<&OperatorOption>,
        commutator: bool,
    ) -> Result<Option<OperatorIdentity>, AnalysisError> {
        let Some(option) = option else {
            return Ok(None);
        };
        let name = if let Some(name) = option.name()
            && let Ok(name) = OperatorName::from_ast_name(&name)
        {
            name
        } else {
            self.reject("expected a valid operator name", option.location())?;
            return Ok(None);
        };
        let related = expand_operator_search_path(self.context, &name, |name| {
            let related = identity.related(name.clone(), commutator);
            if &related == identity
                || related.result_type(self.context).is_some()
                || self.context.operator_links(&related).is_some()
            {
                Some(related)
            } else {
                None
            }
        });
        let related = if let Some(related) = related {
            related
        } else {
            let Some(name) = name.full_name() else {
                return Ok(None);
            };
            if !ast::valid_operator_token(name.name().as_str()) {
                self.reject("the referenced operator name is invalid", option.location())?;
                return Ok(None);
            }
            let Some(name) = self.creation_name(&name, option.location())? else {
                return Ok(None);
            };
            identity.related(OperatorName::from_full_name(&name), commutator)
        };

        if !commutator && &related == identity {
            self.reject("an operator cannot be its own negator", option.location())?;
        }
        Ok(Some(related))
    }
}

#[cfg(test)]
mod test_operator_declarations {
    use crate::{
        context::{OperatorInfoRead, ParseContext},
        names::OperatorName,
        sem::{OperatorIdentity, OperatorKind, PgBuiltInType, SemAst},
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };

    #[test]
    fn completes_shell_and_preserves_other_overloads_across_layers() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE FUNCTION iop(integer, integer) RETURNS integer LANGUAGE sql STRICT AS 'SELECT $1'",
            "CREATE FUNCTION top(text, text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
            "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR='@#@#')",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let shell = OperatorIdentity {
            name: OperatorName::from_parts(Some("public"), "@#@#"),
            left: Some(PgBuiltInType::int4()),
            right: PgBuiltInType::int4(),
            id: None,
        };
        assert!(context.operator_links(&shell).is_some());
        assert!(
            context
                .get_operator_op(shell.name(), OperatorKind::Binary)
                .is_none()
        );
        let base = context.freeze();
        let mut context = schema_layer(std::path::Path::new("operators.sql"), &base);
        for sql in [
            "CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, PROCEDURE=iop)",
            "CREATE OPERATOR %% (LEFTARG=text, RIGHTARG=text, FUNCTION=top)",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(
            context
                .get_operator_op(shell.name(), OperatorKind::Binary)
                .is_some()
        );
        assert_eq!(
            context
                .operator_by_id(
                    context
                        .operator_links(&shell)
                        .unwrap()
                        .target(true)
                        .unwrap()
                )
                .unwrap()
                .name(),
            &OperatorName::from_parts(Some("public"), "%%")
        );
        assert!(
            base.get_operator_op(shell.name(), OperatorKind::Binary)
                .is_none()
        );
        let name = OperatorName::from_parts(Some("public"), "%%");
        let Some(overloads) = context
            .get_operator_op(&name, OperatorKind::Binary)
            .expect("expected installed operator")
            .test_binary_declarations()
        else {
            panic!("expected binary operator");
        };
        assert_eq!(overloads.len(), 2);
        assert!(
            overloads.iter().any(|overload| overload.is_strict()
                && overload.get_return_type() == &PgBuiltInType::int4())
        );
        assert!(overloads.iter().any(|overload| !overload.is_strict()
            && overload.get_return_type() == &PgBuiltInType::text()));
        Ok(())
    }

    #[rstest::rstest]
    #[case(
        "CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR='!!!')"
    )]
    #[case("CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, FUNCTION=top)")]
    #[case(
        "CREATE OPERATOR @#@# (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR='@#@#')"
    )]
    fn rejects_inconsistent_shell_completion(#[case] sql: &str) -> testresult::TestResult {
        let mut context = ownership_context();
        for setup in [
            "CREATE FUNCTION iop(integer, integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE FUNCTION top(integer, integer) RETURNS text LANGUAGE sql AS 'SELECT $1::text'",
            "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=iop, COMMUTATOR='@#@#')",
        ] {
            context = apply_ownership_sql(context, setup)?.into_context();
        }
        let result = apply_ownership_sql(context, sql)?;
        let SemAst::CreateOperator(statement) = result.ast() else {
            panic!("expected analyzed operator declaration");
        };
        assert!(!statement.applicable());
        let shell = OperatorIdentity {
            name: OperatorName::from_parts(Some("public"), "@#@#"),
            left: Some(PgBuiltInType::int4()),
            right: PgBuiltInType::int4(),
            id: None,
        };
        assert!(
            result
                .context()
                .get_operator_op(shell.name(), OperatorKind::Binary)
                .is_none()
        );
        assert_eq!(
            result
                .context()
                .operator_by_id(
                    result
                        .context()
                        .operator_links(&shell)
                        .unwrap()
                        .target(true)
                        .unwrap()
                )
                .unwrap()
                .name(),
            &OperatorName::from_parts(Some("public"), "%%")
        );
        Ok(())
    }

    #[test]
    fn invalid_implementation_does_not_publish_operator_or_shell() -> testresult::TestResult {
        let result = apply_ownership_sql(
            ownership_context(),
            "CREATE OPERATOR %% (LEFTARG=integer, RIGHTARG=integer, FUNCTION=missing, COMMUTATOR='@#@#')",
        )?;
        let SemAst::CreateOperator(statement) = result.ast() else {
            panic!("expected analyzed operator declaration");
        };
        assert!(!statement.applicable());
        let context = result.into_context();
        assert_eq!(context.problems()[0].code(), "invalid_operator_declaration");
        let shell = OperatorIdentity {
            name: OperatorName::from_parts(Some("public"), "@#@#"),
            left: Some(PgBuiltInType::int4()),
            right: PgBuiltInType::int4(),
            id: None,
        };
        assert!(context.operator_links(&shell).is_none());
        assert!(
            context
                .get_operator_op(
                    &OperatorName::from_parts(Some("public"), "%%"),
                    OperatorKind::Binary
                )
                .is_none()
        );
        Ok(())
    }
}
