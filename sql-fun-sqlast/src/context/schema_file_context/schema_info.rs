use crate::{
    context::{
        BaseParseContext, ConflictInfoRead, ConversionInfoRead, ForeignTableInfoRead,
        IndexInfoRead, OperatorFamilyInfoRead, OperatorInfoRead, SchemaInfoRead, SchemaMember,
        SequenceInfoRead, TableInfoRead, TextSearchConfigurationInfoRead,
        TextSearchDictionaryInfoRead, TextSearchParserInfoRead, TextSearchTemplateInfoRead,
        TypeInfoRead, ViewInfoRead,
        dependency::{DependencyIdentity, DependencyKind},
        schema_file_context::SchemaCatalog,
    },
    names::FullName,
    sem::TypeReference,
};

fn belongs(name: &FullName, schema: &str) -> bool {
    name.schema()
        .is_some_and(|part| part.canonical().as_str() == schema)
}

impl SchemaInfoRead for SchemaCatalog {
    fn schema_members(&self, schema: &str) -> Vec<SchemaMember<'_>> {
        let mut members = Vec::new();
        for edge in self.registered_dependents(&DependencyIdentity::Schema(schema.to_owned())) {
            if edge.kind() != DependencyKind::Normal {
                continue;
            }
            let member = match edge.dependent() {
                DependencyIdentity::Table(id) => self
                    .get_table_by_id(*id)
                    .filter(|(name, _)| belongs(name, schema))
                    .map(|(name, value)| SchemaMember::Table(name, value)),
                DependencyIdentity::View(id) => self
                    .get_view_by_id(*id)
                    .filter(|(name, _)| belongs(name, schema))
                    .map(|(name, value)| SchemaMember::View(name, value)),
                DependencyIdentity::Sequence(id) => self
                    .get_sequence_by_id(*id)
                    .filter(|(name, _)| belongs(name, schema))
                    .map(|(name, value)| SchemaMember::Sequence(name, value)),
                DependencyIdentity::Routine(identity)
                    if belongs(identity.routine_name(), schema) =>
                {
                    self.functions
                        .registered_definition(identity)
                        .map(|value| SchemaMember::Routine(identity, value))
                }
                DependencyIdentity::ForeignTable(id) => self
                    .foreign_table_binding(*id)
                    .filter(|binding| belongs(binding.name(), schema))
                    .map(|binding| {
                        SchemaMember::ForeignTable(binding.name(), binding.definition())
                    }),
                DependencyIdentity::Type(TypeReference::Bound(reference)) => self
                    .type_declaration_impl(reference.id())
                    .filter(|(name, _)| belongs(name, schema))
                    .map(|(name, value)| SchemaMember::Type(name, value)),
                DependencyIdentity::Index(id) => self
                    .get_index_by_id(*id)
                    .filter(|value| value.sql_name().is_some_and(|name| belongs(name, schema)))
                    .map(SchemaMember::Index),
                DependencyIdentity::Collation(id) => self
                    .collation_by_id(*id)
                    .filter(|value| value.schema() == schema)
                    .map(SchemaMember::Collation),
                DependencyIdentity::Conversion(id) => self
                    .conversion_by_id(*id)
                    .filter(|value| belongs(value.name(), schema))
                    .map(SchemaMember::Conversion),
                DependencyIdentity::TextSearchParser(id) => self
                    .text_search_parser_by_id(*id)
                    .filter(|value| belongs(value.name(), schema))
                    .map(SchemaMember::TextSearchParser),
                DependencyIdentity::TextSearchTemplate(id) => self
                    .text_search_template_by_id(*id)
                    .filter(|value| belongs(value.name(), schema))
                    .map(SchemaMember::TextSearchTemplate),
                DependencyIdentity::TextSearchDictionary(id) => self
                    .text_search_dictionary_by_id(*id)
                    .filter(|value| belongs(value.name(), schema))
                    .map(SchemaMember::TextSearchDictionary),
                DependencyIdentity::TextSearchConfiguration(id) => self
                    .text_search_configuration_binding(*id)
                    .filter(|(name, _)| belongs(name, schema))
                    .map(|(name, value)| SchemaMember::TextSearchConfiguration(name, value)),
                DependencyIdentity::Operator(id) => self
                    .operator_by_id(*id)
                    .filter(|value| {
                        value
                            .name()
                            .full_name()
                            .is_some_and(|name| belongs(&name, schema))
                    })
                    .map(|value| SchemaMember::Operator(Box::new(value))),
                DependencyIdentity::BoundOperatorClass(id) => self
                    .operator_class_by_id(*id)
                    .filter(|value| belongs(&value.qualified_name(), schema))
                    .map(SchemaMember::OperatorClass),
                DependencyIdentity::OperatorFamily(id) => self
                    .operator_family_by_id(*id)
                    .filter(|value| belongs(value.key().name(), schema))
                    .map(SchemaMember::OperatorFamily),
                _ => None,
            };
            if let Some(member) = member {
                members.push(member);
            }
        }
        members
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
