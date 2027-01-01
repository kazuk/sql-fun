use crate::{
    catalog_objects::{
        EventTrigger, ForeignDataWrapper, Index, Language, Rule, Schema, Sequence, Table, Trigger,
        Type,
    },
    context::{FrozenBaseContext, FrozenCatalogAccess, ParseContext, TypeId, TypeInfoRead},
    names::FullName,
    sem::{SequenceId, SourcePathWithSpan, TableId, TypeReference},
    test_helpers::TestParseContext,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Debug)]
struct CountingRoot {
    base: FrozenBaseContext,
    probes: Arc<AtomicUsize>,
}

impl CountingRoot {
    fn base(&self) -> &FrozenBaseContext {
        &self.base
    }
}

crate::context::forward_catalog_reads!(CountingRoot, base, |_: &CountingRoot| None);

impl TypeInfoRead for CountingRoot {
    fn type_creation_location(&self, name: &FullName) -> Option<&SourcePathWithSpan> {
        self.base().type_creation_location(name)
    }

    fn type_id_impl(&self, _name: &FullName) -> Option<TypeId> {
        None
    }

    fn type_declaration_impl(&self, _id: TypeId) -> Option<(&FullName, &Type)> {
        None
    }

    fn generated_array_name_impl(&self, _element: TypeId) -> Option<&FullName> {
        None
    }

    fn local_type_references(&self) -> Vec<TypeReference> {
        Vec::new()
    }

    fn array_type_by_catalog_name(&self, _key: &FullName) -> Option<TypeReference> {
        None
    }

    fn builtin_array_catalog_name(&self, _element: &FullName) -> Option<FullName> {
        None
    }

    fn frozen_type_entry(&self, _access: FrozenCatalogAccess, _name: &FullName) -> Option<&Type> {
        None
    }

    fn type_references(&self) -> Vec<TypeReference> {
        self.base.type_references()
    }

    fn builtin_type_ordered(&self, name: &FullName) -> Option<bool> {
        self.base.builtin_type_ordered(name)
    }

    fn get_type_impl(&self, name: &FullName) -> Option<&Type> {
        assert_eq!(
            self.probes.fetch_add(1, Ordering::Relaxed),
            0,
            "a qualified lookup must not probe the root twice"
        );
        self.base.get_type_impl(name)
    }

    fn get_array_item_type(&self, name: &TypeReference) -> Option<TypeReference> {
        self.base.get_array_item_type(name)
    }
}

pub(crate) fn counted_root() -> (FrozenBaseContext, Arc<AtomicUsize>) {
    let probes = Arc::new(AtomicUsize::new(0));
    let root = CountingRoot {
        base: TestParseContext::default().freeze(),
        probes: Arc::clone(&probes),
    };
    (FrozenBaseContext::new(root), probes)
}
