use crate::{
    ast::EnumType as AstEnumType,
    names::FullName,
    sem::{
        AnalysisError, AstAndContextPair, ObjectPrivilegeDeclaration, OwnerSpecification,
        ParseContext, SemAst, SourcePathWithSpan, TypeReference,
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

impl CreateEnum {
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
