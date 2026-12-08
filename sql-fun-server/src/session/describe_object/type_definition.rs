//! Project retained type metadata through the shared description contract.

use crate::{
    json_rpc::JsonRpcError,
    session::describe_object::{
        DescribeTarget, location, privilege, reference, retained_subset, type_reference,
        type_resource_id,
    },
};
use ::sql_fun_server_api::payloads::{
    DescribeLocation, DescribeMetadata, DescribeObjectReference, DescribePhysicalTypeLayout,
    DescribePhysicalTypeProperties, DescribeReference, DescribeTypeAttributes,
    DescribeTypeChildren, DescribeTypeCollation, DescribeTypeField, DescribeTypeForm,
    DescribeTypeStorage,
};
use ::sql_fun_sqlast::{
    context::{BaseParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{
        CompositeFieldDefinition, DeclarationCollation, TypeCategory, TypeDefinition,
        TypeReference, TypeStorage,
    },
};
use std::collections::HashSet;

pub(super) struct TypeTarget<'a> {
    catalog: &'a dyn BaseParseContext,
    name: &'a FullName,
    definition: &'a TypeDefinition,
}

impl<'a> TypeTarget<'a> {
    pub(super) const fn new(
        catalog: &'a dyn BaseParseContext,
        name: &'a FullName,
        definition: &'a TypeDefinition,
    ) -> Self {
        Self {
            catalog,
            name,
            definition,
        }
    }

    fn array_element(&self) -> Option<TypeReference> {
        match self.definition {
            TypeDefinition::Array(array) => Some(array.element().clone()),
            TypeDefinition::Builtin(_) => self
                .catalog
                .array_type_by_catalog_name(self.name)
                .map(|array| array.element_type()),
            _ => None,
        }
    }

    fn relation_reference(&self, name: &FullName) -> Option<DescribeObjectReference> {
        match reference(self.catalog, &DependencyIdentity::Relation(name.clone()))? {
            DescribeReference::Object(object) => Some(object),
            _ => None,
        }
    }

    fn properties(&self, collatable: Option<bool>) -> DescribePhysicalTypeProperties {
        let layout = self.definition.physical_layout().map(|layout| {
            DescribePhysicalTypeLayout::new(layout.length(), layout.alignment(), layout.by_value())
        });
        let storage = self.definition.storage().map(|storage| match storage {
            TypeStorage::Plain => DescribeTypeStorage::Plain,
            TypeStorage::External => DescribeTypeStorage::External,
            TypeStorage::Extended => DescribeTypeStorage::Extended,
            TypeStorage::Main => DescribeTypeStorage::Main,
        });
        DescribePhysicalTypeProperties::new(collatable, layout, storage)
    }

    fn form(&self) -> DescribeTypeForm {
        match self.definition {
            TypeDefinition::Builtin(definition) => DescribeTypeForm::builtin(
                self.properties(definition.collatable()),
                definition.alterable_base(),
                self.catalog
                    .builtin_array_catalog_name(self.name)
                    .map(|name| name.to_string())
                    .as_deref(),
                self.array_element()
                    .as_ref()
                    .map(|element| type_reference(self.catalog, element, None)),
            ),
            TypeDefinition::Base(definition) => {
                DescribeTypeForm::base(self.properties(definition.collatable()))
            }
            TypeDefinition::Shell(_) => DescribeTypeForm::Shell,
            TypeDefinition::Enum(_) => DescribeTypeForm::Enum,
            TypeDefinition::CompositeType(_) => DescribeTypeForm::Composite,
            TypeDefinition::Domain(domain) => DescribeTypeForm::domain(
                domain
                    .base_type()
                    .map(|base| type_reference(self.catalog, base, domain.requested_base())),
                domain
                    .requested_base()
                    .map(|base| base.value().to_string())
                    .as_deref(),
                collation(domain.declaration_collation()),
            ),
            TypeDefinition::Array(array) => {
                DescribeTypeForm::array(type_reference(self.catalog, array.element(), None))
            }
            TypeDefinition::TableRef(relation, _) => DescribeTypeForm::relation_row(
                &relation.full_name().to_string(),
                self.relation_reference(relation.full_name())
                    .as_ref()
                    .map(DescribeObjectReference::resource_id),
            ),
            TypeDefinition::ImplicitComposite(_) => DescribeTypeForm::ImplicitComposite,
        }
    }

    fn referenced_types(&self) -> Vec<TypeReference> {
        match self.definition {
            TypeDefinition::Domain(domain) => domain.base_type().cloned().into_iter().collect(),
            TypeDefinition::CompositeType(composite) => composite
                .fields()
                .filter_map(CompositeFieldDefinition::get_type)
                .collect(),
            _ => self.array_element().into_iter().collect(),
        }
    }
}

impl DescribeTarget for TypeTarget<'_> {
    type Attributes = DescribeTypeAttributes;
    type Children = DescribeTypeChildren;

    fn creation(&self) -> DescribeMetadata<DescribeLocation> {
        match self.definition {
            TypeDefinition::Builtin(_) => DescribeMetadata::Absent,
            TypeDefinition::TableRef(relation, _) => {
                if let Some(table) = self.catalog.get_table_impl(relation.full_name())
                    && let Some(source) = location(table)
                {
                    DescribeMetadata::Present(source)
                } else {
                    DescribeMetadata::NotRetained
                }
            }
            _ => DescribeMetadata::NotRetained,
        }
    }

    fn alterations(&self) -> DescribeMetadata<Vec<DescribeLocation>> {
        // Applied type alteration provenance is tracked in #1460.
        DescribeMetadata::NotRetained
    }

    fn attributes(&self) -> Result<DescribeMetadata<Self::Attributes>, JsonRpcError> {
        let owner = if let Some(owner) = self.definition.owner() {
            owner.name().or(owner.session_keyword())
        } else {
            None
        };
        let privileges = self
            .definition
            .privilege_declarations()
            .iter()
            .map(privilege::declaration)
            .collect();
        let attributes = DescribeTypeAttributes::new(
            self.form(),
            self.definition
                .category(self.catalog)
                .map(TypeCategory::code),
            owner,
            privileges,
        );
        // The catalog retains only a subset of these SQL definitions.
        Ok(match self.definition {
            TypeDefinition::Base(_) | TypeDefinition::Domain(_) => {
                DescribeMetadata::Partial(attributes)
            }
            _ => DescribeMetadata::Present(attributes),
        })
    }

    fn children(&self) -> Result<DescribeMetadata<Self::Children>, JsonRpcError> {
        Ok(match self.definition {
            TypeDefinition::Enum(definition) => {
                DescribeMetadata::Present(DescribeTypeChildren::enumeration(definition.labels()))
            }
            TypeDefinition::CompositeType(composite) => {
                let fields = composite
                    .fields()
                    .map(|field| {
                        DescribeTypeField::new(
                            field.name(),
                            field
                                .get_type()
                                .as_ref()
                                .map(|ty| type_reference(self.catalog, ty, field.requested_type())),
                            field
                                .requested_type()
                                .map(|decl| decl.value().to_string())
                                .as_deref(),
                            field.not_null(),
                            collation(field.declaration_collation()),
                        )
                    })
                    .collect();
                DescribeMetadata::Present(DescribeTypeChildren::composite(fields))
            }
            // Domain constraints and builtin structural children are not retained.
            TypeDefinition::Domain(_) | TypeDefinition::Builtin(_) => DescribeMetadata::NotRetained,
            _ => DescribeMetadata::Absent,
        })
    }

    fn dependencies(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        let mut seen = HashSet::new();
        let references = if let TypeDefinition::TableRef(relation, _) = self.definition {
            self.relation_reference(relation.full_name())
                .map(DescribeReference::Object)
                .into_iter()
                .collect()
        } else {
            self.referenced_types()
                .iter()
                // An array-qualified reference uses its element's ID for display.
                // That ID would identify the wrong endpoint for a direct edge.
                .filter(|ty| ty.is_array() != Some(true))
                .filter_map(|ty| type_resource_id(self.catalog, ty))
                .filter(|id| seen.insert(id.clone()))
                .map(|id| DescribeReference::Object(DescribeObjectReference::from(id.as_str())))
                .collect::<Vec<_>>()
        };
        retained_subset(references)
    }

    fn dependents(&self) -> DescribeMetadata<Vec<DescribeReference>> {
        // The catalog cannot enumerate general named-type dependents yet (#1461).
        DescribeMetadata::NotRetained
    }
}

fn collation(declaration: &DeclarationCollation) -> Option<DescribeTypeCollation> {
    let lookup = declaration.lookup()?;
    Some(DescribeTypeCollation::new(
        &lookup.requested().to_string(),
        lookup.resolved_name().map(ToString::to_string).as_deref(),
    ))
}
