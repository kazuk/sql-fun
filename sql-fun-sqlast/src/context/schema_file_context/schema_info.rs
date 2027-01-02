use crate::{
    catalog_objects::CollationId,
    context::{
        ConflictInfoRead, ConversionInfoRead, ForeignTableInfoRead, IndexInfoRead,
        NamedCatalogKind, OperatorFamilyInfoRead, OperatorInfoRead, SchemaInfoRead, SchemaMember,
        SequenceInfoRead, TableInfoRead, TextSearchConfigurationInfoRead,
        TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead, TypeId,
        TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyInfoRead, DependencyKind},
        schema_file_context::SchemaCatalog,
    },
    names::{FullName, SchemaName},
    sem::{
        ConversionId, ForeignTableId, IndexId, OperatorClassId, OperatorFamilyId, OperatorId,
        OwnershipIdentity, SequenceId, TableId, TextSearchConfigurationId, TextSearchDictionaryId,
        TextSearchParserId, TextSearchTemplateId, TypeReference, ViewId,
    },
};

fn belongs(name: &FullName, schema: &str) -> bool {
    name.schema()
        .is_some_and(|part| part.canonical().as_str() == schema)
}

impl SchemaInfoRead for SchemaCatalog {
    fn sqlite_database(&self, name: &str) -> Option<SchemaName> {
        if let Some(builtin) = ["main", "temp"]
            .into_iter()
            .find(|builtin| name.eq_ignore_ascii_case(builtin))
        {
            return Some(SchemaName::from(builtin));
        }
        todo!("SQLite attached database catalog (#550)")
    }

    fn visit_schema_keys(&self, visit: &mut dyn FnMut(&FullName, Option<&str>)) {
        self.base.visit_schema_keys(visit);
        self.visit_local_names(&mut |kind, name| match kind {
            NamedCatalogKind::OperatorClass(method) | NamedCatalogKind::OperatorFamily(method) => {
                visit(name, Some(method))
            }
            _ => visit(name, None),
        });
        self.local_operators(&mut |name, _, _| visit(name, None));
        self.operators.visit_shell_names(visit);
        self.collations.visit_schema_keys(visit);
    }

    fn schema_members(&self, schema: &str) -> Vec<SchemaMember<'_>> {
        let mut members = Vec::new();
        for edge in self.registered_dependents(&DependencyIdentity::Schema(schema.to_owned())) {
            if edge.kind() != DependencyKind::Normal {
                continue;
            }
            let member = self.resolve_schema_member(schema, edge.dependent());
            if let Some(member) = member {
                members.push(member);
            }
        }
        members
    }
}

impl SchemaCatalog {
    fn resolve_schema_member<'a>(
        &'a self,
        schema: &str,
        identity: &'a DependencyIdentity,
    ) -> Option<SchemaMember<'a>> {
        match identity {
            DependencyIdentity::Table(id) => self.schema_table(schema, *id),
            DependencyIdentity::View(id) => self.schema_view(schema, *id),
            DependencyIdentity::Sequence(id) => self.schema_sequence(schema, *id),
            DependencyIdentity::ForeignTable(id) => self.schema_foreign_table(schema, *id),
            DependencyIdentity::Type(TypeReference::Bound(reference)) => {
                self.schema_type(schema, reference.id())
            }
            DependencyIdentity::Index(id) => self.schema_index(schema, *id),
            DependencyIdentity::Collation(id) => self.schema_collation(schema, *id),
            DependencyIdentity::Conversion(id) => self.schema_conversion(schema, *id),
            DependencyIdentity::TextSearchParser(id) => self.schema_text_search_parser(schema, *id),
            DependencyIdentity::TextSearchTemplate(id) => {
                self.schema_text_search_template(schema, *id)
            }
            DependencyIdentity::TextSearchDictionary(id) => {
                self.schema_text_search_dictionary(schema, *id)
            }
            DependencyIdentity::TextSearchConfiguration(id) => {
                self.schema_text_search_configuration(schema, *id)
            }
            DependencyIdentity::Operator(id) => self.schema_operator(schema, *id),
            DependencyIdentity::BoundOperatorClass(id) => self.schema_operator_class(schema, *id),
            DependencyIdentity::OperatorFamily(id) => self.schema_operator_family(schema, *id),
            DependencyIdentity::Routine(identity) => self.schema_routine(schema, identity),
            _ => None,
        }
    }
    fn schema_table(&self, schema: &str, id: TableId) -> Option<SchemaMember<'_>> {
        self.get_table_by_id(id)
            .filter(|(name, _)| belongs(name, schema))
            .map(|(name, value)| SchemaMember::Table(name, value))
    }
    fn schema_view(&self, schema: &str, id: ViewId) -> Option<SchemaMember<'_>> {
        self.get_view_by_id(id)
            .filter(|(name, _)| belongs(name, schema))
            .map(|(name, value)| SchemaMember::View(name, value))
    }
    fn schema_sequence(&self, schema: &str, id: SequenceId) -> Option<SchemaMember<'_>> {
        self.get_sequence_by_id(id)
            .filter(|(name, _)| belongs(name, schema))
            .map(|(name, value)| SchemaMember::Sequence(name, value))
    }
    fn schema_foreign_table(&self, schema: &str, id: ForeignTableId) -> Option<SchemaMember<'_>> {
        self.foreign_table_binding(id)
            .filter(|binding| belongs(binding.name(), schema))
            .map(|binding| SchemaMember::ForeignTable(binding.name(), binding.definition()))
    }
    fn schema_type(&self, schema: &str, id: TypeId) -> Option<SchemaMember<'_>> {
        self.type_declaration_impl(id)
            .filter(|(name, _)| belongs(name, schema))
            .map(|(name, value)| SchemaMember::Type(name, value))
    }
    fn schema_index(&self, schema: &str, id: IndexId) -> Option<SchemaMember<'_>> {
        self.get_index_by_id(id)
            .filter(|value| value.sql_name().is_some_and(|name| belongs(name, schema)))
            .map(SchemaMember::Index)
    }
    fn schema_collation(&self, schema: &str, id: CollationId) -> Option<SchemaMember<'_>> {
        self.collation_by_id(id)
            .filter(|value| value.schema() == schema)
            .map(SchemaMember::Collation)
    }
    fn schema_conversion(&self, schema: &str, id: ConversionId) -> Option<SchemaMember<'_>> {
        self.conversion_by_id(id)
            .filter(|value| belongs(value.name(), schema))
            .map(SchemaMember::Conversion)
    }
    fn schema_text_search_parser(
        &self,
        schema: &str,
        id: TextSearchParserId,
    ) -> Option<SchemaMember<'_>> {
        self.text_search_parser_by_id(id)
            .filter(|value| belongs(value.name(), schema))
            .map(SchemaMember::TextSearchParser)
    }
    fn schema_text_search_template(
        &self,
        schema: &str,
        id: TextSearchTemplateId,
    ) -> Option<SchemaMember<'_>> {
        self.text_search_template_by_id(id)
            .filter(|value| belongs(value.name(), schema))
            .map(SchemaMember::TextSearchTemplate)
    }
    fn schema_text_search_dictionary(
        &self,
        schema: &str,
        id: TextSearchDictionaryId,
    ) -> Option<SchemaMember<'_>> {
        self.text_search_dictionary_by_id(id)
            .filter(|value| belongs(value.name(), schema))
            .map(SchemaMember::TextSearchDictionary)
    }
    fn schema_text_search_configuration(
        &self,
        schema: &str,
        id: TextSearchConfigurationId,
    ) -> Option<SchemaMember<'_>> {
        self.text_search_configuration_binding(id)
            .filter(|(name, _)| belongs(name, schema))
            .map(|(name, value)| SchemaMember::TextSearchConfiguration(name, value))
    }
    fn schema_operator(&self, schema: &str, id: OperatorId) -> Option<SchemaMember<'_>> {
        self.operator_by_id(id)
            .filter(|value| {
                value
                    .name()
                    .full_name()
                    .is_some_and(|name| belongs(&name, schema))
            })
            .map(|value| SchemaMember::Operator(Box::new(value)))
    }
    fn schema_operator_class(&self, schema: &str, id: OperatorClassId) -> Option<SchemaMember<'_>> {
        self.operator_class_by_id(id)
            .filter(|value| belongs(&value.qualified_name(), schema))
            .map(SchemaMember::OperatorClass)
    }
    fn schema_operator_family(
        &self,
        schema: &str,
        id: OperatorFamilyId,
    ) -> Option<SchemaMember<'_>> {
        self.operator_family_by_id(id)
            .filter(|value| belongs(value.key().name(), schema))
            .map(SchemaMember::OperatorFamily)
    }
    fn schema_routine<'a>(
        &'a self,
        schema: &str,
        identity: &'a OwnershipIdentity,
    ) -> Option<SchemaMember<'a>> {
        if !belongs(identity.routine_name(), schema) {
            return None;
        }
        self.functions
            .registered_definition(identity)
            .map(|value| SchemaMember::Routine(identity, value))
    }
}

#[cfg(test)]
mod test_schema_members {
    use crate::{
        context::{ParseContext, SchemaInfoRead, SchemaMember},
        test_helpers::{apply, postgres, schema_creation_child as child},
    };

    #[test]
    fn follows_effective_members_across_frozen_layers() -> testresult::TestResult {
        let parent = postgres(
            "CREATE SCHEMA src; CREATE SCHEMA dst;
             CREATE TABLE src.items (id integer);
             CREATE SEQUENCE src.old_seq;
             CREATE FUNCTION src.f() RETURNS integer LANGUAGE sql AS 'SELECT 1';",
        )?
        .freeze();
        let changed = apply(
            child(parent.clone()),
            "ALTER TABLE src.items SET SCHEMA dst;
             DROP SEQUENCE src.old_seq;
             CREATE SEQUENCE src.new_seq;",
        )?;
        assert!(changed.problems().is_empty(), "{:?}", changed.problems());
        let source = changed.schema_members("src");
        assert!(
            source
                .iter()
                .any(|member| matches!(member, SchemaMember::Routine(_, _)))
        );
        assert!(source.iter().any(|member| matches!(member, SchemaMember::Sequence(name, _) if name.name().as_str() == "new_seq")));
        assert!(
            !source
                .iter()
                .any(|member| matches!(member, SchemaMember::Table(..)))
        );
        assert!(!source.iter().any(|member| matches!(member, SchemaMember::Sequence(name, _) if name.name().as_str() == "old_seq")));
        assert!(changed.schema_members("dst").iter().any(|member| matches!(member, SchemaMember::Table(name, _) if name.name().as_str() == "items")));
        let original = parent.schema_members("src");
        assert!(original.iter().any(|member| matches!(member, SchemaMember::Table(name, _) if name.name().as_str() == "items")));
        assert!(original.iter().any(|member| matches!(member, SchemaMember::Sequence(name, _) if name.name().as_str() == "old_seq")));
        assert!(parent.schema_members("dst").is_empty());
        Ok(())
    }
}
