//! PostgreSQL conversion selection over immutable catalog declaration layers.

use std::collections::HashSet;

use crate::{
    ast::Dialect,
    catalog_objects::Cast,
    context::{CastDeclarationLayer, ParseContext},
    names::FullName,
    sem::{CastContext, ResolvedCast, TypeReference},
};

/// Semantic cast operations for the shared analysis environment.
pub trait CastResolution: ParseContext {
    /// Resolve an operation eligible for assignment coercion.
    fn get_assignment_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        CastResolver::new(self).get_assignment_cast(source, target)
    }

    /// Resolve an operation eligible for explicit coercion.
    fn get_explicit_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        CastResolver::new(self).get_explicit_cast(source, target)
    }

    /// Resolve an operation eligible for implicit coercion.
    fn get_implicit_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        CastResolver::new(self).get_implicit_cast(source, target)
    }

    /// Enumerate finite implicit targets derived from the source type.
    fn get_implicit_castable(&self, source: &TypeReference) -> HashSet<TypeReference> {
        CastResolver::new(self).get_implicit_castable(source)
    }

    /// Enumerate declaration-derived implicit sources for a known target.
    fn declared_implicit_cast_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        CastResolver::new(self).declared_implicit_cast_sources(target)
    }

    /// Enumerate eligible sources for explicit or implicit coercion.
    fn cast_sources(&self, target: &TypeReference, explicit: bool) -> HashSet<TypeReference> {
        CastResolver::new(self).cast_sources(target, explicit)
    }

    /// Enumerate sources that support assignment coercion to this target.
    fn assignment_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        let mut sources: HashSet<_> = self
            .cast_sources(target, true)
            .into_iter()
            .filter(|source| self.get_assignment_cast(source, target).is_some())
            .collect();
        sources.insert(target.clone());
        sources
    }
}

impl<T: ParseContext> CastResolution for T {}

// Retain the shared analysis environment when a lookup visits an inherited layer.
struct CastResolver<'a, C> {
    context: &'a C,
    catalog: CastDeclarationLayer<'a>,
}

impl<'a, C: ParseContext> CastResolver<'a, C> {
    fn new(context: &'a C) -> Self {
        Self {
            context,
            catalog: context.cast_declaration_layer(),
        }
    }

    const fn in_layer(&self, catalog: CastDeclarationLayer<'a>) -> Self {
        Self {
            context: self.context,
            catalog,
        }
    }

    fn get_assignment_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        match self.catalog.parent() {
            None => BuiltinCasts(self.in_layer(self.catalog)).get_assignment_cast(source, target),
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .get_assignment_cast(source, target),
        }
    }

    fn get_explicit_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        match self.catalog.parent() {
            None => BuiltinCasts(self.in_layer(self.catalog)).get_explicit_cast(source, target),
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .get_explicit_cast(source, target),
        }
    }

    fn get_implicit_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        match self.catalog.parent() {
            None => BuiltinCasts(self.in_layer(self.catalog)).get_implicit_cast(source, target),
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .get_implicit_cast(source, target),
        }
    }

    fn get_implicit_castable(&self, source: &TypeReference) -> HashSet<TypeReference> {
        match self.catalog.parent() {
            None => BuiltinCasts(self.in_layer(self.catalog)).get_implicit_castable(source),
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .get_implicit_castable(source),
        }
    }

    fn declared_implicit_cast_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        match self.catalog.parent() {
            None => {
                BuiltinCasts(self.in_layer(self.catalog)).declared_implicit_cast_sources(target)
            }
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .declared_implicit_cast_sources(target),
        }
    }

    fn cast_sources(&self, target: &TypeReference, explicit: bool) -> HashSet<TypeReference> {
        match self.catalog.parent() {
            None => BuiltinCasts(self.in_layer(self.catalog)).cast_sources(target, explicit),
            Some(parent) => SchemaCasts {
                layer: self.in_layer(self.catalog),
                parent: self.in_layer(parent),
            }
            .cast_sources(target, explicit),
        }
    }
}

struct BuiltinCasts<'a, C>(CastResolver<'a, C>);

impl<C: ParseContext> BuiltinCasts<'_, C> {
    fn get_assignment_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        let cast = self.get_explicit_cast(source, target)?;
        if cast.context().use_in_assignment() {
            return Some(cast);
        }
        let (name, array) = self.builtin_cast_type(target)?;
        if !array && matches!(name, "text" | "varchar" | "bpchar" | "name") {
            return Some(ResolvedCast::in_out(CastContext::Assignment));
        }
        None
    }

    fn declared_implicit_cast_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        // The implicit branch reads declared builtin casts, never the type catalog.
        self.cast_sources(target, false)
    }

    fn cast_sources(&self, target: &TypeReference, explicit: bool) -> HashSet<TypeReference> {
        let mut sources = HashSet::from([target.clone()]);
        for name in self.0.catalog.local_cast_sources() {
            let source = if target.is_array() == Some(true) {
                name.array_type()
            } else {
                name
            };
            let cast = if explicit {
                self.get_explicit_cast(&source, target)
            } else {
                self.get_implicit_cast(&source, target)
            };
            if cast.is_some() {
                sources.insert(source);
            }
        }
        for vector in ["int2vector", "oidvector"] {
            let source = TypeReference::from_master_type_name(vector);
            let cast = if explicit {
                self.get_explicit_cast(&source, target)
            } else {
                self.get_implicit_cast(&source, target)
            };
            if cast.is_some() {
                sources.insert(source);
            }
        }
        if explicit {
            sources.extend(
                self.0
                    .catalog
                    .type_references()
                    .into_iter()
                    .filter(|source| self.get_explicit_cast(source, target).is_some()),
            );
        }
        sources
    }

    fn get_explicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if !source_type.is_dynamic() && source_type.same_catalog_type(target_type, self.0.context) {
            return Some(ResolvedCast::identity());
        }
        let (source_local_name, source_array) = self.builtin_cast_type(source_type)?;
        let (target_local_name, target_array) = self.builtin_cast_type(target_type)?;
        if source_local_name == target_local_name && source_array == target_array {
            return Some(ResolvedCast::identity());
        }
        if source_array == target_array
            && let Some(cast) = self.declaration(source_local_name, target_local_name)
            && cast.use_in_explicit()
        {
            return Some(if source_array {
                cast.resolve_direct().array_elements()
            } else {
                cast.resolve_direct()
            });
        }
        if let Some(cast) = self.vector_array_cast(source_type, target_type, false) {
            return Some(cast);
        }
        // PostgreSQL find_coercion_pathway permits explicit I/O coercion
        // to or from the builtin string category even without a pg_cast row.
        let source_string =
            !source_array && matches!(source_local_name, "text" | "varchar" | "bpchar" | "name");
        let target_string =
            !target_array && matches!(target_local_name, "text" | "varchar" | "bpchar" | "name");
        if source_string || target_string {
            Some(ResolvedCast::in_out(CastContext::Explicit))
        } else {
            None
        }
    }

    fn get_implicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if !source_type.is_dynamic() && source_type.same_catalog_type(target_type, self.0.context) {
            return Some(ResolvedCast::identity());
        }
        let (source_local_name, source_array) = self.builtin_cast_type(source_type)?;
        let (target_local_name, target_array) = self.builtin_cast_type(target_type)?;
        if source_local_name == target_local_name && source_array == target_array {
            return Some(ResolvedCast::identity());
        }
        if source_array != target_array {
            return self.vector_array_cast(source_type, target_type, true);
        }

        let cast_def = self.declaration(source_local_name, target_local_name)?;

        if cast_def.use_in_implicit() {
            Some(if source_array {
                cast_def.resolve_direct().array_elements()
            } else {
                cast_def.resolve_direct()
            })
        } else {
            None
        }
    }

    fn get_implicit_castable(&self, source_type: &TypeReference) -> HashSet<TypeReference> {
        let mut results = HashSet::new();
        let Some((source_local_name, source_array)) = self.builtin_cast_type(source_type) else {
            return results;
        };
        results.insert(TypeReference::concrete_type_ref(
            &FullName::with_schema("pg_catalog", source_local_name),
            source_array,
        ));
        if !source_array && let Some(element) = self.0.catalog.get_array_item_type(source_type) {
            results.extend(
                self.get_implicit_castable(&element)
                    .into_iter()
                    .map(|ty| ty.array_type()),
            );
        }
        let source = TypeReference::from_master_type_name(source_local_name);
        for target in self.0.catalog.local_cast_targets(&source) {
            if self
                .0
                .catalog
                .local_declared_cast(&source, &target)
                .is_some_and(Cast::use_in_implicit)
            {
                results.insert(if source_array {
                    target.array_type()
                } else {
                    target
                });
            }
        }
        results
    }

    fn vector_array_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
        implicit: bool,
    ) -> Option<ResolvedCast> {
        if self.0.context.dialect() != Dialect::postgres()
            || source.is_array() != Some(false)
            || target.is_array() != Some(true)
        {
            return None;
        }
        let element = self.0.catalog.get_array_item_type(source)?;
        let target_element = self.0.catalog.get_array_item_type(target)?;
        let cast = if implicit {
            self.get_implicit_cast(&element, &target_element)?
        } else {
            self.get_explicit_cast(&element, &target_element)?
        };
        // Equal elements still require a conversion between distinct containers.
        // An element's preferred-conversion score is not a container preference.
        let context = if cast.use_in_implicit() {
            CastContext::implicit()
        } else {
            cast.context()
        };
        Some(cast.derived_array_elements(context))
    }
    fn declaration(&self, source: &str, target: &str) -> Option<&Cast> {
        self.0.catalog.local_declared_cast(
            &TypeReference::from_master_type_name(source),
            &TypeReference::from_master_type_name(target),
        )
    }

    fn builtin_cast_type<'a>(&'a self, ty: &'a TypeReference) -> Option<(&'a str, bool)> {
        if ty.is_dynamic() {
            return None;
        }
        let name = ty.effective_name(self.0.context)?;
        if name.catalog().is_some()
            || name
                .schema()
                .is_some_and(|schema| schema.as_str() != "pg_catalog")
        {
            return None;
        }
        let builtin_name = FullName::with_schema("pg_catalog", name.name().as_str());
        if !self.0.catalog.contains_type(&builtin_name) {
            return None;
        }
        Some((name.name().as_str(), ty.is_array()?))
    }
}

#[cfg(test)]
mod test_builtin_cast_identity {
    use crate::{
        context::{BaseContext, CastDeclarationLayer, FrozenBaseContext, SchemaFileContext},
        names::FullName,
        sem::{
            TypeReference,
            cast_resolution::{CastResolution, CastResolver},
        },
    };
    use ::clap::Parser;
    use ::sql_fun_core::SqlFunArgs;
    use std::path::{Path, PathBuf};

    #[test]
    fn keeps_array_and_schema_identity_and_cast_context() {
        let metadata = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("sql_fun.metadata.toml");
        let args = SqlFunArgs::try_parse_from([
            "sqlfun",
            "--metadata-file",
            metadata.to_str().expect("metadata path is UTF-8"),
            "--sql-fun-home",
            env!("SQL_FUN_HOME"),
        ])
        .expect("test arguments");
        let collection = args.load_metadata().expect("fixture metadata");
        let selected = collection.get("default").expect("selected test metadata");
        let catalog =
            FrozenBaseContext::from(BaseContext::new(&args, selected).expect("builtin context"));
        let schema_context =
            SchemaFileContext::new(Path::new("fixture.sql"), &catalog, &args, selected);
        let text = TypeReference::from_master_type_name("text");
        let text_array = TypeReference::from_master_type_name("_text");
        let public_text = TypeReference::from_full_name(FullName::with_schema("public", "text"));
        let oid = TypeReference::from_master_type_name("oid");
        let regclass = TypeReference::from_master_type_name("regclass");
        let xml = TypeReference::from_master_type_name("xml");
        let mood = TypeReference::from_full_name(FullName::with_schema("public", "mood"));
        let smallint_array = TypeReference::from_master_type_name("_int2");
        let integer_array = TypeReference::from_master_type_name("_int4");

        let resolver = CastResolver::new(&schema_context)
            .in_layer(CastDeclarationLayer::new(catalog.catalog()));
        assert!(resolver.get_implicit_cast(&text, &text).is_some());
        assert!(
            resolver
                .get_implicit_cast(&mood, &mood)
                .is_some_and(|cast| cast.is_no_conversion())
        );
        assert!(
            resolver
                .get_explicit_cast(&mood, &mood)
                .is_some_and(|cast| cast.is_no_conversion())
        );
        assert!(resolver.get_implicit_cast(&text, &text_array).is_none());
        assert!(resolver.get_explicit_cast(&text_array, &text).is_some());
        assert!(resolver.get_implicit_cast(&public_text, &text).is_none());
        assert!(
            resolver
                .get_implicit_cast(&smallint_array, &integer_array)
                .is_some()
        );
        assert!(
            resolver
                .get_explicit_cast(&integer_array, &smallint_array)
                .is_some()
        );
        assert!(
            resolver
                .get_implicit_cast(&integer_array, &smallint_array)
                .is_none()
        );
        assert!(
            resolver
                .get_implicit_castable(&smallint_array)
                .contains(&integer_array.bind_if_known(&schema_context))
        );
        assert!(!resolver.get_implicit_castable(&smallint_array).contains(
            &TypeReference::from_master_type_name("int4").bind_if_known(&schema_context)
        ));
        assert!(resolver.get_implicit_cast(&oid, &regclass).is_some());
        assert!(
            resolver
                .get_implicit_castable(&text)
                .contains(&regclass.bind_if_known(&schema_context))
        );
        assert!(
            !resolver
                .get_implicit_castable(&text)
                .contains(&xml.bind_if_known(&schema_context))
        );

        assert!(schema_context.get_implicit_cast(&mood, &mood).is_some());
        assert!(schema_context.get_explicit_cast(&mood, &mood).is_some());
        assert!(
            schema_context
                .get_implicit_cast(&smallint_array, &integer_array)
                .is_some()
        );
        assert!(
            schema_context
                .get_implicit_castable(&smallint_array)
                .contains(&integer_array.bind_if_known(&schema_context))
        );
        assert!(schema_context.get_explicit_cast(&text, &xml).is_some());
        assert!(schema_context.get_implicit_cast(&text, &xml).is_none());
    }
}

struct SchemaCasts<'a, C> {
    layer: CastResolver<'a, C>,
    parent: CastResolver<'a, C>,
}

impl<C: ParseContext> SchemaCasts<'_, C> {
    fn get_assignment_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
    ) -> Option<ResolvedCast> {
        if let Some(cast) = self.get_implicit_cast(source, target) {
            return Some(cast);
        }
        if let Some(cast) = self.get_explicit_cast(source, target) {
            if cast.context().use_in_assignment() {
                return Some(cast);
            }
            if self.is_array_pair(source, target) {
                return None;
            }
        }
        self.parent.get_assignment_cast(source, target)
    }

    fn declared_implicit_cast_sources(&self, target: &TypeReference) -> HashSet<TypeReference> {
        let mut sources = self.parent.declared_implicit_cast_sources(target);
        for source in self.layer.catalog.local_cast_sources() {
            if self.get_implicit_cast(&source, target).is_some() {
                sources.insert(source);
            }
        }
        sources.insert(target.clone());
        sources
    }

    fn cast_sources(&self, target: &TypeReference, explicit: bool) -> HashSet<TypeReference> {
        let mut sources = self.parent.cast_sources(target, explicit);
        sources.extend(self.layer.catalog.local_cast_sources());
        sources.extend(
            self.layer
                .catalog
                .local_type_references()
                .into_iter()
                .flat_map(|source| [source.array_type(), source]),
        );
        if explicit {
            // The parent cannot see a target domain declared in this layer.
            let Some(base) = self.domain_base(target) else {
                return HashSet::new();
            };
            sources.extend(self.parent.cast_sources(&base, true));
            sources.extend(self.layer.catalog.type_references());
            sources.extend(Self::io_string_types());
        }
        sources.retain(|source| {
            source == target
                || if explicit {
                    self.get_explicit_cast(source, target).is_some()
                } else {
                    self.get_implicit_cast(source, target).is_some()
                }
        });
        sources
    }

    fn get_explicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if source_type.is_dynamic() || target_type.is_dynamic() {
            return None;
        }

        let source = self.domain_base(source_type)?;
        let target = self.domain_base(target_type)?;
        if source_type.same_catalog_type(target_type, self.layer.context) {
            // Type-only lookup cannot apply a same-type typmod function.
            return self
                .direct_explicit_cast(source_type, target_type)
                .map(|_| ResolvedCast::identity());
        }

        if source != *source_type || target != *target_type {
            // This is a real domain coercion, even when the bases are identical.
            // Do not expose base identity/implicit priority to other contexts.
            return Some(
                self.get_explicit_cast(&source, &target)?
                    .domain(CastContext::explicit()),
            );
        }

        if self.is_array_pair(source_type, target_type) {
            return self.array_cast(source_type, target_type, false);
        }
        self.direct_explicit_cast(source_type, target_type)
    }

    fn is_array_pair(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.layer.context.dialect() == Dialect::postgres()
            && source.is_array() == Some(true)
            && target.is_array() == Some(true)
    }

    fn array_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
        implicit: bool,
    ) -> Option<ResolvedCast> {
        let inherited_or_direct = self.direct_explicit_cast(source, target);
        let cast = if inherited_or_direct
            .as_ref()
            .is_some_and(|cast| cast.element_conversion().is_none())
        {
            inherited_or_direct
        } else {
            self.array_element_cast(&source.element_type(), &target.element_type(), implicit)
                .or(inherited_or_direct)
        };
        cast.filter(|cast| !implicit || cast.use_in_implicit())
    }

    fn array_element_cast(
        &self,
        source: &TypeReference,
        target: &TypeReference,
        implicit: bool,
    ) -> Option<ResolvedCast> {
        if self.domain_base(source)? != *source || self.domain_base(target)? != *target {
            let (element, context) = if implicit {
                (
                    self.get_implicit_cast(source, target)?,
                    CastContext::implicit(),
                )
            } else {
                (
                    self.get_explicit_cast(source, target)?,
                    CastContext::explicit(),
                )
            };
            return Some(element.derived_array_elements(context));
        }

        // The parent already derives array coercions from its own declarations.
        let declaration = self.local_declaration(source, target)?;
        // Eligibility-only facts do not describe an operation to apply to an element.
        if !declaration.has_conversion_method() || !declaration.use_in_explicit() {
            return None;
        }
        let element = declaration.resolve_direct();
        let context = if element.use_in_implicit() {
            CastContext::implicit()
        } else {
            element.context()
        };
        Some(element.derived_array_elements(context))
    }

    fn get_implicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if source_type.is_dynamic() || target_type.is_dynamic() {
            return None;
        }

        if source_type.same_catalog_type(target_type, self.layer.context) {
            return Some(ResolvedCast::identity());
        }
        let source = self.domain_base(source_type)?;
        let target = self.domain_base(target_type)?;
        if source != *source_type || target != *target_type {
            let cast = self.get_implicit_cast(&source, &target)?;
            // Preference belongs to the declared target, not a domain base.
            // Reducing only the source retains the builtin target preference.
            // Domain coercion also cannot establish original type identity.
            let context = if target != *target_type || cast.is_no_conversion() {
                CastContext::implicit()
            } else {
                cast.context()
            };
            return Some(cast.domain(context));
        }

        if self.is_array_pair(source_type, target_type) {
            return self.array_cast(source_type, target_type, true);
        }

        self.direct_implicit_cast(source_type, target_type)
    }

    fn get_implicit_castable(&self, source_type: &TypeReference) -> HashSet<TypeReference> {
        if source_type.is_dynamic() {
            return HashSet::from([source_type.clone()]);
        }
        let Some(source) = self.domain_base(source_type) else {
            return HashSet::from([source_type.clone()]);
        };
        let mut castable = if source != *source_type {
            self.get_implicit_castable(&source)
        } else {
            self.parent.get_implicit_castable(source_type)
        };

        for target in self
            .layer
            .catalog
            .local_cast_targets(&source_type.bind_if_known(self.layer.context))
        {
            if self
                .local_declaration(source_type, &target)
                .is_some_and(Cast::use_in_implicit)
            {
                castable.insert(target);
            }
        }

        // Enumerate base-derived targets, not unrelated domain declarations.
        // A domain target is checked when a signature or SQL supplies it;
        // catalog growth must not expand bounded parameter inference.
        if source_type.is_array() == Some(true) {
            castable.extend(
                self.get_implicit_castable(&source_type.element_type())
                    .into_iter()
                    .map(|ty| ty.array_type()),
            );
        }
        // source_type -> source_type is always available with no conversion.
        castable.insert(source_type.clone());
        castable.retain(|target| self.get_implicit_cast(source_type, target).is_some());
        castable
    }

    fn direct_implicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if let Some(t) = self.local_declaration(source_type, target_type) {
            if t.use_in_implicit() {
                Some(t.resolve_direct())
            } else {
                None
            }
        } else if self.local_cast_is_removed(source_type, target_type) {
            None
        } else {
            self.parent
                .get_implicit_cast(source_type, target_type)
                .filter(ResolvedCast::use_in_implicit)
        }
    }

    fn direct_explicit_cast(
        &self,
        source_type: &TypeReference,
        target_type: &TypeReference,
    ) -> Option<ResolvedCast> {
        if let Some(t) = self.local_declaration(source_type, target_type) {
            if t.use_in_explicit() {
                Some(t.resolve_direct())
            } else {
                None
            }
        } else if !self.local_cast_is_removed(source_type, target_type)
            && let Some(cast) = self.parent.get_explicit_cast(source_type, target_type)
            && (cast.element_conversion().is_none()
                || !self.is_array_pair(source_type, target_type)
                || !self.local_cast_is_removed(
                    &source_type.element_type(),
                    &target_type.element_type(),
                ))
        {
            Some(cast)
        } else {
            self.io_cast(source_type, target_type)
        }
    }

    fn local_declaration(&self, source: &TypeReference, target: &TypeReference) -> Option<&Cast> {
        self.layer.catalog.local_declared_cast(
            &source.bind_if_known(self.layer.context),
            &target.bind_if_known(self.layer.context),
        )
    }

    fn local_cast_is_removed(&self, source: &TypeReference, target: &TypeReference) -> bool {
        self.layer.catalog.local_cast_is_removed(
            &source.bind_if_known(self.layer.context),
            &target.bind_if_known(self.layer.context),
        )
    }

    fn domain_base(&self, reference: &TypeReference) -> Option<TypeReference> {
        reference.domain_base_type(self.layer.context)
    }

    fn io_string_types() -> [TypeReference; 4] {
        ["text", "varchar", "bpchar", "name"].map(TypeReference::from_master_type_name)
    }

    fn io_cast(&self, source: &TypeReference, target: &TypeReference) -> Option<ResolvedCast> {
        let context = self.layer.context;
        context.get_type_impl(source.effective_name(context)?)?;
        context.get_type_impl(target.effective_name(context)?)?;
        let strings = Self::io_string_types().map(|reference| reference.bind_if_known(context));
        if strings.contains(&source.bind_if_known(context))
            || strings.contains(&target.bind_if_known(context))
        {
            return Some(ResolvedCast::in_out(CastContext::explicit()));
        }
        None
    }
}

#[cfg(test)]
mod test_cast_layers {
    use crate::{
        context::{CastDeclarationLayer, ParseContext},
        names::FullName as NamesFullName,
        sem::{
            CastContext,
            cast_resolution::{CastResolution, CastResolver},
        },
        test_helpers,
        test_helpers::{TestParseContext, schema_layer},
    };
    use std::collections::HashSet;

    #[rstest::rstest]
    #[case::inherited_whole(true, false)]
    #[case::local_whole(false, true)]
    #[case::local_element(false, false)]
    fn array_cast_selects_the_declaration_across_layers(
        #[case] inherited_whole: bool,
        #[case] local_whole: bool,
    ) {
        let root = TestParseContext::default().freeze();
        let source = test_helpers::named_type("source");
        let target = test_helpers::named_type("target");
        let source_array = source.array_type();
        let target_array = target.array_type();
        let mut parent = schema_layer(std::path::Path::new("parent.sql"), &root);
        let (parent_source, parent_target) = if inherited_whole {
            (&source_array, &target_array)
        } else {
            (&source, &target)
        };
        let inherited = test_helpers::register_function(
            &mut parent,
            parent_source,
            parent_target,
            CastContext::implicit(),
            "inherited",
        );
        let mut child = schema_layer(std::path::Path::new("child.sql"), &parent.freeze());
        let (local_source, local_target) = if local_whole {
            (&source_array, &target_array)
        } else {
            (&source, &target)
        };
        let local = test_helpers::register_function(
            &mut child,
            local_source,
            local_target,
            CastContext::explicit(),
            "local",
        );
        let expected = if inherited_whole { &inherited } else { &local };
        let is_element_cast = !inherited_whole && !local_whole;
        let explicit = child
            .get_explicit_cast(&source_array, &target_array)
            .unwrap();
        let implicit = child.get_implicit_cast(&source_array, &target_array);
        let assignment = child.get_assignment_cast(&source_array, &target_array);

        assert_eq!(implicit.is_some(), inherited_whole);
        assert_eq!(assignment.is_some(), inherited_whole);
        for cast in [Some(explicit), implicit, assignment].into_iter().flatten() {
            let element = cast.element_conversion();
            assert_eq!(element.is_some(), is_element_cast);
            assert_eq!(
                element
                    .unwrap_or(&cast)
                    .declaration()
                    .unwrap()
                    .schema_function(),
                Some(expected),
            );
        }
    }

    #[rstest::rstest]
    #[case::implicit(CastContext::implicit(), true)]
    #[case::explicit(CastContext::explicit(), false)]
    #[case::assignment(CastContext::assignment(), false)]
    fn local_cast_eligibility_shadows_parent_and_absent_pairs_fall_back(
        #[case] local_context: CastContext,
        #[case] implicit: bool,
    ) {
        let (mut child, source, shared, inherited) = test_helpers::cast_layer();
        test_helpers::register(&mut child, &source, &shared, local_context);
        let catalog = child.freeze();
        let context = schema_layer(std::path::Path::new("cast-query.sql"), &catalog);
        let frozen =
            CastResolver::new(&context).in_layer(CastDeclarationLayer::new(catalog.catalog()));

        assert_eq!(
            frozen.get_implicit_cast(&source, &shared).is_some(),
            implicit
        );
        assert_eq!(
            frozen
                .get_explicit_cast(&source, &shared)
                .expect("eligible explicit local cast")
                .context(),
            local_context
        );
        assert!(frozen.get_implicit_cast(&source, &inherited).is_some());
        assert!(frozen.get_explicit_cast(&source, &inherited).is_some());
    }

    #[test]
    fn implicit_targets_include_parent_local_and_identity_but_not_explicit_only() {
        let (mut child, source, shared, inherited) = test_helpers::cast_layer();
        let local = test_helpers::named_type("local");
        let explicit = test_helpers::named_type("explicit");
        test_helpers::register(&mut child, &source, &local, CastContext::implicit());
        test_helpers::register(&mut child, &source, &explicit, CastContext::explicit());
        let catalog = child.freeze();
        let context = schema_layer(std::path::Path::new("cast-query.sql"), &catalog);
        let frozen =
            CastResolver::new(&context).in_layer(CastDeclarationLayer::new(catalog.catalog()));

        assert_eq!(
            frozen.get_implicit_castable(&source),
            HashSet::from([source.clone(), shared, inherited, local])
        );
        assert!(!frozen.get_implicit_castable(&source).contains(&explicit));
    }

    #[rstest::rstest]
    #[case::dot_scalar(
        crate::names::FullName::with_schema("a.b", "c"),
        crate::names::FullName::with_schema("a", "b.c"),
        false,
        false
    )]
    #[case::dot_arrays(
        crate::names::FullName::with_schema("a.b", "c"),
        crate::names::FullName::with_schema("a", "b.c"),
        true,
        true
    )]
    #[case::quotes(
        crate::names::FullName::with_schema("a\"b", "c"),
        crate::names::FullName::with_schema("a", "b\"c"),
        false,
        false
    )]
    #[case::array_suffix(
        crate::names::FullName::with_schema("a", "item[]"),
        crate::names::FullName::with_schema("a", "item"),
        false,
        true
    )]
    #[case::array_flag(
        crate::names::FullName::with_schema("a", "item"),
        crate::names::FullName::with_schema("a", "item"),
        false,
        true
    )]
    fn preserves_cast_keys_and_enumerated_types(
        #[case] left: NamesFullName,
        #[case] right: NamesFullName,
        #[case] source_array: bool,
        #[case] other_array: bool,
    ) {
        use crate::sem::TypeReference;
        let (mut child, _, _, _) = test_helpers::cast_layer();
        let source = TypeReference::concrete_type_ref(&left, source_array);
        let other = TypeReference::concrete_type_ref(&right, other_array);
        let target = test_helpers::named_type("target");
        test_helpers::register(&mut child, &source, &target, CastContext::implicit());
        test_helpers::register(&mut child, &other, &target, CastContext::explicit());
        test_helpers::register(&mut child, &target, &source, CastContext::implicit());
        test_helpers::register(&mut child, &target, &other, CastContext::explicit());
        let parent = child.freeze();
        let child = schema_layer(std::path::Path::new("cast-child.sql"), &parent);
        assert!(child.get_implicit_cast(&source, &target).is_some());
        assert!(child.get_implicit_cast(&other, &target).is_none());
        assert!(child.get_implicit_cast(&target, &source).is_some());
        assert!(child.get_implicit_cast(&target, &other).is_none());
        let sources = child.cast_sources(&target, false);
        assert!(sources.contains(&source));
        assert!(!sources.contains(&other));
        let targets = child.get_implicit_castable(&target);
        assert!(targets.contains(&source));
        assert!(!targets.contains(&other));
        assert!(child.cast_sources(&target, true).contains(&other));
    }
}

#[cfg(test)]
mod test_domain_casts {
    use crate::{
        catalog_objects::Cast,
        context::CastDeclarationLayer,
        sem::CastContext,
        test_helpers::{TestParseContext, schema_layer},
    };

    use crate::{
        context::ParseContext,
        sem::{
            PgBuiltInType, TypeReference,
            cast_resolution::{CastResolution, CastResolver},
        },
        test_helpers,
    };

    #[rstest::rstest]
    fn preferred_conversion_credit_belongs_to_the_original_target(
        #[values(false, true)] source_domain: bool,
        #[values(false, true)] target_domain: bool,
        #[values(false, true)] frozen: bool,
    ) {
        let mut base = TestParseContext::default();
        base.setup_type(PgBuiltInType::int4());
        base.setup_type(PgBuiltInType::int8());
        base.set_get_implicit_cast_result(
            &PgBuiltInType::int4(),
            &PgBuiltInType::int8(),
            Some(Cast::new(CastContext::implicit_preferred())),
        );
        let mut context = schema_layer(std::path::Path::new("domains.sql"), &base.freeze());
        let source = if source_domain {
            test_helpers::domain(&mut context, "source", Some(&PgBuiltInType::int4()))
        } else {
            PgBuiltInType::int4()
        };
        let target = if target_domain {
            let domain = test_helpers::domain(&mut context, "target", Some(&PgBuiltInType::int8()));
            test_helpers::domain(&mut context, "nested_target", Some(&domain))
        } else {
            PgBuiltInType::int8()
        };
        let cast = if frozen {
            let catalog = context.freeze();
            let query = schema_layer(std::path::Path::new("cast-query.sql"), &catalog);
            CastResolver::new(&query)
                .in_layer(CastDeclarationLayer::new(catalog.catalog()))
                .get_implicit_cast(&source, &target)
        } else {
            context.get_implicit_cast(&source, &target)
        }
        .unwrap();
        assert_eq!(cast.context().is_implicit_preferred(), !target_domain);
        assert!(cast.context().is_implicit());
    }

    #[rstest::rstest]
    fn domains_use_explicit_base_conversion_without_implicit_credit(
        #[values(false, true)] frozen: bool,
    ) {
        let mut context = test_helpers::domain_casts_context();
        let domain = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let nested = test_helpers::domain(&mut context, "nested", Some(&domain));
        let context = if frozen {
            schema_layer(std::path::Path::new("child.sql"), &context.freeze())
        } else {
            context
        };
        let cast = context
            .get_explicit_cast(&PgBuiltInType::numeric(), &nested)
            .unwrap();
        assert!(!cast.context().is_no_conversion());
        assert!(!cast.context().use_in_implicit());
        assert!(!cast.context().use_in_assignment());
        assert!(
            context
                .get_explicit_cast(&PgBuiltInType::int4(), &domain)
                .is_some()
        );
        assert!(
            context
                .get_explicit_cast(&nested, &PgBuiltInType::int4())
                .is_some()
        );
        assert!(
            context
                .get_explicit_cast(&PgBuiltInType::text(), &nested)
                .is_some()
        );
        assert!(
            context
                .get_explicit_cast(&PgBuiltInType::bool(), &nested)
                .is_none()
        );
        assert!(
            context
                .get_implicit_cast(&PgBuiltInType::numeric(), &nested)
                .is_none()
        );
        assert!(
            context
                .get_implicit_cast(&PgBuiltInType::int8(), &nested)
                .is_none()
        );
        let sources = context.cast_sources(&nested, true);
        assert!(sources.contains(&PgBuiltInType::numeric()));
        assert!(sources.contains(&PgBuiltInType::int4()));
        assert!(sources.contains(&domain));
        assert!(!sources.contains(&PgBuiltInType::bool()));
    }

    #[rstest::rstest]
    #[case::unresolved(None)]
    #[case::missing(Some("missing"))]
    #[case::cycle(Some("broken"))]
    fn invalid_domain_bases_do_not_establish_a_conversion(#[case] base: Option<&str>) {
        let mut context = test_helpers::domain_casts_context();
        let base = base.map(test_helpers::reference);
        let domain = test_helpers::domain(&mut context, "broken", base.as_ref());
        assert!(
            context
                .get_explicit_cast(&PgBuiltInType::int4(), &domain)
                .is_none()
        );
        assert!(context.cast_sources(&domain, true).is_empty());
        assert!(
            context
                .get_implicit_cast(&domain, &PgBuiltInType::int4())
                .is_none()
        );
        assert_eq!(
            context.get_implicit_castable(&domain),
            std::collections::HashSet::from([domain])
        );
    }

    #[rstest::rstest]
    fn implicit_domain_coercions_preserve_identity_and_enumerated_targets(
        #[values(false, true)] inherited: bool,
        #[values(false, true)] frozen: bool,
    ) {
        let mut context = test_helpers::domain_casts_context();
        let domain = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        let nested = test_helpers::domain(&mut context, "nested", Some(&domain));
        let context = if inherited {
            schema_layer(std::path::Path::new("child.sql"), &context.freeze())
        } else {
            context
        };
        fn verify(catalog: CastResolver<'_, impl ParseContext>, nested: &TypeReference) {
            assert!(
                catalog
                    .get_implicit_cast(nested, nested)
                    .unwrap()
                    .is_no_conversion()
            );
            for target in [PgBuiltInType::int4(), PgBuiltInType::int8()] {
                let cast = catalog.get_implicit_cast(nested, &target).unwrap();
                assert!(cast.context().is_implicit());
                assert!(!cast.is_no_conversion());
            }
            assert!(
                catalog
                    .get_implicit_cast(nested, &PgBuiltInType::text())
                    .is_none()
            );
            assert!(
                catalog
                    .get_implicit_cast(nested, &PgBuiltInType::bool())
                    .is_none()
            );
            assert_eq!(
                catalog.get_implicit_castable(nested),
                std::collections::HashSet::from([
                    nested.clone(),
                    PgBuiltInType::int4(),
                    PgBuiltInType::int8(),
                ])
            );
            assert!(
                catalog
                    .cast_sources(&PgBuiltInType::int4(), false)
                    .contains(nested)
            );
            assert!(
                !catalog
                    .declared_implicit_cast_sources(&PgBuiltInType::int4())
                    .contains(nested)
            );
        }
        if frozen {
            let catalog = context.freeze();
            let query = schema_layer(std::path::Path::new("cast-query.sql"), &catalog);
            verify(
                CastResolver::new(&query).in_layer(CastDeclarationLayer::new(catalog.catalog())),
                &nested,
            );
        } else {
            verify(CastResolver::new(&context), &nested);
        }
    }

    #[rstest::rstest]
    #[case::base(false, false)]
    #[case::array_elements(true, false)]
    #[case::domain_over_array(false, true)]
    fn implicit_domain_targets_follow_base_coercion(
        #[case] array_elements: bool,
        #[case] domain_over_array: bool,
    ) {
        let mut context = test_helpers::domain_casts_context();
        let base = if domain_over_array {
            PgBuiltInType::int4().array_type()
        } else {
            PgBuiltInType::int4()
        };
        let domain = test_helpers::domain(&mut context, "amount", Some(&base));
        let (source, target) = if array_elements {
            (base.array_type(), domain.array_type())
        } else {
            (base, domain)
        };
        let cast = context.get_implicit_cast(&source, &target).unwrap();
        assert!(cast.context().is_implicit());
        assert!(!cast.is_no_conversion());
        assert!(
            context
                .get_assignment_cast(&source, &target)
                .unwrap()
                .context()
                .use_in_assignment()
        );
        assert!(!context.get_implicit_castable(&source).contains(&target));
        assert!(
            context
                .get_implicit_cast(&PgBuiltInType::bool(), &target)
                .is_none()
        );
    }

    #[test]
    fn domain_over_array_reduces_without_erasing_array_element_domains() {
        let mut context = test_helpers::domain_casts_context();
        let array = PgBuiltInType::int4().array_type();
        let domain = test_helpers::domain(&mut context, "amounts", Some(&array));
        let scalar = test_helpers::domain(&mut context, "amount", Some(&PgBuiltInType::int4()));
        assert!(
            context
                .get_implicit_cast(&domain, &array)
                .unwrap()
                .context()
                .is_implicit()
        );
        assert!(
            context
                .get_implicit_cast(&scalar.array_type(), &PgBuiltInType::int4())
                .is_none()
        );
        assert!(
            context
                .get_implicit_cast(&domain, &PgBuiltInType::int4())
                .is_none()
        );
    }
}
