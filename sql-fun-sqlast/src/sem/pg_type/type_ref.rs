use crate::catalog_objects::Type;
use crate::sem::cast_resolution::CastResolution;
use crate::sem::definition::Catalog;
use crate::{
    ast::{Dialect, Name, TypeName},
    context::TypeInfoRead,
    context::{ParseContext, TypeId},
    names::{ColumnName, FullName, TableName, ViewName},
    sem::{
        AnalysisError, AnalysisProblem, CastContext as SemCastContext,
        ColumnCollection as SemColumnCollection, CommonType, CreateCompositeType, CreateDomain,
        PhysicalTypeLayout, TypeCategory, TypeStorage,
        pg_type::{
            TypeDefinition, concrete_type::ConcreteTypeReference,
            dynamic_type::DynamicTypeReference,
        },
    },
};
use std::collections::HashSet;

/// A type name awaiting binding, a resolved nominal type, or an owned structure.
///
/// The resolved form has no catalog name. Use the active analysis context
/// to obtain the declaration's current name or definition.
#[derive(Debug, Clone, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TypeReference {
    /// A type name and its written array qualifier before catalog binding.
    #[serde(rename = "Concrete")]
    Unresolved(ConcreteTypeReference),
    /// A written name that failed to bind in its analysis catalog.
    Failed(ConcreteTypeReference),
    /// Resolved nominal type in the active catalog.
    #[serde(skip)]
    Bound(BoundTypeReference),
    /// dynamic type
    Dynamic(DynamicTypeReference),
}

/// Identity and array qualifier of a resolved nominal type.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct BoundTypeReference {
    id: TypeId,
    array: bool,
}

impl BoundTypeReference {
    pub(crate) const fn id(&self) -> TypeId {
        self.id
    }

    pub(crate) const fn is_array(&self) -> bool {
        self.array
    }
}

impl TypeReference {
    /// Reference a type by its identity in the current catalog lineage.
    pub const fn bound(id: TypeId, array: bool) -> Self {
        Self::Bound(BoundTypeReference { id, array })
    }

    /// Bind a canonical catalog name to its visible declaration.
    pub fn bind_catalog_name(
        context: &impl ParseContext,
        name: &FullName,
        array: bool,
    ) -> Option<Self> {
        Some(Self::Bound(BoundTypeReference {
            id: context.catalog_type_id(name)?,
            array,
        }))
    }

    /// Bind a written reference at a catalog lookup boundary.
    pub(crate) fn bind_in(&self, context: &impl ParseContext) -> Self {
        let reference = self.bind_if_known(context);
        if let Self::Unresolved(name) = &reference
            && !reference.is_symbolic()
        {
            // Minimal unit-test contexts can provide a definition without allocating an ID.
            #[cfg(test)]
            if context.get_type_impl(name.full_name()).is_some() {
                return reference;
            }
            return Self::Failed(name.clone());
        }
        reference
    }

    /// Normalize a comparison candidate without recording a SQL name lookup.
    pub(crate) fn bind_if_known(&self, context: &impl ParseContext) -> Self {
        if let Self::Unresolved(name) = self
            && !self.is_symbolic()
            && let Some(reference) =
                Self::bind_catalog_name(context, name.full_name(), name.is_array())
        {
            return reference;
        }
        self.clone()
    }

    /// Bind a routine signature type. PostgreSQL polymorphic placeholders
    /// remain symbolic until the declaration is instantiated.
    pub(crate) fn bind_signature(&self, context: &impl ParseContext) -> Self {
        if self.is_signature_placeholder() {
            self.clone()
        } else {
            self.bind_in(context)
        }
    }

    fn is_symbolic(&self) -> bool {
        self.is_signature_placeholder() || *self == CommonType::unknown()
    }

    pub(crate) fn failed_lookup(self) -> Self {
        if let Self::Unresolved(written) = self {
            Self::Failed(written)
        } else {
            self
        }
    }

    pub(crate) const fn binding_failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    pub(crate) fn is_signature_placeholder(&self) -> bool {
        self.is_simple_infer_arg()
            || self.is_common_infer_arg()
            || self.is_record()
            || *self == Self::from_master_type_name("any")
    }

    pub(crate) fn same_catalog_type(&self, other: &Self, context: &impl ParseContext) -> bool {
        context.same_catalog_type(self, other)
    }

    /// Project the nominal name in a read-only catalog.
    pub fn name_in_catalog<'a>(
        &'a self,
        catalog: &'a (impl TypeInfoRead + ?Sized),
    ) -> Option<&'a FullName> {
        match self {
            Self::Bound(bound) => catalog.type_name_impl(bound.id()),
            _ => self.full_name(),
        }
    }

    /// Look up the current scalar name of a nominal reference.
    pub fn effective_name<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        match self {
            Self::Bound(BoundTypeReference { id, .. }) => context.catalog_type_name(*id),
            _ => self.full_name(),
        }
    }

    pub(crate) fn diagnostic_type(
        &self,
        context: &impl ParseContext,
    ) -> sql_fun_core::analysis_problem::TypeReference {
        let display = if let Self::Bound(bound) = self {
            self.bound_display(context, bound.is_array())
        } else {
            self.to_string()
        };
        sql_fun_core::analysis_problem::TypeReference::new(&display)
    }

    fn bound_display(&self, context: &impl ParseContext, array: bool) -> String {
        let Some(name) = self.effective_name(context) else {
            return self.to_string();
        };
        if array {
            format!("{name}[]")
        } else {
            name.to_string()
        }
    }

    /// Name to report for a result type, including the spelling of a failed lookup.
    pub fn reported_name<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        if let Self::Failed(written) = self {
            return Some(written.full_name());
        }
        self.effective_name(context)
    }

    /// Look up the definition in the catalog that owns the binding.
    pub fn bound_definition<'a>(&self, context: &'a impl ParseContext) -> Option<&'a Type> {
        match self {
            Self::Bound(BoundTypeReference { id, .. }) => context.catalog_type_definition(*id),
            _ => None,
        }
    }

    /// PostgreSQL collation capability, following existing domain/array references.
    ///
    /// `None` means an undefined fact or unresolved reference (also returned for
    /// other dialects). This query does not validate SQL, report diagnostics or
    /// discover supplemental metadata. Nominal vectors use their own fact.
    pub fn collation_capability(&self, context: &impl ParseContext) -> Option<bool> {
        if context.dialect() != Dialect::postgres() {
            return None;
        }
        self.collation_capability_in(context, &mut HashSet::new())
    }
}

#[cfg(test)]
mod collation_capability_tests {
    #[cfg(feature = "sqlite")]
    use crate::ast::Dialect;
    use crate::{
        names::FullName,
        sem::{CreateDomain, TypeDefinition, TypeReference},
        test_helpers::TestParseContext,
    };

    #[rstest::rstest]
    fn retained_fact_is_used_without_name_or_element_inference(
        #[values(Some(true), Some(false), None)] fact: Option<bool>,
        #[values(false, true)] dynamic: bool,
        #[values(false, true)] array: bool,
    ) {
        let mut context = TestParseContext::default();
        // A qualified, vector-like name must not determine the answer.
        let name = FullName::with_schema("extension schema", "_custom_vector");
        let definition = TypeDefinition::builtin(&name, fact);
        context.set_get_type_impl_result(&name, &definition);
        let reference = if dynamic {
            TypeReference::dynamic(&definition)
        } else {
            TypeReference::concrete_type_ref(&name, false)
        };
        let reference = if array {
            reference.array_type()
        } else {
            reference
        };
        assert_eq!(reference.collation_capability(&context), fact);
        assert_eq!(context.reported_problem_count(), 0);
    }

    #[rstest::rstest]
    fn follows_nested_domains_and_arrays(
        #[values(Some(true), Some(false), None)] fact: Option<bool>,
        #[values(false, true)] array_base: bool,
        #[values(false, true)] array_domain: bool,
        #[values(false, true)] dynamic: bool,
    ) {
        let mut context = TestParseContext::default();
        let base_name = FullName::with_schema("extension", "base");
        let base = TypeReference::concrete_type_ref(&base_name, array_base);
        context.set_get_type_impl_result(&base_name, &TypeDefinition::builtin(&base_name, fact));
        let first =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "first"), false);
        let second =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "second"), false);
        let first_definition = TypeDefinition::from(&CreateDomain::new(&first, &Some(base)));
        context.set_get_type_impl_result(
            first.full_name().expect("nominal type identity"),
            &first_definition,
        );
        let second_definition = TypeDefinition::from(&CreateDomain::new(&second, &Some(first)));
        context.set_get_type_impl_result(
            second.full_name().expect("nominal type identity"),
            &second_definition,
        );
        let reference = if dynamic {
            TypeReference::dynamic(&second_definition)
        } else {
            second
        };
        let reference = if array_domain {
            reference.array_type()
        } else {
            reference
        };
        assert_eq!(reference.collation_capability(&context), fact);
    }

    #[rstest::rstest]
    #[case::missing_base(None)]
    #[case::missing_definition(Some("missing"))]
    #[case::cycle(Some("cycle"))]
    fn unresolved_and_cyclic_domains_have_no_fact(#[case] base: Option<&str>) {
        let mut context = TestParseContext::default();
        let reference =
            TypeReference::concrete_type_ref(&FullName::with_schema("public", "cycle"), false);
        let base = base.map(|name| {
            TypeReference::concrete_type_ref(&FullName::with_schema("public", name), false)
        });
        let domain = TypeDefinition::from(&CreateDomain::new(&reference, &base));
        context.set_get_type_impl_result(
            reference.full_name().expect("nominal type identity"),
            &domain,
        );
        assert_eq!(reference.collation_capability(&context), None);
        assert_eq!(
            TypeReference::dynamic(&domain).collation_capability(&context),
            None
        );
    }

    #[test]
    #[cfg(feature = "sqlite")]
    fn other_dialects_do_not_expose_postgres_facts() {
        let context = TestParseContext::default().with_dialect(Dialect::sqlite());
        let reference = TypeReference::dynamic(&TypeDefinition::builtin(
            &FullName::with_schema("pg_catalog", "text"),
            Some(true),
        ));
        assert_eq!(reference.collation_capability(&context), None);
    }
}

impl TypeReference {
    pub(super) fn collation_capability_in(
        &self,
        context: &impl ParseContext,
        visited: &mut HashSet<FullName>,
    ) -> Option<bool> {
        match self {
            Self::Unresolved(_) | Self::Bound(_) => {
                self.nominal_collation_capability(context, visited)
            }
            Self::Dynamic(reference) => reference
                .type_definition()
                .collation_capability_in(context, visited),
            Self::Failed(_) => None,
        }
    }

    fn nominal_collation_capability(
        &self,
        context: &impl ParseContext,
        visited: &mut HashSet<FullName>,
    ) -> Option<bool> {
        if self.is_array() == Some(true) {
            return self
                .element_type()
                .collation_capability_in(context, visited);
        }
        if !visited.insert(self.effective_name(context)?.clone()) {
            return None;
        }
        self.definition_from_catalog(context)?
            .collation_capability_in(context, visited)
    }
}

impl TypeReference {
    pub(crate) fn rename_relation(&mut self, old: &TableName, new: &TableName) {
        if let Self::Dynamic(value) = self {
            value.rename_relation(old, new);
        }
        if let Self::Unresolved(value) = self
            && value.full_name() == old.full_name()
        {
            *self = Self::concrete_type_ref(new.full_name(), value.is_array());
        }
    }

    /// create a reference for dynamic type
    #[must_use]
    pub fn dynamic(type_def: &TypeDefinition) -> Self {
        Self::Dynamic(DynamicTypeReference::new(type_def))
    }
}

#[cfg(test)]
mod test_dynamic_identity {
    use crate::{
        names::FullName,
        sem::{PgBuiltInType, TypeDefinition, TypeReference},
        test_helpers::{TestParseContext, dynamic_types::record},
    };

    #[rstest::rstest]
    fn anonymous_identity_retains_definition_and_elements(#[values(false, true)] array: bool) {
        let row = record(&PgBuiltInType::int4());
        let reference = if array { row.array_type() } else { row.clone() };
        assert_eq!(reference.full_name(), None);
        assert_eq!(reference.is_array(), Some(array));
        assert_eq!(reference.is_record(), !array);
        assert_eq!(reference.type_definition().unwrap().type_reference(), None);
        let restored: TypeReference =
            ::serde_json::from_str(&::serde_json::to_string(&reference).unwrap()).unwrap();
        assert_eq!(restored, reference);
        if array {
            assert_eq!(reference.element_type(), row);
        } else {
            let context = TestParseContext::default();
            let columns = reference.row_columns(&context).unwrap();
            assert_eq!(
                columns.column_at(0).unwrap().get_type(),
                Some(&PgBuiltInType::int4())
            );
            let implicit = TypeDefinition::implicit_composite(&columns);
            assert_eq!(implicit.full_name(), None);
            assert_eq!(implicit.type_reference(), None);
            assert!(reference.matches_structure(&TypeReference::dynamic(&implicit), &context));
        }
    }

    #[rstest::rstest]
    #[case::row(false)]
    #[case::array(true)]
    fn anonymous_types_are_neither_ranges_nor_placeholders(#[case] array: bool) {
        let row = record(&PgBuiltInType::int4());
        let reference = if array { row.array_type() } else { row };
        assert!(!reference.is_range(&TestParseContext::default()));
        assert!(!reference.is_multi_range(&TestParseContext::default()));
        assert!(!reference.is_simple_infer_arg());
        assert!(!reference.is_common_infer_arg());
        assert!(!reference.is_any_element());
        assert!(!reference.is_any_array());
        assert!(!reference.is_any_non_array());
        assert!(!reference.is_any_range());
        assert!(!reference.is_any_multi_range());
        assert!(!reference.is_any_compatible());
        assert!(!reference.is_any_compatible_array());
        assert!(!reference.is_any_compatible_non_array());
        assert!(!reference.is_any_compatible_range());
        assert!(!reference.is_any_compatible_multi_range());
        let mut fixed = reference.clone();
        fixed.apply_simple_infer_result(&PgBuiltInType::text());
        fixed.apply_common_infer_result(&PgBuiltInType::text());
        assert_eq!(fixed, reference);
    }

    #[rstest::rstest]
    #[case::scalar("int4", false, false, false)]
    #[case::record("record", true, false, false)]
    #[case::range("int4range", false, true, false)]
    #[case::multirange("int4multirange", false, false, true)]
    fn owned_nominal_classification_uses_its_definition(
        #[case] name: &str,
        #[case] record: bool,
        #[case] range: bool,
        #[case] multirange: bool,
    ) {
        let name = FullName::with_schema("pg_catalog", name);
        let reference = TypeReference::dynamic(&TypeDefinition::builtin(&name, None));
        assert_eq!(reference.full_name(), Some(&name));
        assert_eq!(reference.to_string(), name.to_string());
        assert_eq!(reference.is_record(), record);
        assert_eq!(reference.is_range(&TestParseContext::default()), range);
        assert_eq!(
            reference.is_multi_range(&TestParseContext::default()),
            multirange
        );
    }
}

impl TypeReference {
    /// Nominal identity, or `None` for an anonymous row or structural array.
    /// Owned named definitions retain their actual catalog name.
    #[must_use]
    pub fn full_name(&self) -> Option<&FullName> {
        match self {
            Self::Unresolved(c) => Some(c.full_name()),
            Self::Bound(_) | Self::Failed(_) => None,
            Self::Dynamic(d) => d.type_definition().full_name(),
        }
    }

    /// Construct an array retaining this element's nominal or structural identity.
    /// PostgreSQL dimensions do not introduce additional array type identities.
    #[must_use]
    pub fn array_type(&self) -> Self {
        if self.is_array() == Some(true) {
            return self.clone();
        }
        match self {
            Self::Unresolved(value) => Self::concrete_type_ref(value.full_name(), true),
            Self::Failed(value) => {
                Self::Failed(ConcreteTypeReference::new(value.full_name(), true))
            }
            Self::Bound(BoundTypeReference { id, .. }) => Self::Bound(BoundTypeReference {
                id: *id,
                array: true,
            }),
            Self::Dynamic(_) => Self::dynamic(&TypeDefinition::array(self)),
        }
    }
}

#[cfg(test)]
mod test_array_identity {

    use crate::{
        sem::{PgBuiltInType, pg_type::type_ref::TypeReference},
        test_helpers::dynamic_types::record,
    };

    #[test]
    fn dynamic_array_preserves_element_identity_and_serialization() -> testresult::TestResult {
        let element = record(&PgBuiltInType::int4());
        let array = element.array_type();
        assert!(array.is_dynamic());
        assert_eq!(array.is_array(), Some(true));
        assert!(!array.is_record());
        assert_eq!(array.element_type(), element);
        assert_eq!(array.array_type(), array);
        assert_ne!(array, record(&PgBuiltInType::text()).array_type());
        let encoded = ::serde_json::to_string(&array)?;
        let decoded: TypeReference = ::serde_json::from_str(&encoded)?;
        assert_eq!(decoded, array);
        assert_eq!(decoded.element_type(), element);
        Ok(())
    }

    #[test]
    fn named_arrays_keep_the_existing_serialized_representation() -> testresult::TestResult {
        let array = PgBuiltInType::int4().array_type();
        assert_eq!(array, TypeReference::from_master_type_name("_int4"));
        assert_eq!(
            ::serde_json::to_value(&array)?,
            ::serde_json::to_value(TypeReference::from_master_type_name("_int4"))?
        );
        assert_eq!(array.element_type(), PgBuiltInType::int4());
        Ok(())
    }
}

impl TypeReference {
    /// get type definition when owned
    #[must_use]
    pub fn type_definition(&self) -> Option<&TypeDefinition> {
        match self {
            Self::Unresolved(_) | Self::Bound(_) | Self::Failed(_) => None,
            Self::Dynamic(d) => Some(d.type_definition()),
        }
    }

    pub(crate) fn definition_from_catalog<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> Option<&'a Type> {
        context.type_reference_definition(self)
    }

    pub(crate) fn definition_display<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> Option<&'a dyn std::fmt::Display> {
        if let Some(owned) = self.type_definition() {
            Some(owned)
        } else {
            Some(self.definition_from_catalog(context)?)
        }
    }

    pub(crate) fn category(&self, context: &impl ParseContext) -> Option<TypeCategory> {
        if let Some(owned) = self.type_definition() {
            owned.category(context)
        } else {
            self.definition_from_catalog(context)?.category(context)
        }
    }

    pub(crate) fn definition_columns(
        &self,
        context: &impl ParseContext,
    ) -> Option<SemColumnCollection> {
        if let Some(owned) = self.type_definition() {
            owned.row_columns(context)
        } else {
            self.definition_from_catalog(context)?.row_columns(context)
        }
    }

    pub(crate) fn row_table_name(&self, context: &impl ParseContext) -> Option<TableName> {
        if let Some(owned) = self.type_definition() {
            owned.row_table_name(context)
        } else {
            self.definition_from_catalog(context)?
                .row_table_name(context)
        }
    }

    pub(crate) fn typed_table_columns(
        &self,
        context: &impl ParseContext,
    ) -> Option<SemColumnCollection> {
        if let Some(owned) = self.type_definition() {
            owned.typed_table_columns()
        } else {
            self.definition_from_catalog(context)?.typed_table_columns()
        }
    }

    pub(crate) fn domain<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a CreateDomain> {
        match self.type_definition() {
            Some(TypeDefinition::Domain(value)) => Some(value),
            Some(_) => None,
            None => self.definition_from_catalog(context)?.domain(),
        }
    }

    pub(crate) fn composite<'a>(
        &'a self,
        context: &'a impl ParseContext,
    ) -> Option<&'a CreateCompositeType> {
        match self.type_definition() {
            Some(TypeDefinition::CompositeType(value)) => Some(value),
            Some(_) => None,
            None => self.definition_from_catalog(context)?.composite(),
        }
    }

    pub(crate) fn is_shell(&self, context: &impl ParseContext) -> bool {
        if let Some(owned) = self.type_definition() {
            owned.is_shell()
        } else {
            self.definition_from_catalog(context)
                .is_some_and(Type::is_shell)
        }
    }

    pub(crate) fn intrinsic_category(&self, context: &impl ParseContext) -> Option<TypeCategory> {
        if let Some(owned) = self.type_definition() {
            owned.intrinsic_category()
        } else {
            self.definition_from_catalog(context)?.intrinsic_category()
        }
    }

    pub(crate) fn layout_and_storage(
        &self,
        context: &impl ParseContext,
    ) -> Option<(PhysicalTypeLayout, Option<TypeStorage>)> {
        if let Some(owned) = self.type_definition() {
            Some((owned.physical_layout().unwrap_or_default(), owned.storage()))
        } else {
            let installed = self.definition_from_catalog(context)?;
            Some((
                installed.physical_layout().unwrap_or_default(),
                installed.storage(),
            ))
        }
    }

    pub(crate) fn has_structural_ordering(&self, context: &impl ParseContext) -> bool {
        if let Some(owned) = self.type_definition() {
            owned.has_structural_ordering()
        } else {
            self.definition_from_catalog(context)
                .is_some_and(Type::has_structural_ordering)
        }
    }

    pub(crate) fn row_columns(&self, context: &impl ParseContext) -> Option<SemColumnCollection> {
        let base = context.composite_member_base(self)?;
        if base.is_array() == Some(true) {
            return None;
        }
        base.definition_columns(context)
    }

    pub(crate) fn owned_row_columns(&self) -> Option<SemColumnCollection> {
        if self.is_array() == Some(true) {
            return None;
        }
        self.type_definition()?.owned_row_columns()
    }

    /// Classify an invalid member access without replacing the original type.
    pub(crate) fn member_access_problem(
        &self,
        context: &impl ParseContext,
        member: &str,
    ) -> Option<AnalysisProblem> {
        let base = context.composite_member_base(self)?;
        if self.row_columns(context).is_some()
            || (base.is_array() != Some(true) && base.is_record())
        {
            Some(AnalysisProblem::composite_type_field_not_found(
                self.diagnostic_type(context),
                member,
            ))
        } else {
            Some(AnalysisProblem::member_access_requires_composite_type(
                sql_fun_core::analysis_problem::FullName::new(
                    &self
                        .effective_name(context)
                        .map_or_else(|| self.to_string(), ToString::to_string),
                ),
                member,
            ))
        }
    }

    pub(crate) fn assignment_match_context(
        &self,
        target: &Self,
        context: &impl ParseContext,
    ) -> Option<SemCastContext> {
        if self.is_dynamic() || target.is_dynamic() {
            self.implicit_match_context(target, context)
        } else {
            context
                .get_assignment_cast(self, target)
                .map(|cast| cast.context())
        }
    }

    pub(crate) fn implicit_match_context(
        &self,
        target: &Self,
        context: &impl ParseContext,
    ) -> Option<SemCastContext> {
        if self.is_dynamic() || target.is_dynamic() {
            let accepts_record = *target == Self::from_master_type_name("record")
                && self
                    .type_definition()
                    .is_some_and(|definition| definition.structural_columns().is_some());
            if accepts_record || self.matches_structure(target, context) {
                Some(SemCastContext::no_conversion())
            } else {
                None
            }
        } else {
            context
                .get_implicit_cast(self, target)
                .map(|cast| cast.context())
        }
    }
}

#[cfg(test)]
mod test_dynamic_matching {
    use crate::{
        sem::{
            CreateCompositeType, PgBuiltInType, TypeDefinition,
            create_comp_type::{CompositeFieldCollection, CompositeFieldDefinition},
            pg_type::type_ref::TypeReference,
        },
        test_helpers::{TestParseContext, dynamic_types::record},
    };

    #[test]
    fn anonymous_record_accepts_generic_record_without_cast_master() {
        let mut context = TestParseContext::default();
        let source = record(&PgBuiltInType::int4());
        let target = TypeReference::from_master_type_name("record");
        context.set_get_implicit_cast_result(&source, &target, None);
        assert!(source.implicit_match_context(&target, &context).is_some());
        assert!(!source.matches_structure(&target, &context));
    }

    #[rstest::rstest]
    fn dynamic_matching_uses_structure_instead_of_cast_master(
        #[values(false, true)] arrays: bool,
        #[values(false, true)] dynamic_target: bool,
        #[values(false, true)] reverse: bool,
        #[values(false, true)] matching: bool,
    ) {
        use crate::{
            names::FullName,
            sem::{CastContext, CastDefinition},
            test_helpers::TestParseContext,
        };

        let mut context = TestParseContext::default();
        let source = record(&PgBuiltInType::int4());
        let field_type = if matching {
            PgBuiltInType::int4()
        } else {
            PgBuiltInType::text()
        };
        let mut fields = CompositeFieldCollection::default();
        fields.push(CompositeFieldDefinition::new(
            "different_name",
            &Some(field_type),
            &None,
        ));
        let target = if dynamic_target {
            TypeReference::dynamic(&TypeDefinition::from(&CreateCompositeType::from_fields(
                &fields,
            )))
        } else {
            let name = FullName::with_schema("public", "row_type");
            let definition = TypeDefinition::from(&CreateCompositeType::new(&name, &fields));
            context.set_get_type_impl_result(&name, &definition);
            TypeReference::from_full_name(name)
        };
        let (source, target) = if arrays {
            (source.array_type(), target.array_type())
        } else {
            (source, target)
        };
        let (source, target) = if reverse {
            (target, source)
        } else {
            (source, target)
        };
        let expected = matching && dynamic_target;
        // A deliberately contradictory catalog answer proves that Dynamic
        // operands are evaluated without consulting the cast master.
        context.set_get_implicit_cast_result(
            &source,
            &target,
            if expected {
                None
            } else {
                Some(CastDefinition::new(CastContext::implicit()))
            },
        );
        assert_eq!(
            source.implicit_match_context(&target, &context).is_some(),
            expected
        );
    }

    #[rstest::rstest]
    #[case::same_definition("row_type", "int4", true)]
    #[case::different_name("other_type", "int4", false)]
    #[case::different_field("row_type", "text", false)]
    fn loaded_nominal_types_compare_definitions_without_cast_lookup(
        #[case] target_name: &str,
        #[case] field_type: &str,
        #[case] expected: bool,
        #[values(false, true)] arrays: bool,
        #[values(false, true)] reverse: bool,
    ) {
        use crate::{
            names::FullName,
            sem::{CastContext, CastDefinition},
            test_helpers::TestParseContext,
        };

        let mut context = TestParseContext::default();
        let name = FullName::with_schema("public", "row_type");
        let mut fields = CompositeFieldCollection::default();
        fields.push(CompositeFieldDefinition::new(
            "n",
            &Some(PgBuiltInType::int4()),
            &None,
        ));
        let source = TypeReference::dynamic(&TypeDefinition::from(&CreateCompositeType::new(
            &name, &fields,
        )));
        let target_name = FullName::with_schema("public", target_name);
        let mut fields = CompositeFieldCollection::default();
        fields.push(CompositeFieldDefinition::new(
            "n",
            &Some(TypeReference::from_master_type_name(field_type)),
            &None,
        ));
        context.set_get_type_impl_result(
            &target_name,
            &TypeDefinition::from(&CreateCompositeType::new(&target_name, &fields)),
        );
        let target = TypeReference::from_full_name(target_name);
        let (source, target) = if arrays {
            (source.array_type(), target.array_type())
        } else {
            (source, target)
        };
        let (source, target) = if reverse {
            (target, source)
        } else {
            (source, target)
        };
        context.set_get_implicit_cast_result(
            &source,
            &target,
            if expected {
                None
            } else {
                Some(CastDefinition::new(CastContext::implicit()))
            },
        );
        assert_eq!(
            source.implicit_match_context(&target, &context).is_some(),
            expected
        );
    }
}

impl TypeReference {
    /// Structural evidence available without a borrowed catalog. Named types
    /// still require identity; anonymous records compare positional field types.
    pub(crate) fn implicit_match_owned(&self, target: &Self) -> bool {
        if *target == Self::from_master_type_name("record")
            && self
                .type_definition()
                .is_some_and(TypeDefinition::is_anonymous_record)
        {
            return true;
        }
        self.matches_owned_structure(target)
    }

    pub(super) fn matches_owned_structure(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        if !self.is_dynamic() && !other.is_dynamic() {
            return false;
        }
        if self.is_array() == Some(true) || other.is_array() == Some(true) {
            return self.is_array() == Some(true)
                && other.is_array() == Some(true)
                && self
                    .element_type()
                    .matches_owned_structure(&other.element_type());
        }
        self.type_definition()
            .zip(other.type_definition())
            .is_some_and(|(left, right)| {
                left.matches_structure_with(right, Self::matches_owned_structure)
            })
    }

    // Structural matching is separate from catalog cast lookup: anonymous
    // definitions cannot be used as keys in the cast master.
    pub(crate) fn matches_structure(&self, other: &Self, context: &impl ParseContext) -> bool {
        if self == other {
            return true;
        }
        if !self.is_dynamic() && !other.is_dynamic() {
            return false;
        }
        if self.is_array() == Some(true) || other.is_array() == Some(true) {
            return self.is_array() == Some(true)
                && other.is_array() == Some(true)
                && self
                    .element_type()
                    .matches_structure(&other.element_type(), context);
        }
        match (self.type_definition(), other.type_definition()) {
            (Some(left), Some(right)) => left.matches_structure(right, context),
            (Some(owned), None) => other
                .definition_from_catalog(context)
                .is_some_and(|ty| ty.matches_structure(owned, context)),
            (None, Some(owned)) => self
                .definition_from_catalog(context)
                .is_some_and(|ty| ty.matches_structure(owned, context)),
            (None, None) => false,
        }
    }

    /// type is array?
    #[must_use]
    pub fn is_array(&self) -> Option<bool> {
        match self {
            Self::Unresolved(c) | Self::Failed(c) => Some(c.is_array()),
            Self::Bound(BoundTypeReference { array, .. }) => Some(*array),
            Self::Dynamic(d) => d.is_array(),
        }
    }

    /// get element type reference
    ///
    /// # Panics
    ///
    /// self requires array type
    ///
    #[must_use]
    pub fn element_type(&self) -> Self {
        match self {
            Self::Unresolved(c) => c.element_type(),
            Self::Failed(c) => Self::Failed(ConcreteTypeReference::new(c.full_name(), false)),
            Self::Bound(bound) => Self::bound_element(*bound),
            Self::Dynamic(value) => value
                .type_definition()
                .array_element()
                .expect("dynamic array definition")
                .clone(),
        }
    }

    fn bound_element(bound: BoundTypeReference) -> Self {
        assert!(bound.is_array(), "requires an array reference");
        Self::bound(bound.id(), false)
    }

    /// is record type?
    #[must_use]
    pub fn is_record(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_record(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(value) => {
                value.type_definition().is_anonymous_record()
                    || value
                        .type_definition()
                        .type_reference()
                        .is_some_and(Self::is_record)
            }
        }
    }

    /// create a type reference to named type
    #[must_use]
    pub fn from_full_name(full_name: FullName) -> Self {
        Self::Unresolved(ConcreteTypeReference::new(&full_name, false))
    }

    /// coverts type name with '_' as array
    #[must_use]
    pub fn from_master_type_name(name: &str) -> Self {
        Self::Unresolved(ConcreteTypeReference::from_master_type_name(name))
    }

    /// create concrete type reference
    #[must_use]
    pub fn concrete_type_ref(full_name: &FullName, is_array: bool) -> Self {
        Self::Unresolved(ConcreteTypeReference::new(full_name, is_array))
    }

    /// Whether this scalar reference has a range name in the effective catalog.
    #[must_use]
    pub fn is_range(&self, context: &impl ParseContext) -> bool {
        self.is_array() != Some(true)
            && self.effective_name(context).is_some_and(FullName::is_range)
    }

    /// Whether this scalar reference has a multirange name in the effective catalog.
    #[must_use]
    pub fn is_multi_range(&self, context: &impl ParseContext) -> bool {
        self.is_array() != Some(true)
            && self
                .effective_name(context)
                .is_some_and(FullName::is_multi_range)
    }

    /// type is simple inference arg
    #[must_use]
    pub fn is_simple_infer_arg(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_simple_infer_arg(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_simple_infer_arg),
        }
    }

    /// type is common inference arg
    #[must_use]
    pub fn is_common_infer_arg(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_common_infer_arg(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_common_infer_arg),
        }
    }

    /// type is just `anyelement`
    #[must_use]
    pub fn is_any_element(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_element(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_element),
        }
    }

    /// type is just `anyarrry`
    #[must_use]
    pub fn is_any_array(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_array(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_array),
        }
    }

    /// type is just `anynonarray`
    #[must_use]
    pub fn is_any_non_array(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_non_array(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_non_array),
        }
    }

    /// type is just `anyrange`
    #[must_use]
    pub fn is_any_range(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_range(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_range),
        }
    }

    /// type is just `anymultirange`
    #[must_use]
    pub fn is_any_multi_range(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_multi_range(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_multi_range),
        }
    }

    /// type is just `anycompatible`
    #[must_use]
    pub fn is_any_compatible(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_compatible(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_compatible),
        }
    }

    /// type is just `anycompatiblearray`
    #[must_use]
    pub fn is_any_compatible_array(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_compatible_array(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_compatible_array),
        }
    }

    /// type is just `anycompatiblenonarray`
    #[must_use]
    pub fn is_any_compatible_non_array(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_compatible_non_array(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_compatible_non_array),
        }
    }

    /// type is just `anycompatiblerange`
    #[must_use]
    pub fn is_any_compatible_range(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_compatible_range(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_compatible_range),
        }
    }

    /// type is just `anycompatiblemultirange`
    #[must_use]
    pub fn is_any_compatible_multi_range(&self) -> bool {
        match self {
            Self::Unresolved(c) => c.is_any_compatible_multi_range(),
            Self::Bound(_) | Self::Failed(_) => false,
            Self::Dynamic(d) => d
                .type_definition()
                .type_reference()
                .is_some_and(Self::is_any_compatible_multi_range),
        }
    }

    /// Substitute a simple-family placeholder, retaining owned result definitions.
    /// Fixed types are unchanged.
    pub fn apply_simple_infer_result(&mut self, infer_result_type: &Self) {
        if self.is_any_element() || self.is_any_non_array() {
            *self = infer_result_type.clone();
        } else if self.is_any_array() {
            *self = infer_result_type.array_type();
        }
    }

    /// Substitute a common-family placeholder, retaining owned result definitions.
    /// Fixed types are unchanged.
    pub fn apply_common_infer_result(&mut self, infer_result_type: &Self) {
        if self.is_any_compatible() || self.is_any_compatible_non_array() {
            *self = infer_result_type.clone();
        } else if self.is_any_compatible_array() {
            *self = infer_result_type.array_type();
        }
    }
}

#[cfg(test)]
mod test_structural_substitution {

    use crate::{
        sem::{PgBuiltInType, pg_type::type_ref::TypeReference},
        test_helpers::dynamic_types::record,
    };

    #[rstest::rstest]
    #[case::element("anyelement", false, false)]
    #[case::array("anyarray", false, true)]
    #[case::nonarray("anynonarray", false, false)]
    #[case::compatible("anycompatible", true, false)]
    #[case::compatible_array("anycompatiblearray", true, true)]
    #[case::compatible_nonarray("anycompatiblenonarray", true, false)]
    fn substitution_keeps_anonymous_type_components(
        #[case] name: &str,
        #[case] common: bool,
        #[case] array: bool,
    ) {
        let element = record(&PgBuiltInType::int4());
        let mut placeholder = TypeReference::from_master_type_name(name);
        if common {
            placeholder.apply_common_infer_result(&element);
        } else {
            placeholder.apply_simple_infer_result(&element);
        }
        let expected = if array { element.array_type() } else { element };
        assert_eq!(placeholder, expected);
    }
}

#[cfg(test)]
mod test_owned_substitution {
    use crate::{
        names::FullName,
        sem::{PgBuiltInType, TypeDefinition, TypeReference},
        test_helpers::dynamic_types::record,
    };

    #[rstest::rstest]
    #[case::simple_element("anyelement", false, false)]
    #[case::simple_array("anyarray", false, true)]
    #[case::simple_nonarray("anynonarray", false, false)]
    #[case::common_element("anycompatible", true, false)]
    #[case::common_array("anycompatiblearray", true, true)]
    #[case::common_nonarray("anycompatiblenonarray", true, false)]
    fn owned_placeholders_preserve_structural_substitution(
        #[case] placeholder: &str,
        #[case] common: bool,
        #[case] array: bool,
    ) {
        let name = FullName::with_schema("pg_catalog", placeholder);
        let mut reference = TypeReference::dynamic(&TypeDefinition::builtin(&name, None));
        assert_eq!(reference.is_common_infer_arg(), common);
        assert_eq!(reference.is_simple_infer_arg(), !common);
        let row = record(&PgBuiltInType::int4());
        if common {
            reference.apply_common_infer_result(&row);
        } else {
            reference.apply_simple_infer_result(&row);
        }
        assert_eq!(reference, if array { row.array_type() } else { row });
    }
}

impl TypeReference {
    /// type is dynamic
    #[must_use]
    pub const fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(_))
    }
}

impl std::fmt::Display for TypeReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unresolved(c) | Self::Failed(c) => write!(f, "{c}"),
            Self::Bound(BoundTypeReference { .. }) => f.write_str("<catalog type>"),
            Self::Dynamic(d) => d.type_definition().fmt(f),
        }
    }
}

#[cfg(test)]
mod dynamic_display_tests {
    use crate::{
        sem::{ColumnCollection, PgBuiltInType, TypeDefinition, TypeReference},
        test_helpers::dynamic_types::record,
    };

    #[rstest::rstest]
    #[case::row(false, "row(pg_catalog.int4)")]
    #[case::array(true, "row(pg_catalog.int4)[]")]
    fn structural_display_is_diagnostic_text(#[case] array: bool, #[case] expected: &str) {
        let row = record(&PgBuiltInType::int4());
        let reference = if array { row.array_type() } else { row };
        assert_eq!(reference.to_string(), expected);
        assert_eq!(record(&reference).to_string(), format!("row({expected})"));
        let empty = TypeDefinition::implicit_composite(&ColumnCollection::default());
        assert_eq!(TypeReference::dynamic(&empty).to_string(), "row()");
    }
}

impl std::str::FromStr for TypeReference {
    type Err = AnalysisError;

    /// Read canonical concrete type spelling, preserving quoted suffixes.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (name, is_array) = if let Some(name) = value.strip_suffix("[]") {
            (name, true)
        } else {
            (value, false)
        };
        Ok(Self::concrete_type_ref(
            &name.parse::<FullName>()?,
            is_array,
        ))
    }
}

#[cfg(test)]
mod canonical_type_tests {
    use crate::{names::FullName, sem::pg_type::type_ref::TypeReference};

    #[rstest::rstest]
    #[case::plain(FullName::with_schema("fixture", "item"))]
    #[case::dot(FullName::with_schema("a.b", "item"))]
    #[case::quote(FullName::with_schema("a", "b\"c"))]
    #[case::literal_array_suffix(FullName::with_schema("a", "item[]"))]
    #[case::catalog(FullName::with_catalog("db", "a.b", "c"))]
    fn preserves_type_identity(
        #[case] name: FullName,
        #[values(false, true)] array: bool,
    ) -> testresult::TestResult {
        let reference = TypeReference::concrete_type_ref(&name, array);
        assert_eq!(reference.to_string().parse::<TypeReference>()?, reference);
        assert_ne!(
            reference.to_string(),
            TypeReference::concrete_type_ref(&name, !array).to_string()
        );
        Ok(())
    }

    #[test]
    fn scalar_array_spelling_is_not_an_array() {
        let scalar = TypeReference::concrete_type_ref(&FullName::with_schema("a", "item[]"), false);
        let array = TypeReference::concrete_type_ref(&FullName::with_schema("a", "item"), true);
        assert_ne!(scalar.to_string(), array.to_string());
    }
}

impl TypeReference {
    /// Directional PostgreSQL binary coercion used by declaration binding.
    pub(crate) fn is_binary_coercible_to(
        &self,
        target: &Self,
        context: &impl ParseContext,
    ) -> bool {
        if self.same_catalog_type(target, context) {
            return true;
        }
        let Some(source) = self.domain_base_type(context) else {
            return false;
        };
        if source.same_catalog_type(target, context) {
            return true;
        }
        if let Some(name) = target.effective_name(context)
            && name
                .schema()
                .is_some_and(|schema| schema.as_str() == "pg_catalog")
        {
            let (composite, enumeration) = if let Some(ty) = source.type_definition() {
                (
                    ty.is_composite_type() || ty.is_relation_type(),
                    matches!(ty, TypeDefinition::Enum(_)),
                )
            } else if let Some(ty) = source.definition_from_catalog(context) {
                (
                    ty.is_composite_type() || ty.is_relation_type(),
                    ty.enum_definition().is_some(),
                )
            } else {
                (false, false)
            };
            let is_array = context.get_array_item_type(&source).is_some();
            let accepts = match (name.name().as_str(), target.is_array() == Some(true)) {
                ("any" | "anyelement" | "anycompatible", false) => true,
                ("anyarray" | "anycompatiblearray", false) => is_array,
                ("anynonarray" | "anycompatiblenonarray", false) => !is_array,
                ("anyenum", false) => !is_array && enumeration,
                ("anyrange" | "anycompatiblerange", false) => {
                    source.accepts_builtin_range_family(context, false)
                }
                ("anymultirange" | "anycompatiblemultirange", false) => {
                    source.accepts_builtin_range_family(context, true)
                }
                ("record", array) => composite && array == is_array,
                _ => false,
            };
            if accepts {
                return true;
            }
        }
        context.has_bound_cast(&source, target)
            && context
                .get_implicit_cast(&source, target)
                .is_some_and(|cast| cast.is_implicit_binary())
    }

    /// Resolve domain layers without erasing array element or source identity.
    fn accepts_builtin_range_family(&self, context: &impl ParseContext, multirange: bool) -> bool {
        let has_range_kind = if multirange {
            self.is_multi_range(context)
        } else {
            self.is_range(context)
        };
        has_range_kind
            && self
                .builtin_category(context)
                .is_some_and(|kind| kind.code() == 'R')
    }

    pub(crate) fn builtin_category(&self, context: &impl ParseContext) -> Option<TypeCategory> {
        if let Some(ty) = self.type_definition() {
            if ty.is_builtin() {
                return ty.intrinsic_category();
            }
        } else if let Some(ty) = self.definition_from_catalog(context)
            && ty.is_builtin()
        {
            return ty.intrinsic_category();
        }
        None
    }

    /// Missing domain bases and cycles cannot establish coercion eligibility.
    pub(crate) fn domain_base_type(&self, context: &impl ParseContext) -> Option<Self> {
        let mut base = self.clone();
        let mut seen = std::collections::HashSet::new();
        loop {
            if base.is_dynamic() || base.is_array() == Some(true) {
                return Some(base);
            }
            if !seen.insert(base.clone()) {
                return None;
            }
            let definition = match &base {
                Self::Bound(BoundTypeReference { id, .. }) => {
                    Some(context.catalog_type_definition(*id)?)
                }
                _ => context.get_type_impl(base.full_name()?),
            };
            let Some(definition) = definition else {
                // Ordinary names may be handled by cast lookup; a declared
                // domain, however, must reference an existing base definition.
                return if base == *self { Some(base) } else { None };
            };
            if !definition.is_domain() {
                return Some(base);
            }
            base = definition.domain_base()?.clone();
        }
    }
}

impl TypeReference {
    pub(crate) fn from_ast(ast: &TypeName) -> Result<Self, AnalysisError> {
        Ok(Self::concrete_type_ref(
            &FullName::from_ast_name(ast.name())?,
            !ast.array_bounds().is_empty(),
        ))
    }
}

impl TypeReference {
    pub(crate) fn rule_shape_needs_modifiers(&self, context: &impl ParseContext) -> bool {
        if self.is_dynamic() {
            return false;
        }
        let Some(name) = self.effective_name(context) else {
            return false;
        };
        name.schema()
            .is_some_and(|schema| schema.as_str() == "pg_catalog")
            && matches!(
                name.name().as_str(),
                "varchar"
                    | "bpchar"
                    | "numeric"
                    | "time"
                    | "timetz"
                    | "timestamp"
                    | "timestamptz"
                    | "interval"
                    | "bit"
                    | "varbit"
            )
    }
}

impl TypeReference {
    /// Inconsistent type reference.
    #[track_caller]
    #[must_use]
    pub fn canonicalize_error(&self) -> AnalysisError {
        todo!()
    }
}

impl TypeReference {
    pub(crate) fn from_percent_type(
        result: &TypeName,
        context: &impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let Some((column, relation)) = result.name().parts().split_last() else {
            return Ok(None);
        };
        let relation = FullName::from_ast_name(&Name::from_parts(relation))?;
        let column = ColumnName::from(column.as_str());
        if let Some(table) = context.get_table(&TableName::from(relation.clone())) {
            let Some(definition) = table.get_column_def(&column) else {
                return Ok(None);
            };
            return Ok(definition.get_type().cloned());
        }
        if let Some(view) = context.get_view(&ViewName::from_full_name(&relation))
            && let Some(definition) = view.get_column_def(&column)
        {
            return Ok(definition.get_type().cloned());
        }
        Ok(None)
    }
}

impl crate::sem::definition::Definition for TypeReference {
    fn serialize_definition<S: ::serde::Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        use ::serde::Serialize as _;

        match self {
            Self::Bound(bound) => {
                let Some(catalog) = catalog else {
                    return serializer.serialize_none();
                };
                let Some(name) = catalog.type_name_impl(bound.id()) else {
                    return serializer.serialize_none();
                };
                Self::concrete_type_ref(name, bound.is_array()).serialize(serializer)
            }
            _ => self.serialize(serializer),
        }
    }
}
