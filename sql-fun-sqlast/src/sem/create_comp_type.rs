mod ddl;

use crate::{
    context::{ParseContext, ResolvedTypeReference, TypeInfoRead},
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, CatalogNameLookup, ColumnCollection, ColumnDefinition, DeclarationCollation,
        Nullable, ObjectPrivilegeDeclaration, OwnerSpecification, SourcePathWithSpan,
        TypeReference, WithTypmod, traversal::SemanticVisitor,
    },
};
use std::convert::Infallible;

/// collection for composite type field
#[derive(Debug, Default, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompositeFieldCollection(Vec<CompositeFieldDefinition>);

impl CompositeFieldCollection {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        for field in &mut self.0 {
            if let Some(ty) = &mut field.field_type {
                ty.rename_relation(old, new);
            }
        }
    }

    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.0
            .iter()
            .all(CompositeFieldDefinition::declaration_can_apply)
    }

    /// Append a field in declaration order.
    pub fn push(&mut self, item: CompositeFieldDefinition) {
        self.0.push(item);
    }

    /// get a table column collection
    pub fn get_column_collection(&self) -> ColumnCollection {
        self.columns_with_type(CompositeFieldDefinition::get_type)
    }

    fn columns_with_type(
        &self,
        mut project: impl FnMut(&CompositeFieldDefinition) -> Option<TypeReference>,
    ) -> ColumnCollection {
        let mut columns = Vec::new();
        for field in &self.0 {
            let col_def = ColumnDefinition::new(
                &Some(ColumnName::from(field.name.clone())),
                project(field).as_ref(),
                field.is_not_null,
                &[],
            );
            columns.push(col_def);
        }
        ColumnCollection::new(columns)
    }

    /// find member field by name
    pub fn get_member(&self, member: &str) -> Option<&CompositeFieldDefinition> {
        self.0.iter().find(|f| f.name == member)
    }
}

/// Analyzed CREATE TYPE AS statement.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CreateCompositeType {
    #[serde(skip)]
    owner: Option<OwnerSpecification>,
    type_ref: Option<TypeReference>,
    fields: CompositeFieldCollection,
    #[serde(skip)]
    privilege_declarations: Vec<ObjectPrivilegeDeclaration>,
    #[serde(skip)]
    applied_alter_locations: Vec<SourcePathWithSpan>,
    #[serde(skip)]
    creation_location: Option<SourcePathWithSpan>,
}

impl CreateCompositeType {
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

    pub(crate) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.fields
            .get_column_collection()
            .visit_references(visitor)
    }

    pub(crate) fn declarations_can_apply(&self) -> bool {
        self.fields.declarations_can_apply()
    }

    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Some(reference) = &mut self.type_ref {
            reference.rename_relation(old, new);
        }
        self.fields.rename_relation(old, new);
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

    pub(crate) fn new(name: &FullName, fields: &CompositeFieldCollection) -> Self {
        Self {
            owner: None,
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            type_ref: Some(TypeReference::from_full_name(name.clone())),
            fields: fields.clone(),
        }
    }

    /// name of composite type,
    ///
    /// When instance is dynamic type and no-name , returns None
    #[must_use]
    pub fn name(&self) -> Option<&FullName> {
        if let Some(reference) = &self.type_ref {
            reference.full_name()
        } else {
            None
        }
    }

    /// get concrete type reference
    ///
    /// When instance is dynamic type and no-named returns Name
    #[must_use]
    pub const fn type_ref(&self) -> &Option<TypeReference> {
        &self.type_ref
    }

    /// get a table column collection
    #[must_use]
    pub fn get_column_collection(&self) -> ColumnCollection {
        self.fields.get_column_collection()
    }

    pub(crate) fn bind_field_types(&mut self, catalog: &impl TypeInfoRead) {
        for field in &mut self.fields.0 {
            if field.bound_type.is_none()
                && let Some(reference) = &field.field_type
            {
                field.bound_type = ResolvedTypeReference::bind(catalog, reference);
            }
            if let Some(reference) = &mut field.field_type {
                reference.bind_structural_members(catalog);
            }
        }
    }

    pub(crate) fn project_field_types(&mut self, catalog: &impl TypeInfoRead) {
        for field in &mut self.fields.0 {
            field.field_type = field.effective_type(catalog);
        }
    }

    pub(crate) fn effective_columns(&self, catalog: &impl TypeInfoRead) -> ColumnCollection {
        self.fields
            .columns_with_type(|field| match field.bound_type {
                Some(bound) => bound.named_reference(catalog),
                None => field.get_type(),
            })
    }

    /// find member field by name
    #[must_use]
    pub fn get_member(&self, member: &str) -> Option<&CompositeFieldDefinition> {
        self.fields.get_member(member)
    }

    /// create a dynamic composite type with field collection
    #[must_use]
    pub fn from_fields(fields: &CompositeFieldCollection) -> Self {
        Self {
            owner: None,
            privilege_declarations: Vec::new(),
            applied_alter_locations: Vec::new(),
            creation_location: None,
            type_ref: None,
            fields: fields.clone(),
        }
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CompositeFieldDefinition {
    name: String,
    field_type: Option<TypeReference>,
    #[serde(skip)]
    bound_type: Option<ResolvedTypeReference>,
    #[serde(default)]
    declaration_collation: DeclarationCollation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_type: Option<Box<WithTypmod<TypeReference>>>,
    is_not_null: Option<Nullable>,
}

impl CompositeFieldDefinition {
    /// Requested declaration type and modifiers, separate from canonical identity.
    pub fn requested_type(&self) -> Option<&WithTypmod<TypeReference>> {
        self.requested_type.as_deref()
    }

    pub(crate) fn retain_requested_type(&mut self, value: &WithTypmod<TypeReference>) {
        self.requested_type = Some(Box::new(value.clone()));
    }

    /// Completed explicit field collation validation.
    pub const fn declaration_collation(&self) -> &DeclarationCollation {
        &self.declaration_collation
    }

    pub(crate) fn validate_collation(
        &mut self,
        context: &mut impl ParseContext,
        lookup: Option<&CatalogNameLookup>,
    ) -> Result<(), AnalysisError> {
        self.declaration_collation =
            DeclarationCollation::validate(context, self.field_type.as_ref(), lookup);
        self.declaration_collation
            .report(context, self.field_type.as_ref())
    }

    const fn declaration_can_apply(&self) -> bool {
        self.field_type.is_some() && self.declaration_collation.can_apply()
    }

    pub fn new(
        name: &str,
        field_type: &Option<TypeReference>,
        is_not_null: &Option<Nullable>,
    ) -> Self {
        Self {
            name: name.to_string(),
            field_type: field_type.clone(),
            bound_type: None,
            declaration_collation: DeclarationCollation::default(),
            requested_type: None,
            is_not_null: *is_not_null,
        }
    }

    pub(crate) fn effective_type(&self, catalog: &impl TypeInfoRead) -> Option<TypeReference> {
        match self.bound_type {
            Some(bound) => bound.named_reference(catalog),
            None => {
                let mut reference = self.get_type()?;
                if reference.project_structural_members(catalog) {
                    Some(reference)
                } else {
                    None
                }
            }
        }
    }

    pub fn get_type(&self) -> Option<TypeReference> {
        self.field_type.clone()
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

// Ownership changes do not change SQL type identity or the existing serialized type format.
impl PartialEq for CreateCompositeType {
    fn eq(&self, other: &Self) -> bool {
        self.type_ref == other.type_ref && self.fields == other.fields
    }
}
impl Eq for CreateCompositeType {}
impl std::hash::Hash for CreateCompositeType {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.type_ref, state);
        std::hash::Hash::hash(&self.fields, state);
    }
}

impl CreateCompositeType {
    /// Reject registration of an anonymous composite in the catalog.
    pub fn raise_registration_error(&self) -> Result<Infallible, AnalysisError> {
        AnalysisError::raise_unexpected_input(
            "anonymous composite cannot be registered in the catalog",
        )
    }
}
