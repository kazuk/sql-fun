use crate::catalog_objects::Type;
use crate::{
    ast::{
        AlterEnum, EnumChange, EnumPosition, EnumType as AstEnumType, EnumValueAddition,
        EnumValueRename,
    },
    names::{FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, AstAndContextPair, ObjectPrivilegeDeclaration,
        OwnerSpecification, ParseContext, SemAst, SourcePathWithSpan, TypeReference,
    },
};

/// Analyzed CREATE TYPE AS ENUM statement.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CreateEnum {
    #[serde(skip)]
    owner: Option<OwnerSpecification>,
    type_ref: TypeReference,
    values: Vec<EnumValueDefinition>,
    #[serde(skip)]
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    #[serde(skip)]
    applied_alter_locations: Vec<SourcePathWithSpan>,
    #[serde(skip)]
    creation_location: Option<SourcePathWithSpan>,
}

/// The target and catalog effect of a PostgreSQL enum label alteration.
#[derive(Debug, Clone)]
pub struct EnumLabelAlteration {
    requested: FullName,
    resolved: Option<FullName>,
    operation: EnumChange,
    replacement: Result<Option<Box<CreateEnum>>, &'static str>,
}

impl EnumLabelAlteration {
    /// The type name supplied in the statement.
    pub const fn requested(&self) -> &FullName {
        &self.requested
    }

    /// The catalog name selected by lookup, if any.
    pub const fn resolved(&self) -> Option<&FullName> {
        self.resolved.as_ref()
    }

    /// The requested label change, including any ignored or rejected inputs.
    pub const fn operation(&self) -> &EnumChange {
        &self.operation
    }

    /// Whether an existing label caused this addition to be skipped.
    pub const fn ignored(&self) -> bool {
        matches!(self.replacement, Ok(None))
    }

    /// The PostgreSQL semantic reason the operation was rejected.
    pub fn rejection(&self) -> Option<&str> {
        self.replacement.as_ref().err().copied()
    }

    /// Whether applying this statement changes the catalog.
    pub const fn changes_catalog(&self) -> bool {
        matches!(self.replacement, Ok(Some(_)))
    }

    pub(super) fn apply(&self, context: &mut impl ParseContext) {
        if let (Some(name), Ok(Some(definition))) = (&self.resolved, &self.replacement) {
            let installed = Type::enum_replacement(name, definition, context);
            context.replace_type_settings(name, &installed);
        }
    }
}

impl AlterEnum {
    pub(super) fn analyze(
        &self,
        context: &mut impl ParseContext,
    ) -> Result<EnumLabelAlteration, AnalysisError> {
        let requested = FullName::from_ast_name(self.name())?;
        let resolved = context.resolve_type_name(&requested);
        let replacement = match resolved.as_ref() {
            Some(name) => self.prepare_replacement(name, context),
            None => Err("enum type does not exist"),
        };
        if let Err(reason) = replacement {
            context.report_analysis_problem(AnalysisProblem::query_analysis(
                ::sql_fun_core::analysis_problem::QueryAnalysisStage::Analysis,
                reason,
            ))?;
        }
        Ok(EnumLabelAlteration {
            requested,
            resolved,
            operation: self.change().clone(),
            replacement,
        })
    }

    pub(super) fn analyze_and_apply<T: ParseContext>(
        &self,
        mut context: T,
    ) -> Result<AstAndContextPair<T>, AnalysisError> {
        let change = self.analyze(&mut context)?;
        change.apply(&mut context);
        Ok(AstAndContextPair::new(SemAst::AlterEnum(change), context))
    }

    fn prepare_replacement(
        &self,
        name: &FullName,
        context: &impl ParseContext,
    ) -> Result<Option<Box<CreateEnum>>, &'static str> {
        let mut definition = context
            .get_type_impl(name)
            .ok_or("target is not an enum type")?
            .enum_definition()
            .ok_or("target is not an enum type")?
            .clone();
        if !definition.apply_label_change(self.change())? {
            return Ok(None);
        }
        definition.extend_applied_alter_locations(
            context
                .get_source_path_with_span()
                .map_or(&[], std::slice::from_ref),
        );
        Ok(Some(Box::new(definition)))
    }
}

impl CreateEnum {
    fn apply_label_change(&mut self, change: &EnumChange) -> Result<bool, &'static str> {
        match change {
            EnumChange::Add(addition) => self.add_label(addition),
            EnumChange::Rename(rename) => self.rename_label(rename).map(|()| true),
        }
    }

    fn add_label(&mut self, addition: &EnumValueAddition) -> Result<bool, &'static str> {
        let label = addition.label();
        validate_label_length(label)?;
        if self.label_index(label).is_some() {
            return if addition.if_not_exists() {
                Ok(false)
            } else {
                Err("enum label already exists")
            };
        }
        let index = self.insertion_index(addition.position())?;
        self.values.insert(
            index,
            EnumValueDefinition {
                name: label.to_owned(),
            },
        );
        Ok(true)
    }

    fn insertion_index(&self, position: Option<&EnumPosition>) -> Result<usize, &'static str> {
        let (anchor, offset) = match position {
            Some(EnumPosition::Before(anchor)) => (anchor, 0),
            Some(EnumPosition::After(anchor)) => (anchor, 1),
            None => return Ok(self.values.len()),
        };
        self.label_index(anchor)
            .map(|index| index + offset)
            .ok_or("enum anchor label does not exist")
    }

    fn rename_label(&mut self, rename: &EnumValueRename) -> Result<(), &'static str> {
        let label = rename.new_label();
        validate_label_length(label)?;
        let index = self
            .label_index(rename.old())
            .ok_or("enum source label does not exist")?;
        if self.label_index(label).is_some() {
            return Err("enum label already exists");
        }
        self.values[index].name = label.to_owned();
        Ok(())
    }

    fn label_index(&self, label: &str) -> Option<usize> {
        self.values.iter().position(|value| value.name == label)
    }
}

#[cfg(test)]
mod label_change_tests {
    use crate::{
        ast::{EnumChange, EnumPosition},
        context::{ParseContext, TypeInfoRead},
        names::FullName,
        sem::SemAst,
        test_helpers::{
            create_cache_context,
            ownership::{apply_ownership_sql, ownership_context, ownership_statement},
        },
    };

    #[test]
    fn retains_ignored_addition_and_rejected_rename_after_discarding_diagnostics()
    -> testresult::TestResult {
        let mut context = apply_ownership_sql(
            ownership_context(),
            "CREATE TYPE public.mood AS ENUM ('', 'existing')",
        )?
        .into_context();
        let mut cache = create_cache_context();
        let add =
            ownership_statement("ALTER TYPE mood ADD VALUE IF NOT EXISTS '' AFTER 'missing'")?;
        context.begin_parameter_type_analysis();
        let added = SemAst::from_ast_node(&add, &mut context, &mut cache)?;
        assert!(context.analysis_state_mut().take_problems().is_empty());
        context.finish_analysis(Ok(()))?;
        let SemAst::AlterEnum(added) = added else {
            panic!("expected enum addition");
        };
        assert_eq!(added.requested(), &FullName::from_local_name("mood"));
        assert_eq!(
            added.resolved(),
            Some(&FullName::with_schema("public", "mood"))
        );
        let EnumChange::Add(addition) = added.operation() else {
            panic!("expected requested addition");
        };
        assert_eq!(addition.label(), "");
        assert!(
            matches!(addition.position(), Some(EnumPosition::After(anchor)) if anchor == "missing")
        );
        assert!(addition.if_not_exists());
        assert!(added.ignored());
        assert!(!added.changes_catalog());

        let rename = ownership_statement("ALTER TYPE missing RENAME VALUE '' TO 'replacement'")?;
        context.begin_parameter_type_analysis();
        let renamed = SemAst::from_ast_node(&rename, &mut context, &mut cache)?;
        assert_eq!(context.analysis_state_mut().take_problems().len(), 1);
        context.finish_analysis(Ok(()))?;
        let SemAst::AlterEnum(renamed) = renamed else {
            panic!("expected enum rename");
        };
        assert_eq!(renamed.requested(), &FullName::from_local_name("missing"));
        assert!(renamed.resolved().is_none());
        let EnumChange::Rename(rename) = renamed.operation() else {
            panic!("expected requested rename");
        };
        assert_eq!(rename.old(), "");
        assert_eq!(rename.new_label(), "replacement");
        assert_eq!(renamed.rejection(), Some("enum type does not exist"));
        assert!(!renamed.ignored());
        assert!(!renamed.changes_catalog());
        assert!(context.problems().is_empty());
        Ok(())
    }

    #[test]
    fn only_effective_alterations_update_label_order_and_history() -> testresult::TestResult {
        let mut context = apply_ownership_sql(
            ownership_context(),
            "CREATE TYPE public.mood AS ENUM ('', 'z')",
        )?
        .into_context();
        for (sql, applied, rejection) in [
            ("ALTER TYPE public.mood RENAME VALUE '' TO 'a'", true, None),
            (
                "ALTER TYPE public.mood ADD VALUE 'b' BEFORE 'z'",
                true,
                None,
            ),
            (
                "ALTER TYPE public.mood ADD VALUE IF NOT EXISTS 'b' AFTER 'missing'",
                false,
                None,
            ),
            (
                "ALTER TYPE public.mood ADD VALUE 'c' AFTER 'missing'",
                false,
                Some("enum anchor label does not exist"),
            ),
        ] {
            let result = apply_ownership_sql(context, sql)?;
            let SemAst::AlterEnum(change) = result.ast() else {
                panic!("expected analyzed enum alteration");
            };
            assert_eq!(change.rejection(), rejection);
            assert_eq!(change.changes_catalog(), applied);
            context = result.into_context();
        }
        let definition = context
            .get_type_impl(&FullName::with_schema("public", "mood"))
            .expect("enum type");
        let Some(enumeration) = definition.enum_definition() else {
            panic!("expected enum type");
        };
        let labels: Vec<_> = enumeration
            .values
            .iter()
            .map(|value| value.name.as_str())
            .collect();
        assert_eq!(labels, ["a", "b", "z"]);
        assert_eq!(definition.applied_alter_locations().len(), 2);
        assert_eq!(context.problems().len(), 1);
        Ok(())
    }
}

impl CreateEnum {
    pub(super) fn rename_type_reference(&mut self, old: &TableName, new: &TableName) {
        self.type_ref.rename_relation(old, new);
    }

    pub(super) const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    pub(crate) fn with_creation_location(mut self, source: Option<&SourcePathWithSpan>) -> Self {
        self.creation_location = source.cloned();
        self
    }

    pub(super) fn applied_alter_locations(&self) -> &[SourcePathWithSpan] {
        &self.applied_alter_locations
    }

    pub(super) fn extend_applied_alter_locations(&mut self, locations: &[SourcePathWithSpan]) {
        self.applied_alter_locations.extend_from_slice(locations);
    }

    /// Object privilege declarations in statement order.
    #[must_use]
    pub fn privilege_declarations(&self) -> &[ObjectPrivilegeDeclaration] {
        &self.privilege_declarations
    }

    pub(crate) fn append_privilege(&mut self, declaration: &ObjectPrivilegeDeclaration) {
        self.privilege_declarations.push(declaration.clone());
    }

    pub(crate) fn has_label(&self, label: &str) -> bool {
        self.values.iter().any(|value| value.name == label)
    }

    /// Retained ownership; None means no ownership information was supplied.
    /// Ownership is catalog state: it is omitted from the existing serialized
    /// type format and does not affect SQL type equality or hashing.
    pub const fn owner(&self) -> Option<&OwnerSpecification> {
        self.owner.as_ref()
    }
    /// Commit an ownership change, leaving the rest of the definition intact.
    pub(crate) fn change_owner(&mut self, owner: &OwnerSpecification) {
        self.owner = Some(owner.clone());
    }

    pub(crate) fn new(name: &FullName, values: &[String]) -> Self {
        Self {
            owner: None,
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            type_ref: TypeReference::from_full_name(name.clone()),
            values: values
                .iter()
                .map(|value| EnumValueDefinition {
                    name: value.clone(),
                })
                .collect(),
        }
    }

    /// get name
    #[must_use]
    pub fn name(&self) -> &FullName {
        self.type_ref
            .full_name()
            .expect("enum identity is constructed from its declared name")
    }

    /// Reference identifying this enum type.
    #[must_use]
    pub(crate) const fn type_ref(&self) -> &TypeReference {
        &self.type_ref
    }

    pub(crate) fn with_name(&self, name: &FullName) -> Self {
        let mut definition = self.clone();
        definition.type_ref = TypeReference::from_full_name(name.clone());
        definition
    }

    /// Labels in declaration order.
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.values.iter().map(|value| value.name.as_str())
    }

    /// get values
    #[must_use]
    pub const fn values(&self) -> &Vec<EnumValueDefinition> {
        &self.values
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EnumValueDefinition {
    name: String,
}

// Ownership is not part of SQL type identity or the serialized definition.
impl PartialEq for CreateEnum {
    fn eq(&self, other: &Self) -> bool {
        self.type_ref == other.type_ref && self.values == other.values
    }
}
impl Eq for CreateEnum {}
impl std::hash::Hash for CreateEnum {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.type_ref, state);
        std::hash::Hash::hash(&self.values, state);
    }
}

// Analysis owned by the semantic definitions in this module.

impl CreateEnum {
    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstEnumType,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let name = FullName::from_ast_name(ast.name())?;
        name.name().lint_identifier_length(&mut context)?;
        let enum_type = Self::new(&name, ast.values());
        let context = context.apply_create_enum(&enum_type)?;
        Ok(AstAndContextPair::new(
            SemAst::from_create_enum(&enum_type),
            context,
        ))
    }
}

const fn validate_label_length(label: &str) -> Result<(), &'static str> {
    if label.len() > 63 {
        return Err("enum label exceeds 63 bytes");
    }
    Ok(())
}
