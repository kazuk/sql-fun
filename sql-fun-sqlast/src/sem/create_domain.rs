mod ddl;
use crate::{
    context::{ParseContext, ResolvedTypeReference, TypeInfoRead},
    names::{FullName, TableName},
    sem::{
        AnalysisError, CatalogNameLookup, DeclarationCollation, ObjectPrivilegeDeclaration,
        OwnerSpecification, SourcePathWithSpan, TypeCategory, TypeReference, WithTypmod,
    },
};

/// Analyzed CREATE DOMAIN statement.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CreateDomain {
    #[serde(skip)]
    owner: Option<OwnerSpecification>,
    type_ref: TypeReference,
    base_type: Option<TypeReference>,
    #[serde(skip)]
    bound_base: Option<ResolvedTypeReference>,
    #[serde(default)]
    declaration_collation: DeclarationCollation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_base: Option<Box<WithTypmod<TypeReference>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<TypeCategory>,
    #[serde(skip)]
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    #[serde(skip)]
    applied_alter_locations: Vec<SourcePathWithSpan>,
    #[serde(skip)]
    creation_location: Option<SourcePathWithSpan>,
}

impl CreateDomain {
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

    /// Requested declaration type and modifiers, separate from canonical identity.
    pub fn requested_base(&self) -> Option<&WithTypmod<TypeReference>> {
        self.requested_base.as_deref()
    }

    pub(crate) fn retain_requested_type(&mut self, value: &WithTypmod<TypeReference>) {
        self.requested_base = Some(Box::new(value.clone()));
    }

    /// Completed explicit base-type collation validation.
    pub const fn declaration_collation(&self) -> &DeclarationCollation {
        &self.declaration_collation
    }

    pub(crate) fn validate_collation(
        &mut self,
        context: &mut impl ParseContext,
        lookup: Option<&CatalogNameLookup>,
    ) -> Result<(), AnalysisError> {
        self.declaration_collation =
            DeclarationCollation::validate(context, self.base_type.as_ref(), lookup);
        self.declaration_collation
            .report(context, self.base_type.as_ref())
    }

    pub(crate) const fn declarations_can_apply(&self) -> bool {
        self.base_type.is_some() && self.declaration_collation.can_apply()
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        self.type_ref.rename_relation(old, new);
        if let Some(base) = &mut self.base_type {
            base.rename_relation(old, new);
        }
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

    pub(crate) fn new(type_ref: &TypeReference, base_type: &Option<TypeReference>) -> Self {
        Self {
            owner: None,
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            category: None,
            type_ref: type_ref.clone(),
            base_type: base_type.clone(),
            bound_base: None,
            declaration_collation: DeclarationCollation::default(),
            requested_base: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        names::FullName,
        sem::{TypeReference, create_domain::CreateDomain},
    };

    #[rstest::rstest]
    #[case::unresolved(None)]
    #[case::scalar(Some(TypeReference::from_master_type_name("int4")))]
    #[case::array(Some(TypeReference::from_master_type_name("_int4")))]
    #[case::nested_domain(Some(TypeReference::from_full_name(FullName::with_schema(
        "public", "amounts"
    ))))]
    fn domain_base_survives_serialization(#[case] base: Option<TypeReference>) {
        let reference = TypeReference::from_full_name(FullName::with_schema("public", "amount"));
        let domain = CreateDomain::new(&reference, &base);
        let serialized = ::serde_json::to_value(&domain).unwrap();
        assert_eq!(
            serialized["base_type"],
            ::serde_json::to_value(&base).unwrap()
        );
        let restored: CreateDomain = ::serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.base_type(), base.as_ref());
        assert_eq!(restored.type_ref(), &reference);
        assert_eq!(restored, domain);
    }
}

impl CreateDomain {
    pub(crate) const fn category(&self) -> Option<TypeCategory> {
        self.category
    }

    pub(crate) const fn set_category(&mut self, category: Option<TypeCategory>) {
        self.category = category;
    }

    /// get name
    #[must_use]
    pub fn name(&self) -> &FullName {
        self.type_ref
            .full_name()
            .expect("domain identity is constructed from its declared name")
    }

    /// Resolved base type, including array qualification, when lookup succeeded.
    pub(crate) const fn base_type(&self) -> Option<&TypeReference> {
        self.base_type.as_ref()
    }

    pub(crate) fn bind_base(&mut self, context: &impl TypeInfoRead) {
        if let Some(base) = self.base_type() {
            self.bound_base = ResolvedTypeReference::bind(context, base);
        }
    }

    pub(crate) fn effective_base(
        &self,
        context: &(impl TypeInfoRead + ?Sized),
    ) -> Option<TypeReference> {
        match self.bound_base {
            Some(bound) => bound.named_reference(context),
            None => self.base_type.clone(),
        }
    }

    /// Reference identifying this domain, distinct from its base type.
    #[must_use]
    pub const fn type_ref(&self) -> &TypeReference {
        &self.type_ref
    }
}

// Ownership changes do not change SQL type identity or the existing serialized type format.
impl PartialEq for CreateDomain {
    fn eq(&self, other: &Self) -> bool {
        self.type_ref == other.type_ref && self.base_type == other.base_type
    }
}
impl Eq for CreateDomain {}
impl std::hash::Hash for CreateDomain {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.type_ref, state);
        std::hash::Hash::hash(&self.base_type, state);
    }
}

impl CreateDomain {
    pub(crate) fn row_table_name(&self, context: &impl ParseContext) -> Option<TableName> {
        self.effective_base(context)?
            .definition_from_catalog(context)?
            .row_table_name(context)
    }
}
