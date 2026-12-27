//! Type catalog bindings and local projections for listing and cast resolution.
#[cfg(not(test))]
use crate::context::NamedCatalogKind;
use crate::{
    catalog_objects::Type,
    context::{
        FrozenBaseContext, TypeId, TypeInfoRead,
        schema_file_context::{
            TypeDeletion,
            layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap, Slot},
        },
    },
    names::{FullName, TableName},
    sem::TypeReference,
};
pub(in crate::context) type TypeMap = LayeredCatalogMap<FullName, Type>;

impl Definition<FullName> for Type {
    type Deletion = TypeDeletion;
    fn inherited<'a>(base: &'a FrozenBaseContext, key: &FullName) -> Option<&'a Self> {
        base.type_entry(key)
    }
}

impl IdentifiedDefinition<FullName> for Type {
    type Id = TypeId;
    fn identity(&self) -> TypeId {
        self.id()
    }
    fn inherited_key(base: &FrozenBaseContext, id: TypeId) -> Option<&FullName> {
        base.type_name_impl(id)
    }
}
impl TypeMap {
    pub(in crate::context) fn effective_id(&self, name: &FullName) -> Option<TypeId> {
        Some(self.get(name)?.id())
    }
    pub(in crate::context) fn declaration(&self, id: TypeId) -> Option<(&FullName, &Type)> {
        self.by_id(id)
    }
    pub(in crate::context) fn store_definition(&mut self, name: &FullName, definition: Type) {
        self.insert(name, definition);
    }
    pub(in crate::context) fn bind(&self, reference: TypeReference) -> TypeReference {
        let TypeReference::Unresolved(name) = &reference else {
            return reference;
        };
        let id = self.effective_id(name.full_name());
        if let Some(id) = id {
            TypeReference::bound(id, reference.is_array() == Some(true))
        } else {
            reference
        }
    }

    pub(in crate::context) fn bind_signature_type(&self, name: &str) -> TypeReference {
        let reference = TypeReference::from_master_type_name(name);
        self.bind_signature_reference(reference)
    }

    pub(in crate::context) fn bind_signature_reference(
        &self,
        reference: TypeReference,
    ) -> TypeReference {
        if reference.is_signature_placeholder() {
            reference
        } else {
            self.bind(reference)
        }
    }

    pub(in crate::context) fn definition_named(&self, name: &FullName) -> Option<&Type> {
        self.get_with(name, std::convert::identity, |base, name| {
            base.get_type_impl(name)
        })
    }
}

#[cfg(test)]
mod test_type_signatures {
    use crate::{
        catalog_objects::Type,
        context::type_info::TypeMap,
        names::FullName,
        sem::{TypeDefinition, TypeReference},
    };

    #[test]
    fn bootstrap_binds_scalar_and_array_signatures_but_keeps_placeholders() {
        let mut types = TypeMap::default();
        for local in ["int4", "anyelement"] {
            let name = FullName::with_schema("pg_catalog", local);
            types.store_definition(
                &name,
                Type::new(&TypeDefinition::builtin(&name, None), None),
            );
        }
        let scalar = FullName::with_schema("pg_catalog", "int4");
        let id = types.effective_id(&scalar).unwrap();
        assert_eq!(types.declaration(id).unwrap().0, &scalar);
        assert_eq!(
            types.bind_signature_type("int4"),
            TypeReference::bound(id, false)
        );
        assert_eq!(
            types.bind_signature_type("_int4"),
            TypeReference::bound(id, true)
        );
        assert_eq!(
            types.bind_signature_type("anyelement"),
            TypeReference::from_master_type_name("anyelement")
        );
    }
}

impl TypeMap {
    pub(in crate::context) fn insert_table_ref(&mut self, table_name: &TableName, table_ref: Type) {
        self.store_definition(table_name.full_name(), table_ref);
    }

    pub(in crate::context) fn insert_create_enum(&mut self, name: &FullName, create_enum: Type) {
        self.store_definition(name, create_enum);
    }

    pub(in crate::context) fn insert_create_composite_type(
        &mut self,
        name: &FullName,
        create_comp_type: &Type,
    ) {
        self.store_definition(name, create_comp_type.clone());
    }

    pub(in crate::context) fn insert_create_domain(
        &mut self,
        name: &FullName,
        create_domain: &Type,
    ) {
        self.store_definition(name, create_domain.clone());
    }
}
impl TypeMap {
    pub(in crate::context) fn masks_type(&self, name: &FullName) -> bool {
        matches!(
            self.slots.get(&name.to_string()),
            Some(Slot::Masked | Slot::Dropped(..))
        )
    }
    #[cfg(not(test))]
    pub(in crate::context) fn visit_listed_types(
        &self,
        visit: &mut dyn FnMut(NamedCatalogKind<'_>, &FullName),
    ) {
        for name in self.keys.values() {
            visit(NamedCatalogKind::Type, name);
        }
    }
    pub(in crate::context) fn cast_candidates(&self) -> impl Iterator<Item = TypeReference> + '_ {
        self.slots.iter().filter_map(|(_, slot)| {
            let entry = slot.live()?;
            let name = self.keys.get(&entry.identity())?;
            if entry.is_shell() {
                None
            } else {
                Some(TypeReference::concrete_type_ref(name, false))
            }
        })
    }
}
