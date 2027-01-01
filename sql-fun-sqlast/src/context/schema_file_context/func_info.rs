#[cfg(test)]
use crate::context::RoutineCatalog;
use crate::{
    ast::ObjectKind,
    catalog_objects::{Function, Type},
    context::{
        ExtensionInfoRead, FrozenCatalogAccess, FunctionInfoRead, FunctionInfoWrite,
        OwnershipInfoRead, ParseContext, RoutineCandidates, RoutineDeletion, RoutineEntry,
        RoutineId, RoutineKey,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyInfoRead, DependencyKind,
            DependencyRegistration, DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AlterFunction, AlterProcedure, AnalysisError, CreateFunction, DropFunction, DropProcedure,
        ExtensionMembershipChange, FunctionOverloadCollection, OverloadVariant, OwnershipIdentity,
        OwnershipIdentityLegacy, SamplingMethodLookup, TypeReferences,
    },
};

#[derive(Debug)]
pub(super) struct DependentRoutine(std::sync::Arc<OwnershipIdentity>);

impl DependentRoutine {
    pub(super) fn automatic_dependency(member: &OwnershipIdentity) -> DependencyRegistration {
        Self::registration(member.clone(), DependencyKind::owned())
    }

    pub(super) fn extension_registration(
        member: &OwnershipIdentityLegacy,
    ) -> DependencyRegistration {
        Self::registration(
            OwnershipIdentity::Legacy(member.clone()),
            DependencyKind::ExtensionMember,
        )
    }

    fn registration(member: OwnershipIdentity, kind: DependencyKind) -> DependencyRegistration {
        let identity = std::sync::Arc::new(member);
        DependencyRegistration::new(
            DependencyIdentity::routine(&identity),
            kind,
            std::sync::Arc::new(Self::new(identity)),
        )
    }

    pub(super) const fn new(identity: std::sync::Arc<OwnershipIdentity>) -> Self {
        Self(identity)
    }
}

impl SchemaFileContext {
    pub(crate) fn procedure_removal(identity: &OwnershipIdentity) -> DependencyRegistration {
        DependentRoutine::registration(identity.clone(), DependencyKind::normal())
    }
}

impl CatalogDependent for DependentRoutine {
    fn supports_removal(&self, _source: DependencyRemovalSource<'_>) -> bool {
        true
    }

    fn remove(
        &self,
        context: &mut SchemaFileContext,
        source: DependencyRemovalSource<'_>,
    ) -> Result<(), AnalysisError> {
        if let Some(extension) = context.recorded_extension_membership(&self.0) {
            let change =
                ExtensionMembershipChange::removed(extension, &self.0, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context.inner.catalog.functions.remove(&self.0, source);
        Ok(())
    }
}
impl SchemaFileContext {
    fn move_function_view_rows(
        &mut self,
        source: &FullName,
        destination: &FullName,
        definition: &Function,
    ) {
        let catalog = &mut self.inner.catalog;
        for overload in definition.overloads().iter() {
            let preserves = catalog
                .function_view_rows
                .remove(&(source.clone(), overload.clone()))
                .unwrap_or_else(|| catalog.base.function_preserves_view_rows(source, overload));
            catalog
                .function_view_rows
                .insert((destination.clone(), overload.clone()), preserves);
        }
    }

    fn move_procedure_identity(&mut self, from: &OwnershipIdentity, to: &OwnershipIdentity) {
        let catalog = &mut self.inner.catalog;
        catalog.clear_dependencies(&DependencyIdentity::routine(&from.clone().into()));
        catalog.move_extension_member(from.clone(), to.clone());
        if let Some(extension) = self.extension_membership(to) {
            let mut change = ExtensionMembershipChange::created(
                extension,
                to,
                self.inner.catalog.source.as_ref(),
            );
            if let Some(id) = self.extension_membership_id(to) {
                change.bind_extension(id);
            }
            self.update_extension_dependencies(&change);
        }
    }
}

impl FunctionInfoRead for SchemaCatalog {
    fn lookup_sampling_method(&self, _name: &FullName) -> SamplingMethodLookup {
        SamplingMethodLookup::unavailable()
    }

    #[cfg(test)]
    fn test_routines(&self, _access: FrozenCatalogAccess) -> Option<&RoutineCatalog> {
        Some(&self.functions)
    }

    fn frozen_routine_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &RoutineKey,
    ) -> Option<&RoutineEntry> {
        self.functions.frozen_routine_binding(key)
    }

    fn frozen_deleted_routine_binding(
        &self,
        _access: FrozenCatalogAccess,
        key: &RoutineKey,
    ) -> Option<(&RoutineEntry, &RoutineDeletion)> {
        self.functions.frozen_deleted_routine_binding(key)
    }

    fn frozen_routine_key(
        &self,
        _access: FrozenCatalogAccess,
        id: RoutineId,
    ) -> Option<&RoutineKey> {
        self.functions.frozen_routine_key(id)
    }

    fn has_frozen_routine_binding(&self, _access: FrozenCatalogAccess, key: &RoutineKey) -> bool {
        self.functions.has_binding(key)
    }

    fn frozen_routine_candidates(
        &self,
        _access: FrozenCatalogAccess,
        name: &FullName,
    ) -> Option<RoutineCandidates<'_>> {
        Some(self.functions.frozen_candidates(name))
    }

    fn local_routines(&self, visit: &mut dyn FnMut(&FullName, &Function)) {
        self.functions.visit_definitions(visit);
    }

    fn is_aggregate_impl(&self, name: &FullName) -> bool {
        self.routine_definitions(name)
            .iter()
            .any(Function::catalog_aggregate)
    }
    fn function_returns_set(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        if self.masks_overload(name, overload) {
            return false;
        }
        for definition in self.functions.definitions(name) {
            if definition
                .overloads()
                .contains_instantiation(overload, self)
            {
                return definition.catalog_returns_set();
            }
        }
        self.base.function_returns_set(name, overload)
    }

    fn function_preserves_view_rows(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        if self.masks_overload(name, overload) {
            return false;
        }
        if let Some(preserves) = self
            .function_view_rows
            .get(&(name.clone(), overload.clone()))
        {
            return *preserves;
        }
        // A resolved overload may be a polymorphic instantiation of its
        // declaration. Its row-preservation property belongs to that declaration.
        for ((function, signature), preserves) in &self.function_view_rows {
            if function == name
                && FunctionOverloadCollection::new(std::slice::from_ref(signature))
                    .contains_instantiation(overload, self)
            {
                return *preserves;
            }
        }
        self.base.function_preserves_view_rows(name, overload)
    }

    fn get_function_impl(&self, name: &FullName) -> Option<FunctionOverloadCollection> {
        let definitions = OwnershipInfoRead::routine_definitions(self, name);
        if definitions.is_empty() {
            return None;
        }
        let mut overloads = FunctionOverloadCollection::default();
        for definition in definitions {
            if definition.object_kind().code() == 20 {
                definition.append_bound_overloads(name, &mut overloads);
            }
        }
        if overloads.is_empty() {
            None
        } else {
            Some(overloads)
        }
    }
}

impl SchemaCatalog {
    fn masks_overload(&self, name: &FullName, overload: &OverloadVariant) -> bool {
        let arguments = overload.declaration_arguments();
        let identity = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, name, &arguments);
        self.functions.masks(&identity)
    }
}

#[cfg(test)]
mod test_expression_classification {
    use crate::{
        context::{FunctionInfoRead, ParseContext},
        names::FullName,
        test_helpers::{apply_ownership_sql, schema_context},
    };

    #[rstest::rstest]
    #[case::simple("anyelement", "anyelement", "1", false)]
    #[case::compatible_set("anycompatible", "SETOF anycompatible", "1", true)]
    #[case::compatible_variadic("VARIADIC anycompatiblearray", "anycompatible", "1,2", false)]
    fn instantiated_signature_keeps_declared_properties_after_freeze(
        #[case] parameters: &str,
        #[case] result: &str,
        #[case] argument: &str,
        #[case] returns_set: bool,
    ) -> testresult::TestResult {
        use crate::test_helpers;

        let analyzed =
            test_helpers::analyze_vector(&format!("SELECT vf({argument})"), parameters, result)?;
        let query = analyzed.ast().clone().into_select_statemtnt().unwrap();
        let overload = query
            .result_columns()
            .get_column_at(0)
            .unwrap()
            .expression()
            .unwrap()
            .as_function_call()
            .unwrap()
            .overload()
            .clone()
            .unwrap();
        let name = FullName::with_schema("public", "vf");
        assert_eq!(
            analyzed.context().function_returns_set(&name, &overload),
            returns_set
        );
        assert_eq!(
            analyzed
                .context()
                .function_preserves_view_rows(&name, &overload),
            !returns_set
        );
        let frozen = analyzed.into_context().freeze();
        assert_eq!(frozen.function_returns_set(&name, &overload), returns_set);
        assert_eq!(
            frozen.function_preserves_view_rows(&name, &overload),
            !returns_set
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::scalar("integer", "", false, true)]
    #[case::set("SETOF integer", "", true, false)]
    #[case::window("integer", "WINDOW", false, false)]
    fn declared_return_shape_is_independent_of_view_rows(
        #[case] result: &str,
        #[case] options: &str,
        #[case] returns_set: bool,
        #[case] preserves_rows: bool,
    ) -> testresult::TestResult {
        let context = apply_ownership_sql(
            schema_context(),
            &format!("CREATE FUNCTION public.property507(integer) RETURNS {result} {options} LANGUAGE internal AS 'abs'"),
        )?.into_context();
        let name = FullName::with_schema("public", "property507");
        let overloads = context.get_function_by_name(&name).unwrap();
        let overload = overloads.get_at(0).unwrap();
        assert_eq!(context.function_returns_set(&name, overload), returns_set);
        assert_eq!(
            context.function_preserves_view_rows(&name, overload),
            preserves_rows
        );
        let frozen = context.freeze();
        assert_eq!(frozen.function_returns_set(&name, overload), returns_set);
        Ok(())
    }
}

impl FunctionInfoWrite for SchemaFileContext {
    fn apply_validated_alter_procedure(
        mut self,
        statement: &AlterProcedure,
    ) -> Result<Self, AnalysisError> {
        let Some(identity) = statement.target().identity() else {
            return Ok(self);
        };
        let Some(mut definition) = self.exact_routine_definition(identity) else {
            return AnalysisError::raise_unexpected_input(
                "ALTER PROCEDURE definition missing from catalog",
            );
        };
        let mut target = identity.clone();
        if let Some(destination) = statement.destination() {
            if destination == identity.routine_name() {
                return Ok(self);
            }
            target = identity.with_name(destination);
            self.inner
                .catalog
                .functions
                .move_binding(identity, &target)?;
            self.move_procedure_identity(identity, &target);
        }
        statement.apply_to(&mut definition);
        let catalog = &mut self.inner.catalog;
        catalog.register_routine_dependencies(target.clone(), &definition)?;
        catalog.functions.insert(target.routine_name(), &definition);
        Ok(self)
    }

    fn apply_validated_alter_function(
        mut self,
        statement: &AlterFunction,
    ) -> Result<Self, AnalysisError> {
        let Some(identity) = statement.target().identity() else {
            return Ok(self);
        };
        let Some(mut definition) = self.exact_routine_definition(identity) else {
            return AnalysisError::raise_unexpected_input(
                "ALTER FUNCTION definition missing from catalog",
            );
        };
        if let Some(destination) = statement.destination() {
            let source = identity.routine_name();
            if source == destination {
                return Ok(self);
            }
            let target = identity.with_name(destination);
            if source.schema() != destination.schema() {
                self.inner
                    .catalog
                    .move_schema_routine(identity.clone().into(), target)?;
            } else {
                self.inner
                    .catalog
                    .functions
                    .move_binding(identity, &target)?;
            }
            self.move_function_view_rows(identity.routine_name(), destination, &definition);
            definition.move_routine(destination);
        } else {
            definition.apply_attributes(statement);
        }
        self.inner.catalog.functions.insert(
            statement.destination().unwrap_or(identity.routine_name()),
            &definition,
        );
        Ok(self)
    }

    fn apply_validated_drop_procedure(
        mut self,
        statement: &DropProcedure,
    ) -> Result<Self, AnalysisError> {
        if let Some(plan) = statement.removals() {
            plan.apply(&mut self, statement.removal_source())?;
        }
        Ok(self)
    }

    fn apply_validated_drop_function(
        mut self,
        statement: &DropFunction,
    ) -> Result<Self, AnalysisError> {
        let cause = std::sync::Arc::new(statement.clone());
        self.apply_dependency_removals(
            statement.dependency_removals(),
            DependencyRemovalSource::from_function_drop(&cause),
        )?;
        for identity in statement.targets() {
            self.clear_dependencies(&DependencyIdentity::Routine(identity.clone().into()));
            self.inner.catalog.functions.remove(
                identity,
                DependencyRemovalSource::from_function_drop(&cause),
            );
        }
        Ok(self)
    }

    fn apply_function_view_rows(
        mut self,
        function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError> {
        let name = self.apply_default_schema(function.name())?;
        self.inner.catalog.function_view_rows.extend(
            function
                .overloads()
                .view_row_properties(&name, preserves_rows),
        );
        Ok(self)
    }

    #[tracing::instrument(skip(self))]
    fn apply_create_function_impl(
        mut self,
        name: &FullName,
        create_function: &CreateFunction,
        preserves_rows: bool,
    ) -> Result<Self, AnalysisError> {
        let shell = create_function.implicit_shell().map(|definition| {
            Type::implicit_shell(
                definition,
                create_function.implicit_shell_id(),
                create_function.source(),
                &self,
            )
        });
        let existing = OwnershipInfoRead::routine_definitions(&self, name);
        let mut candidates = Vec::new();
        let mut new_members = Vec::new();
        for mut candidate in Function::from_create_function(create_function, &self) {
            let previous = candidate.previous_definition(&existing, &candidates);
            let is_new = previous.is_none();
            if let Some(previous) = previous {
                candidate.retain_privilege_declarations(previous);
                candidate.retain_procedure_dependencies(previous);
                if let Some(owner) = previous.owner() {
                    candidate.change_owner(owner);
                }
            }
            if is_new {
                new_members.push(candidate.ownership_identity(name));
            }
            candidates.push(candidate);
        }
        if let Some(shell) = shell {
            let name = shell.full_name().expect("named shell").clone();
            let catalog = &mut self.inner.catalog;
            catalog.vacate_generated_array_name(&name);
            catalog.types.store_definition(&name, shell);
            self.inner.catalog.register_type_namespace(&name);
            self.record_named_extension_member(ObjectKind::TYPE, &name);
        }
        for candidate in candidates {
            let identity = candidate.ownership_identity(name);
            self.inner
                .catalog
                .register_routine_dependencies(identity, &candidate)?;
            self.inner.catalog.functions.insert(name, &candidate);
        }
        for member in new_members {
            self.record_extension_member(&member);
        }
        self.apply_function_view_rows(create_function, preserves_rows)
    }
}

#[cfg(test)]
mod test_alter_function_schema {
    use crate::context::dependency::DependencyInfoRead;
    use std::path::Path;

    use crate::{
        ast::ObjectKind,
        context::{
            ExtensionInfoRead, OwnershipInfoRead, ParseContext, ViewInfoRead,
            dependency::DependencyIdentity,
        },
        names::FullName,
        sem::{OwnershipIdentity, PgBuiltInType},
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };

    #[test]
    fn moves_namespace_dependency_and_preserves_frozen_parent() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE SCHEMA src",
            "CREATE SCHEMA dst",
            "CREATE TYPE public.move_result AS ENUM ('one')",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        context.enter_extension_script("move_probe", Some("src"));
        for sql in [
            "CREATE FUNCTION src.f(integer) RETURNS public.move_result LANGUAGE sql AS 'SELECT NULL'",
            "CREATE VIEW public.move_consumer AS SELECT src.f(1) AS value",
            "ALTER FUNCTION src.f(integer) OWNER TO alice",
            "ALTER FUNCTION src.f(integer) STABLE PARALLEL SAFE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let source = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &FullName::with_schema("src", "f"),
            &[Some(PgBuiltInType::int4())],
        );
        let destination = source.with_name(&FullName::with_schema("dst", "f"));
        let parent = context.freeze();
        let child = apply_ownership_sql(
            schema_layer(Path::new("move.sql"), &parent),
            "ALTER FUNCTION src.f SET SCHEMA dst",
        )?
        .into_context();
        assert!(child.problems().is_empty(), "{:?}", child.problems());
        assert!(child.exact_routine_definition(&source).is_none());
        assert!(parent.exact_routine_definition(&destination).is_none());
        let before = parent.exact_routine_definition(&source).unwrap();
        let moved = child.exact_routine_definition(&destination).unwrap();
        let before_binding = &parent.routine_definitions(source.routine_name())[0];
        let moved_binding = &child.routine_definitions(destination.routine_name())[0];
        let routine_id = before_binding
            .overloads()
            .iter()
            .next()
            .unwrap()
            .routine_id()
            .unwrap();
        assert_eq!(
            moved_binding
                .overloads()
                .iter()
                .next()
                .unwrap()
                .routine_id(),
            Some(routine_id)
        );
        assert_eq!(
            parent.routine_identity_by_id(routine_id),
            Some(source.clone())
        );
        assert_eq!(
            child.routine_identity_by_id(routine_id),
            Some(destination.clone())
        );
        assert_eq!(parent.extension_membership(&source), Some("move_probe"));
        assert_eq!(child.extension_membership(&source), None);
        assert_eq!(child.extension_membership(&destination), Some("move_probe"));
        assert_eq!(moved.owner(), before.owner());
        assert_eq!(moved.parallel_safety(), before.parallel_safety());
        assert_eq!(moved.volatility(), before.volatility());
        let old_routine = DependencyIdentity::routine(&source.into());
        let new_routine = DependencyIdentity::routine(&destination.into());
        let old_schema = DependencyIdentity::Schema("src".into());
        let new_schema = DependencyIdentity::Schema("dst".into());
        assert!(child.dependency_targets(&old_routine).is_empty());
        let before_targets = parent.dependency_targets(&old_routine);
        let targets = child.dependency_targets(&new_routine);
        assert!(before_targets.contains(&old_schema));
        assert!(targets.contains(&new_schema));
        assert!(!targets.contains(&old_schema));
        assert_eq!(targets.len(), before_targets.len());
        for target in before_targets
            .iter()
            .filter(|target| **target != old_schema)
        {
            assert!(targets.contains(target));
        }

        let view_name = FullName::with_schema("public", "move_consumer");
        let view = parent.get_view_impl(&view_name).unwrap().id();
        assert_eq!(child.get_view_impl(&view_name).unwrap().id(), view);
        let consumer = DependencyIdentity::View(view);
        assert!(parent.dependency_targets(&consumer).contains(&old_routine));
        assert!(child.dependency_targets(&consumer).contains(&new_routine));
        assert!(!child.dependency_targets(&consumer).contains(&old_routine));
        Ok(())
    }

    #[rstest::rstest]
    #[case("missing", "ownership_target_not_found")]
    #[case("dst", "conflicting_creation")]
    fn rejected_move_preserves_both_definitions(
        #[case] schema: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE SCHEMA src",
            "CREATE SCHEMA dst",
            "CREATE FUNCTION src.f() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION dst.f() RETURNS text LANGUAGE sql AS 'SELECT ''x'''",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let result = apply_ownership_sql(
            context,
            &format!("ALTER FUNCTION src.f() SET SCHEMA {schema}"),
        )?;
        let context = result.context();
        assert_eq!(context.problems().len(), 1);
        assert_eq!(context.problems()[0].code(), diagnostic);
        for name in ["src", "dst"] {
            let key = OwnershipIdentity::with_arguments(
                ObjectKind::FUNCTION,
                &FullName::with_schema(name, "f"),
                &[],
            );
            assert!(context.exact_routine_definition(&key).is_some());
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_drop_procedure {
    use crate::{
        context::{
            OwnershipInfoRead, ParseContext,
            dependency::{DependencyIdentity, DependencyInfoRead},
        },
        names::FullName,
        test_helpers::{apply_ownership_sql, ownership_context, schema_layer},
    };
    use std::path::Path;

    #[test]
    fn inherited_membership_blocks_the_whole_list_until_detached() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE EXTENSION ext",
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1'",
            "CREATE PROCEDURE public.q() LANGUAGE sql AS 'SELECT 1'",
            "ALTER PROCEDURE public.p DEPENDS ON EXTENSION ext",
            "ALTER EXTENSION ext ADD PROCEDURE public.q()",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let parent = context.freeze();
        let name = FullName::with_schema("public", "p");
        let identity = parent.routine_definitions(&name)[0].ownership_identity(&name);
        let root = DependencyIdentity::routine(&identity.clone().into());
        let child = schema_layer(Path::new("drop.sql"), &parent);
        let denied = apply_ownership_sql(child, "DROP PROCEDURE public.p, public.q CASCADE")?;
        let statement = denied.ast().as_drop_procedure().unwrap();
        assert!(!statement.applicable());
        assert_eq!(statement.targets().len(), 2);
        assert!(
            denied
                .context()
                .exact_routine_definition(&identity)
                .is_some()
        );
        let detached = apply_ownership_sql(
            denied.into_context(),
            "ALTER EXTENSION ext DROP PROCEDURE public.q()",
        )?;
        let dropped = apply_ownership_sql(
            detached.into_context(),
            "DROP PROCEDURE public.p, public.q RESTRICT",
        )?
        .into_context();
        assert!(dropped.exact_routine_definition(&identity).is_none());
        assert!(
            dropped
                .routine_definitions(&FullName::with_schema("public", "q"))
                .is_empty()
        );
        assert!(dropped.dependency_targets(&root).is_empty());
        assert!(!parent.dependency_targets(&root).is_empty());
        assert!(parent.exact_routine_definition(&identity).is_some());
        let recreated = apply_ownership_sql(
            dropped,
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1'",
        )?;
        let result = apply_ownership_sql(recreated.into_context(), "DROP EXTENSION ext")?;
        assert!(
            result
                .context()
                .exact_routine_definition(&identity)
                .is_some()
        );
        Ok(())
    }
}

impl SchemaCatalog {
    pub(super) fn registered_schema_routines(
        &self,
        schema: &str,
    ) -> Vec<std::sync::Arc<OwnershipIdentity>> {
        let mut routines = Vec::new();
        for edge in self.registered_dependents(&DependencyIdentity::Schema(schema.to_owned())) {
            if let DependencyIdentity::Routine(identity) = edge.dependent()
                && edge.kind() == DependencyKind::Normal
                && identity
                    .routine_name()
                    .schema()
                    .is_some_and(|part| part.as_str() == schema)
                && self.functions.contains_declaration(identity)
            {
                routines.push(identity.clone());
            }
        }
        routines
    }

    pub(super) fn move_schema_routine(
        &mut self,
        from: std::sync::Arc<OwnershipIdentity>,
        to: OwnershipIdentity,
    ) -> Result<(), AnalysisError> {
        self.functions.move_binding(&from, &to)?;
        let original = DependencyIdentity::routine(&from);
        let destination = DependencyIdentity::Routine(to.clone().into());
        self.rekey_dependency_target(&original, &destination);
        let source_schema = from
            .routine_name()
            .schema()
            .map(|schema| DependencyIdentity::Schema(schema.as_str().to_owned()));
        if let Some(schema) = source_schema {
            self.unregister_dependency(&schema, &original);
        }
        // Outgoing edges store both the name-based key and the removal action
        // that uses it. Retain their targets and kinds while rekeying the routine.
        for target in self.dependency_targets(&original).to_vec() {
            let Some(edge) = self
                .registered_dependents(&target)
                .iter()
                .find(|edge| edge.dependent() == &original)
            else {
                return AnalysisError::raise_unexpected_none("routine dependency registration");
            };
            let registration = DependentRoutine::registration(to.clone(), edge.kind());
            self.unregister_dependency(&target, &original);
            self.register_dependency(target, registration);
        }
        self.register_namespace(
            to.routine_name(),
            DependentRoutine::registration(to.clone(), DependencyKind::normal()),
        );
        self.move_extension_member(from.as_ref().clone(), to);
        Ok(())
    }

    fn register_routine_dependencies(
        &mut self,
        identity: OwnershipIdentity,
        routine: &Function,
    ) -> Result<(), AnalysisError> {
        let mut references = TypeReferences::default();
        routine.visit_declared_types(&mut references)?;
        let identity = std::sync::Arc::new(identity);
        let dependent = DependencyIdentity::Routine(identity.clone());
        let edge = DependencyRegistration::new(
            dependent.clone(),
            DependencyKind::Normal,
            std::sync::Arc::new(DependentRoutine::new(identity.clone())),
        );
        self.clear_dependency_sources_matching(&dependent, |kind| {
            kind != DependencyKind::ExtensionMember
        });
        self.register_namespace(identity.routine_name(), edge.clone());
        for extension in routine.procedure_extensions() {
            if self.extension_membership_id(&identity) != Some(*extension) {
                self.register_dependency(
                    DependencyIdentity::extension(*extension),
                    DependentRoutine::automatic_dependency(&identity),
                );
            }
        }
        for reference in references.into_types() {
            self.register_type_action(&reference, edge.clone());
        }
        if let Some(name) = routine.language_dependency() {
            self.register_dependency(DependencyIdentity::Language(name.clone()), edge);
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_alter_procedure {
    use crate::{
        ast::ObjectKind,
        context::OwnershipInfoRead,
        names::FullName,
        sem::{OwnershipIdentity, PgBuiltInType, ProcedureAttribute, ProcedureSetting},
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn selected_overload_keeps_owner_and_settings_across_moves() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE PROCEDURE public.p(integer) LANGUAGE sql SET work_mem TO '5MB' AS 'SELECT 1'",
            "CREATE PROCEDURE public.p(text) LANGUAGE sql AS 'SELECT 1'",
            "ALTER PROCEDURE public.p(integer) OWNER TO alice",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let name = FullName::with_schema("public", "p");
        let key = OwnershipIdentity::with_arguments(
            ObjectKind::PROCEDURE,
            &name,
            &[Some(PgBuiltInType::int4())],
        );
        let original = context.exact_routine_definition(&key).unwrap();
        assert!(original.owner().is_some());
        assert_eq!(
            original.procedure_setting("work_mem"),
            Some(&ProcedureSetting::values(vec!["'5MB'".to_owned()]))
        );
        let result = apply_ownership_sql(
            context,
            "ALTER PROCEDURE public.p(integer) SECURITY DEFINER SET work_mem FROM CURRENT",
        )?;
        let statement = result.ast().as_alter_procedure().unwrap();
        let expected = [
            ProcedureAttribute::security_definer(true),
            ProcedureAttribute::set("work_mem", ProcedureSetting::unknown()),
        ];
        assert_eq!(
            statement.action().ordered_attributes(),
            Some(expected.as_slice())
        );
        context = result.into_context();
        for sql in [
            "ALTER PROCEDURE public.p(integer) RENAME TO q",
            "ALTER PROCEDURE public.q SET SCHEMA app",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert!(context.exact_routine_definition(&key).is_none());
        let sibling = context.routine_definitions(&name);
        assert_eq!(sibling.len(), 1);
        assert_eq!(sibling[0].procedure_security_definer(), Some(false));
        let moved = key.with_name(&FullName::with_schema("app", "q"));
        let definition = context.exact_routine_definition(&moved).unwrap();
        assert_eq!(definition.owner(), original.owner());
        assert_eq!(definition.procedure_security_definer(), Some(true));
        assert_eq!(
            definition.procedure_setting("work_mem"),
            Some(&ProcedureSetting::unknown())
        );
        let result = apply_ownership_sql(
            context,
            "ALTER PROCEDURE app.q RESET ALL SECURITY INVOKER SECURITY DEFINER",
        )?;
        let rejected = result.ast().as_alter_procedure().unwrap();
        assert!(!rejected.applicable());
        assert_eq!(rejected.target().identity(), Some(&moved));
        let unchanged = result.context().exact_routine_definition(&moved).unwrap();
        assert_eq!(
            unchanged.procedure_setting("work_mem"),
            Some(&ProcedureSetting::unknown())
        );
        assert_eq!(unchanged.procedure_security_definer(), Some(true));
        Ok(())
    }

    #[test]
    fn settings_apply_in_order() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1'",
            "ALTER PROCEDURE public.p SET work_mem FROM CURRENT SET work_mem TO '6MB' SET search_path TO public",
            "ALTER PROCEDURE public.p SET search_path TO DEFAULT",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let name = FullName::with_schema("public", "p");
        let definition = &context.routine_definitions(&name)[0];
        assert_eq!(
            definition.procedure_setting("work_mem"),
            Some(&ProcedureSetting::values(vec!["'6MB'".to_owned()]))
        );
        assert_eq!(definition.procedure_setting("search_path"), None);
        let result = apply_ownership_sql(context, "ALTER PROCEDURE public.p RESET ALL")?;
        assert_eq!(
            result.context().routine_definitions(&name)[0].procedure_setting("work_mem"),
            None
        );
        Ok(())
    }

    #[rstest::rstest]
    #[case::automatic(false, false)]
    #[case::detached(true, false)]
    #[case::former_member(false, true)]
    fn extension_drop_follows_renamed_procedure(
        #[case] detach: bool,
        #[case] former_member: bool,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE EXTENSION ext",
            "CREATE PROCEDURE public.p() LANGUAGE sql AS 'SELECT 1'",
            "ALTER PROCEDURE public.p DEPENDS ON EXTENSION ext",
            "ALTER PROCEDURE public.p DEPENDS ON EXTENSION ext",
            "ALTER PROCEDURE public.p RENAME TO q",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        if former_member {
            for sql in [
                "ALTER EXTENSION ext ADD PROCEDURE public.q()",
                "ALTER EXTENSION ext DROP PROCEDURE public.q()",
            ] {
                context = apply_ownership_sql(context, sql)?.into_context();
            }
        }
        if detach {
            context = apply_ownership_sql(
                context,
                "ALTER PROCEDURE public.q NO DEPENDS ON EXTENSION ext",
            )?
            .into_context();
        }
        context = apply_ownership_sql(context, "DROP EXTENSION ext")?.into_context();
        assert!(context.problems().is_empty(), "{:?}", context.problems());
        assert_eq!(
            context
                .routine_definitions(&FullName::with_schema("public", "q"))
                .len(),
            usize::from(detach)
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_parallel_safety_catalog_transition {
    use std::path::Path;

    use crate::{
        StringSpan,
        ast::{ObjectKind, StatementNode},
        context::{FunctionInfoWrite, MutSourcePathWithSpan, OwnershipInfoRead, ParseContext},
        names::FullName,
        sem::{
            AlterFunction, FunctionVolatility, OwnershipIdentity, ParallelSafety, PgBuiltInType,
            SemAst, SourcePathWithSpan,
        },
        test_helpers::{apply_ownership_sql, ownership_context, ownership_statement, schema_layer},
    };

    #[test]
    fn rename_moves_only_the_selected_child_binding() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE FUNCTION public.f() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION public.f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
            "ALTER FUNCTION public.f() PARALLEL SAFE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let parent = context.freeze();
        let child = schema_layer(Path::new("rename.sql"), &parent);
        let child =
            apply_ownership_sql(child, "ALTER FUNCTION public.f() RENAME TO g")?.into_context();
        let query = apply_ownership_sql(child, "SELECT * FROM public.g()")?;
        assert!(query.context().problems().is_empty());
        let child = query.into_context().freeze();
        let name = FullName::with_schema("public", "f");
        let old = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &name, &[]);
        let new = old.with_name(&FullName::with_schema("public", "g"));
        let sibling = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &name,
            &[Some(PgBuiltInType::text())],
        );
        assert!(parent.exact_routine_definition(&old).is_some());
        assert!(parent.exact_routine_definition(&new).is_none());
        assert!(child.exact_routine_definition(&old).is_none());
        assert!(child.exact_routine_definition(&sibling).is_some());
        let renamed = child.exact_routine_definition(&new).unwrap();
        assert_eq!(renamed.name(), new.routine_name());
        assert_eq!(renamed.parallel_safety(), Some(ParallelSafety::Safe));
        Ok(())
    }

    // The schema application path must retain the analyzed statement and publish
    // an exact-overload copy that subsequent analyses can read.
    #[test]
    fn preserves_parent_siblings_and_ordered_source_history() -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "CREATE FUNCTION public.f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
            "ALTER FUNCTION public.f(integer) OWNER TO alice",
            "ALTER FUNCTION public.f(integer) PARALLEL SAFE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let parent = context.freeze();
        let path = Path::new("alter.sql");
        let mut context = schema_layer(path, &parent);
        let name = FullName::with_schema("public", "f");
        let identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &name,
            &[Some(PgBuiltInType::int4())],
        );
        let sibling = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &name,
            &[Some(PgBuiltInType::text())],
        );
        let previous = parent.exact_routine_definition(&identity).unwrap();

        for (offset, mode, sql) in [
            (
                10,
                ParallelSafety::Restricted,
                "ALTER FUNCTION public.f(integer) PARALLEL RESTRICTED",
            ),
            (
                90,
                ParallelSafety::Unsafe,
                "ALTER FUNCTION public.f(integer) PARALLEL UNSAFE",
            ),
        ] {
            let span = StringSpan::new(offset, sql.len());
            let source = SourcePathWithSpan::new(path, &span);
            context.set_source_path_with_span(&source);
            let result = apply_ownership_sql(context, sql)?;
            let SemAst::AlterFunction(statement) = result.ast() else {
                panic!("expected analyzed ALTER FUNCTION");
            };
            assert_eq!(statement.target().identity(), Some(&identity));
            assert_eq!(statement.parallel_safety(), Some(mode));
            let location = statement.source().unwrap();
            assert_eq!(location.source_path(), path);
            assert_eq!(location.span(), &span);
            context = result.into_context();
        }

        let query = apply_ownership_sql(context, "SELECT public.f(1), public.f('x'::text)")?;
        assert!(matches!(query.ast(), SemAst::SelectStatement(_)));
        assert!(query.context().problems().is_empty());
        let child = query.into_context().freeze();
        let definition = child.exact_routine_definition(&identity).unwrap();
        assert_eq!(definition.parallel_safety(), Some(ParallelSafety::Unsafe));
        assert_eq!(definition.owner(), previous.owner());
        assert_eq!(previous.parallel_safety(), Some(ParallelSafety::Safe));
        assert_eq!(
            parent
                .exact_routine_definition(&identity)
                .unwrap()
                .parallel_changes()
                .len(),
            1
        );
        assert!(
            child
                .exact_routine_definition(&sibling)
                .unwrap()
                .parallel_changes()
                .is_empty()
        );

        let changes = definition.parallel_changes();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].parallel_safety(), Some(ParallelSafety::Safe));
        assert_eq!(
            changes[1].parallel_safety(),
            Some(ParallelSafety::Restricted)
        );
        assert_eq!(changes[2].parallel_safety(), Some(ParallelSafety::Unsafe));
        assert_eq!(changes[1].source().unwrap().span().offset(), 10);
        assert_eq!(changes[2].source().unwrap().span().offset(), 90);
        Ok(())
    }

    #[rstest::rstest]
    #[case(
        "ALTER FUNCTION public.f VOLATILE PARALLEL UNSAFE",
        "ownership_target_ambiguous"
    )]
    #[case(
        "ALTER FUNCTION public.f() VOLATILE IMMUTABLE PARALLEL UNSAFE",
        "alter_function_duplicate_attribute"
    )]
    #[case(
        "ALTER FUNCTION public.f() VOLATILE PARALLEL UNSAFE PARALLEL UNSAFE",
        "alter_function_duplicate_attribute"
    )]
    #[case("ALTER FUNCTION public.f() RENAME TO f", "conflicting_creation")]
    fn discarded_diagnostics_do_not_apply_rejected_change(
        #[case] sql: &str,
        #[case] diagnostic: &str,
    ) -> testresult::TestResult {
        let mut context = ownership_context();
        for sql in [
            "CREATE FUNCTION public.f() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
            "ALTER FUNCTION public.f() STABLE PARALLEL SAFE",
        ] {
            context = apply_ownership_sql(context, sql)?.into_context();
        }
        let syntax = ownership_statement(sql)?;
        let StatementNode::AlterFunction(ast) = syntax else {
            panic!("expected ALTER FUNCTION");
        };
        context.begin_parameter_type_analysis();
        let rejected = AlterFunction::analyze(&ast, &mut context)?;
        assert!(!rejected.applicable());
        let problems = context.analysis_state_mut().take_problems();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].code(), diagnostic);
        let context = context.apply_alter_function(&rejected)?;
        let subsequent = apply_ownership_sql(context, "SELECT public.f()")?;
        assert!(subsequent.context().problems().is_empty());
        let identity =
            OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, &"public.f".parse()?, &[]);
        let definition = subsequent
            .context()
            .exact_routine_definition(&identity)
            .unwrap();
        assert_eq!(definition.parallel_safety(), Some(ParallelSafety::Safe));
        assert_eq!(definition.volatility(), Some(FunctionVolatility::Stable));
        assert_eq!(definition.parallel_changes().len(), 1);
        Ok(())
    }
}

#[cfg(test)]
mod test_drop_function {
    use std::path::Path;

    use crate::{
        ast::ObjectKind,
        context::{FunctionInfoRead, MutSourcePathWithSpan, ParseContext, ViewInfoRead},
        names::FullName,
        sem::{OwnershipIdentity, PgBuiltInType, SemAst, SourcePathWithSpan, ViewDropCause},
        test_helpers,
        test_helpers::{apply_ownership_sql, schema_layer, source_span},
    };

    #[test]
    fn rejected_drop_is_atomic_and_cascade_retains_shared_provenance() -> testresult::TestResult {
        let context = apply_ownership_sql(
            test_helpers::serial_context(),
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE FUNCTION public.f(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let context =
            apply_ownership_sql(context, "CREATE VIEW public.v AS SELECT public.f(1) AS n")?
                .into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE SEQUENCE public.counter OWNED BY public.v.n",
        )?
        .into_context();
        let context = apply_ownership_sql(
            context,
            "CREATE TABLE sequence_consumer (id bigint DEFAULT nextval('public.counter'))",
        )?
        .into_context();
        let parent = context.freeze();
        let function = FullName::with_schema("public", "f");
        let view = FullName::with_schema("public", "v");
        let identity = OwnershipIdentity::with_arguments(
            ObjectKind::FUNCTION,
            &function,
            &[Some(PgBuiltInType::int4())],
        );

        let restricted = apply_ownership_sql(
            schema_layer(Path::new("restrict.sql"), &parent),
            "DROP FUNCTION public.f(integer) RESTRICT",
        )?;
        assert!(!restricted.context().problems().is_empty());
        let SemAst::DropFunction(statement) = restricted.ast() else {
            panic!("expected analyzed DROP FUNCTION");
        };
        assert!(!statement.applicable());
        assert_eq!(
            statement.dependent_views(),
            &[parent.get_view_impl(&view).unwrap().id()]
        );
        assert!(
            restricted
                .context()
                .catalog()
                .functions
                .deleted(&identity)
                .is_none()
        );
        assert!(restricted.context().get_view_impl(&view).is_some());

        let cascade_path = Path::new("cascade.sql");
        let mut context = schema_layer(cascade_path, &parent);
        let drop_source = SourcePathWithSpan::new(cascade_path, source_span().span());
        context.set_source_path_with_span(&drop_source);
        let result = apply_ownership_sql(context, "DROP FUNCTION public.f(integer) CASCADE")?;
        assert!(result.context().problems().is_empty());
        let child = result.into_context().freeze();
        let (definition, ViewDropCause::Function(initiator), source) =
            child.routines().unwrap().deleted(&identity).unwrap()
        else {
            panic!("expected function deletion")
        };
        assert_eq!(source.unwrap().source_path(), cascade_path);
        let grandchild = schema_layer(Path::new("next.sql"), &child);
        assert!(grandchild.catalog().functions.deleted(&identity).is_some());
        let (_, view_cause) = child.deleted_view(&view).unwrap();
        assert!(definition.source().is_some());
        assert_eq!(initiator.source().unwrap().source_path(), cascade_path);
        let ViewDropCause::Function(cause) = view_cause else {
            panic!("expected DROP FUNCTION provenance");
        };
        assert!(std::sync::Arc::ptr_eq(initiator, cause));
        assert!(child.get_view_impl(&view).is_none());
        test_helpers::assert_view_sequence_cascade(&parent, &child, &view);
        assert!(parent.get_view_impl(&view).is_some());
        assert!(parent.routines().unwrap().deleted(&identity).is_none());
        assert!(
            child
                .get_function_impl(&function)
                .unwrap()
                .get_at(1)
                .is_none()
        );

        let recreated = apply_ownership_sql(
            schema_layer(Path::new("recreate.sql"), &child),
            "CREATE FUNCTION public.f(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?;
        assert!(recreated.context().problems().is_empty());
        assert!(
            recreated
                .context()
                .catalog()
                .functions
                .deleted(&identity)
                .is_none()
        );
        assert!(
            recreated
                .context()
                .get_function_impl(&function)
                .unwrap()
                .get_at(1)
                .is_some()
        );
        Ok(())
    }
}

#[cfg(test)]
mod test_replacement_preserves_routine_privileges {
    use crate::{
        context::OwnershipInfoRead,
        names::FullName,
        test_helpers::{apply_ownership_sql, ownership_context},
    };

    #[test]
    fn replacement_preserves_privilege_history() -> testresult::TestResult {
        let context = apply_ownership_sql(
            ownership_context(),
            "CREATE FUNCTION public.v(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1'",
        )?
        .into_context();
        let context = apply_ownership_sql(
            context,
            "GRANT EXECUTE ON FUNCTION public.v(integer) TO PUBLIC",
        )?
        .into_context();
        let result = apply_ownership_sql(
            context,
            "CREATE OR REPLACE FUNCTION public.v(integer) RETURNS integer LANGUAGE sql AS 'SELECT $1 + 1'",
        )?;
        assert!(result.context().problems().is_empty());
        let name = FullName::with_schema("public", "v");
        assert_eq!(
            result.context().routine_definitions(&name)[0]
                .privilege_declarations()
                .len(),
            1
        );
        Ok(())
    }
}
