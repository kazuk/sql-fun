use crate::{
    TrieMap,
    ast::ObjectKind,
    context::{
        ExtensionInfoRead, FunctionInfoRead, FunctionInfoWrite, OwnershipInfoRead, ParseContext,
        ViewInfoRead,
        dependency::{
            CatalogDependent, DependencyIdentity, DependencyKind, DependencyRegistration,
            DependencyRemovalSource,
        },
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::FullName,
    sem::{
        AlterFunction, AlterProcedure, AnalysisError, CreateFunction, DropFunction, DropProcedure,
        ExtensionMembershipChange, FunctionOverloadCollection, FunctionTombstone, OverloadVariant,
        OwnershipIdentity, ViewTombstone, traversal::TypeReferences,
    },
};

#[derive(Debug)]
pub(super) struct DependentRoutine(std::sync::Arc<OwnershipIdentity>);

impl DependentRoutine {
    pub(super) fn automatic_dependency(member: &OwnershipIdentity) -> DependencyRegistration {
        Self::registration(member, DependencyKind::owned())
    }

    pub(super) fn extension_registration(member: &OwnershipIdentity) -> DependencyRegistration {
        Self::registration(member, DependencyKind::ExtensionMember)
    }

    fn registration(member: &OwnershipIdentity, kind: DependencyKind) -> DependencyRegistration {
        let identity = std::sync::Arc::new(member.clone());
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
        DependentRoutine::registration(identity, DependencyKind::normal())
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
        if let Some(extension) = context.extension_membership(&self.0) {
            let change =
                ExtensionMembershipChange::removed(extension, &self.0, source.source_span());
            context.inner.catalog.apply_extension_membership(&change);
        }
        context
            .inner
            .catalog
            .function_tombstones
            .insert(self.0.as_ref().clone(), None);
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct FunctionDefinitionCollection(TrieMap<Vec<CreateFunction>>, Vec<FullName>);

impl FunctionDefinitionCollection {
    pub(super) fn visit_definitions(&self, visit: &mut dyn FnMut(&FullName, &CreateFunction)) {
        for name in &self.1 {
            if let Some(definitions) = self.0.get(&name.to_string()) {
                for definition in definitions {
                    visit(name, definition);
                }
            }
        }
    }

    pub(super) fn append_names(&self, names: &mut Vec<FullName>) {
        for name in &self.1 {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    pub(super) fn replace(&mut self, name: &FullName, definitions: &[CreateFunction]) {
        self.0.insert(&name.to_string(), definitions.to_vec());
        if !self.1.contains(name) {
            self.1.push(name.clone());
        }
    }

    pub(super) fn definitions(&self, name: &FullName) -> Vec<CreateFunction> {
        self.0.get(&name.to_string()).cloned().unwrap_or_default()
    }
    pub(super) fn insert(&mut self, name: &FullName, create_function: &CreateFunction) {
        let mut definitions = self.definitions(name);
        for definition in create_function.split_definitions() {
            let identity = definition.ownership_identity(name);
            definitions.retain(|existing| existing.ownership_identity(name) != identity);
            definitions.push(definition);
        }
        self.replace(name, &definitions);
    }
}

impl SchemaFileContext {
    fn move_procedure_identity(&mut self, from: &OwnershipIdentity, to: &OwnershipIdentity) {
        let catalog = &mut self.inner.catalog;
        catalog.clear_dependencies(&DependencyIdentity::routine(&from.clone().into()));
        catalog.function_tombstones.insert(from.clone(), None);
        catalog.function_tombstones.remove(to);
        catalog.move_extension_member(from.clone(), to.clone());
        if let Some(extension) = self.extension_membership(to) {
            let change = ExtensionMembershipChange::created(
                extension,
                to,
                self.inner.catalog.source.as_ref(),
            );
            self.update_extension_dependencies(&change);
        }
    }
}

impl FunctionInfoRead for SchemaCatalog {
    fn function_tombstone(&self, identity: &OwnershipIdentity) -> Option<&FunctionTombstone> {
        if let Some(tombstone) = self.function_tombstones.get(identity) {
            return tombstone.as_ref();
        }
        if CreateFunction::contains_identity(
            &self.functions.definitions(identity.name()),
            identity.name(),
            identity,
        ) {
            return None;
        }
        self.base.function_tombstone(identity)
    }

    fn declared_routine_names(&self) -> Vec<FullName> {
        let mut names = self.base.declared_routine_names();
        self.functions.append_names(&mut names);
        names
    }

    fn is_aggregate_impl(&self, name: &FullName) -> bool {
        if self.functions.definitions(name).is_empty()
            && !self
                .function_tombstones
                .keys()
                .any(|identity| identity.name() == name)
        {
            self.base.is_aggregate_impl(name)
        } else {
            self.routine_definitions(name)
                .iter()
                .any(CreateFunction::catalog_aggregate)
        }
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
        if self.function_tombstones.is_empty() {
            return false;
        }
        let arguments = overload.declaration_arguments();
        let identity = OwnershipIdentity::with_arguments(ObjectKind::FUNCTION, name, &arguments);
        self.function_tombstones.contains_key(&identity)
    }
}

#[cfg(test)]
mod test_expression_classification {
    use crate::{
        context::{BaseParseContext, FunctionInfoRead, ParseContext},
        names::FullName,
        test_helpers::{ownership::apply_ownership_sql, sampling::schema_context},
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
        use crate::test_helpers::function_overloads as test_helpers;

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
    fn apply_alter_procedure(mut self, statement: &AlterProcedure) -> Result<Self, AnalysisError> {
        let Some(identity) = statement
            .target()
            .identity()
            .filter(|_| statement.applicable())
        else {
            return Ok(self);
        };
        let Some(mut definition) = self.exact_routine_definition(identity) else {
            return AnalysisError::raise_unexpected_input(
                "ALTER PROCEDURE definition missing from catalog",
            );
        };
        let mut target = identity.clone();
        if let Some(destination) = statement.destination() {
            if destination == identity.name() {
                return Ok(self);
            }
            target = identity.with_name(destination);
            self.move_procedure_identity(identity, &target);
        }
        statement.apply_to(&mut definition);
        let catalog = &mut self.inner.catalog;
        catalog.register_routine_dependencies(target.clone(), &definition)?;
        catalog.functions.insert(target.name(), &definition);
        Ok(self)
    }

    fn apply_alter_function(mut self, statement: &AlterFunction) -> Result<Self, AnalysisError> {
        let Some(identity) = statement
            .target()
            .identity()
            .filter(|_| statement.applicable())
        else {
            return Ok(self);
        };
        let Some(mut definition) = self.exact_routine_definition(identity) else {
            return AnalysisError::raise_unexpected_input(
                "ALTER FUNCTION definition missing from catalog",
            );
        };
        definition.apply_attributes(statement);
        self.inner
            .catalog
            .functions
            .insert(identity.name(), &definition);
        Ok(self)
    }

    fn apply_drop_procedure(mut self, statement: &DropProcedure) -> Result<Self, AnalysisError> {
        if let Some(plan) = statement.removals() {
            plan.apply(&mut self, statement.removal_source())?;
        }
        Ok(self)
    }

    fn apply_drop_function(mut self, statement: &DropFunction) -> Result<Self, AnalysisError> {
        if !statement.applicable() {
            return Ok(self);
        }
        let cause = std::sync::Arc::new(statement.clone());
        let mut removals = Vec::new();
        for identity in statement.targets() {
            let Some(definition) = self.exact_routine_definition(identity) else {
                return AnalysisError::raise_unexpected_input(
                    "DROP FUNCTION definition missing from catalog",
                );
            };
            removals.push((
                identity.clone(),
                Some(FunctionTombstone::new(definition, &cause)),
            ));
        }
        let mut views = Vec::new();
        for id in statement.dependent_views() {
            let Some((name, definition)) = self.get_view_by_id(*id) else {
                return AnalysisError::raise_unexpected_input(
                    "DROP FUNCTION dependent view missing from catalog",
                );
            };
            views.push((
                name.clone(),
                ViewTombstone::for_function_drop(definition.clone(), &cause),
            ));
        }
        self.apply_dependency_removals(
            statement.dependency_removals(),
            DependencyRemovalSource::from_function_drop(&cause),
        )?;
        for (identity, _) in &removals {
            self.clear_dependencies(&DependencyIdentity::Routine(identity.clone().into()));
        }
        // A cascade can remove both a view and other views using its row type.
        // Clear every removed view's column edges before masking any row type.
        for (_, tombstone) in &views {
            let id = tombstone.definition().id();
            self.inner.catalog.clear_view_query_dependencies(id);
            self.inner
                .catalog
                .clear_view_default_dependencies(tombstone.definition());
            self.inner
                .catalog
                .clear_view_column_types(tombstone.definition().column_dependencies());
        }
        for (name, tombstone) in views {
            self.inner.catalog.mask_view(name, tombstone)?;
        }
        self.inner.catalog.function_tombstones.extend(removals);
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
        let existing = OwnershipInfoRead::routine_definitions(&self, name);
        let mut candidates = Vec::new();
        let mut new_members = Vec::new();
        for mut candidate in create_function.split_definitions() {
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
        if let Some(shell) = create_function.implicit_shell() {
            let name = shell.full_name().expect("named shell");
            let mut definition = shell.clone();
            definition.set_shell_or_base_creation_location(create_function.source());
            let catalog = &mut self.inner.catalog;
            catalog.vacate_generated_array_name(name);
            catalog.renamed_types.remove(name);
            catalog
                .types
                .store_definition(name, definition, create_function.implicit_shell_id());
            self.inner.catalog.register_type_namespace(name);
            self.record_named_extension_member(ObjectKind::TYPE, name);
        }
        for candidate in candidates {
            let identity = candidate.ownership_identity(name);
            self.inner.catalog.function_tombstones.remove(&identity);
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
mod test_drop_procedure {
    use crate::{
        context::{
            BaseParseContext, OwnershipInfoRead, ParseContext, dependency::DependencyIdentity,
        },
        names::FullName,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            schema_layer,
        },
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
    fn register_routine_dependencies(
        &mut self,
        identity: OwnershipIdentity,
        routine: &CreateFunction,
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
        self.register_namespace(identity.name(), edge.clone());
        for extension in routine.procedure_extensions() {
            if self.extension_membership(&identity) != Some(extension.as_str()) {
                self.register_dependency(
                    DependencyIdentity::extension(extension),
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
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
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
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context, ownership_statement},
            schema_layer,
        },
    };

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
        test_helpers::{ownership::apply_ownership_sql, schema_layer, serial, source_span},
    };

    #[test]
    fn rejected_drop_is_atomic_and_cascade_retains_shared_provenance() -> testresult::TestResult {
        let context = apply_ownership_sql(
            serial::context(),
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
        assert!(restricted.context().function_tombstone(&identity).is_none());
        assert!(restricted.context().get_view_impl(&view).is_some());

        let cascade_path = Path::new("cascade.sql");
        let mut context = schema_layer(cascade_path, &parent);
        let drop_source = SourcePathWithSpan::new(cascade_path, source_span().span());
        context.set_source_path_with_span(&drop_source);
        let result = apply_ownership_sql(context, "DROP FUNCTION public.f(integer) CASCADE")?;
        assert!(result.context().problems().is_empty());
        let child = result.into_context().freeze();
        let function_tombstone = child.function_tombstone(&identity).unwrap();
        let view_tombstone = child.view_tombstone(&view).unwrap();
        assert!(function_tombstone.definition().source().is_some());
        assert_eq!(
            function_tombstone.cause().source().unwrap().source_path(),
            cascade_path
        );
        let ViewDropCause::Function(cause) = view_tombstone.cause() else {
            panic!("expected DROP FUNCTION provenance");
        };
        assert!(std::ptr::eq(function_tombstone.cause(), cause.as_ref()));
        assert!(child.get_view_impl(&view).is_none());
        serial::assert_view_sequence_cascade(&parent, &child, &view);
        assert!(parent.get_view_impl(&view).is_some());
        assert!(parent.function_tombstone(&identity).is_none());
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
        assert!(recreated.context().function_tombstone(&identity).is_none());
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
        test_helpers::ownership::{apply_ownership_sql, ownership_context},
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
