use crate::{
    TrieMap,
    ast::ObjectKind,
    context::{
        ParseContext, SequenceInfoRead, SequenceInfoWrite,
        schema_file_context::{SchemaCatalog, SchemaFileContext},
    },
    names::{FullName, TableName},
    sem::{
        AlterSequence, AnalysisError, AnalysisProblem, CreateSequence, Kind,
        search_path::expand_relation_search_path,
    },
};

#[derive(Clone, Debug, Default)]
pub struct SequenceInfoCollection(TrieMap<CreateSequence>);

impl SequenceInfoCollection {
    fn owned_by(&self, table: &TableName) -> Vec<CreateSequence> {
        self.0
            .iter()
            .filter(|(_, definition)| definition.owned_by() == Some(table))
            .map(|(_, definition)| definition.clone())
            .collect()
    }

    fn get(&self, key: &FullName) -> Option<&CreateSequence> {
        self.0.get(&key.to_string())
    }

    pub(super) fn insert(&mut self, key: &FullName, definition: &CreateSequence) {
        self.0.insert(&key.to_string(), definition.clone());
    }
}

impl SequenceInfoRead for SchemaCatalog {
    fn sequence_names(&self) -> Vec<FullName> {
        let mut names = self.base.sequence_names();
        for (_, definition) in self.sequences.0.iter() {
            if !names.contains(definition.name()) {
                names.push(definition.name().clone());
            }
        }
        names
    }

    fn sequences_owned_by(&self, table: &TableName) -> Vec<CreateSequence> {
        let mut sequences = self.sequences.owned_by(table);
        for inherited in self.base.sequences_owned_by(table) {
            if self.sequences.get(inherited.name()).is_none() {
                sequences.push(inherited);
            }
        }
        sequences
    }

    fn get_sequence_impl(&self, key: &FullName) -> Option<&CreateSequence> {
        if let Some(s) = self.sequences.get(key) {
            Some(s)
        } else {
            self.base.get_sequence_impl(key)
        }
    }
}

impl SequenceInfoWrite for SchemaFileContext {
    fn apply_alter_sequence(mut self, alter_seq: &AlterSequence) -> Result<Self, AnalysisError>
    where
        Self: Sized,
    {
        let seq_name = alter_seq.seq_name();
        let Some((key, mut seq)) = expand_relation_search_path(&self, seq_name, |key| {
            self.get_sequence_impl(key)
                .cloned()
                .map(|sequence| (key.clone(), sequence))
        }) else {
            self.report_analysis_problem(AnalysisProblem::sequence_not_found(seq_name))?;
            return Ok(self);
        };
        if seq.apply_alter_if_applicable(alter_seq)? {
            self.inner.catalog.store_sequence(&key, &seq);
        }
        Ok(self)
    }

    fn apply_create_sequence(
        mut self,
        create_sequence: &CreateSequence,
    ) -> Result<Self, AnalysisError> {
        let name = self.creation_name(create_sequence.name(), create_sequence.temporary())?;
        if !self.permits_relation_creation(
            &name,
            Kind::sequence(),
            create_sequence.if_not_exists(),
            false,
        )? {
            return Ok(self);
        }
        self.inner
            .catalog
            .store_sequence(&name, &create_sequence.with_catalog_name(&name));
        self.record_named_extension_member(ObjectKind::SEQUENCE, &name);
        Ok(self)
    }
}

#[cfg(test)]
mod test_sequence_provenance {
    use std::path::Path;

    use crate::{
        context::{ParseContext, SequenceInfoRead, SequenceInfoWrite},
        names::FullName,
        sem::{CreateSequence, Role},
        test_helpers::{
            ownership::{apply_located_ownership_sql, apply_ownership_sql, ownership_context},
            schema_layer, serial,
        },
    };

    #[rstest::rstest]
    #[case::explicit("CREATE SEQUENCE public.items_id_seq")]
    #[case::serial("CREATE TABLE public.items (id serial)")]
    fn catalog_retains_sequence_statement_locations(
        #[case] create: &str,
    ) -> testresult::TestResult {
        let name = FullName::with_schema("public", "items_id_seq");
        let mut inventory = serial::context();
        inventory.insert_role(&Role::from("alice"));
        let base = schema_layer(Path::new("create.sql"), &inventory.freeze());
        let prefix = "-- café\n";
        let alter = "ALTER SEQUENCE public.items_id_seq OWNED BY NONE";
        let source = format!("{prefix}{create};\n{alter};");
        let base = apply_located_ownership_sql(base, &source, create)?;
        let base = apply_located_ownership_sql(base, &source, alter)?;
        assert!(base.problems().is_empty(), "{:?}", base.problems());
        let base = base.freeze();

        let next = schema_layer(Path::new("alter.sql"), &base);
        let owner = "ALTER SEQUENCE public.items_id_seq OWNER TO alice";
        let create_skipped = "CREATE SEQUENCE IF NOT EXISTS public.items_id_seq";
        let create_conflict = "CREATE SEQUENCE public.items_id_seq";
        let invalid_dependency = "ALTER SEQUENCE public.items_id_seq OWNED BY public.missing.id";
        let invalid_owner = "ALTER SEQUENCE public.items_id_seq OWNER TO missing";
        let missing_target = "ALTER SEQUENCE public.missing OWNED BY NONE";
        let next = apply_ownership_sql(next, invalid_dependency)?.into_context();
        let next = apply_ownership_sql(next, invalid_owner)?.into_context();
        assert_eq!(next.problems().len(), 2, "{:?}", next.problems());
        assert!(std::ptr::eq(
            next.get_sequence_impl(&name).unwrap(),
            base.get_sequence_impl(&name).unwrap(),
        ));

        let next_sql = format!("{prefix}{owner};");
        let mut next = apply_located_ownership_sql(next, &next_sql, owner)?;
        next = apply_ownership_sql(next, create_skipped)?.into_context();
        assert_eq!(next.problems().len(), 2, "{:?}", next.problems());
        for rejected in [create_conflict, missing_target] {
            next = apply_ownership_sql(next, rejected)?.into_context();
        }
        assert_eq!(next.problems().len(), 4, "{:?}", next.problems());

        let definition = next.get_sequence_impl(&name).unwrap();
        let creation = definition.creation_location().unwrap();
        assert_eq!(creation.source_path(), Path::new("create.sql"));
        assert_eq!(creation.span().offset(), prefix.len());
        assert_eq!(creation.span().len(), create.len());
        let [first, second] = definition.alter_statements() else {
            panic!("expected two applied alterations");
        };
        let first = first.source_location().unwrap();
        assert_eq!(first.source_path(), Path::new("create.sql"));
        assert_eq!(first.span().offset(), prefix.len() + create.len() + 2);
        assert_eq!(first.span().len(), alter.len());
        let second = second.source_location().unwrap();
        assert_eq!(second.source_path(), Path::new("alter.sql"));
        assert_eq!(second.span().offset(), prefix.len());
        assert_eq!(second.span().len(), owner.len());
        assert_eq!(
            base.get_sequence_impl(&name)
                .unwrap()
                .alter_statements()
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn definition_created_without_sql_can_gain_located_history() -> testresult::TestResult {
        let name = FullName::with_schema("public", "s");
        let inventory = ownership_context().freeze();
        let catalog = schema_layer(Path::new("alter.sql"), &inventory)
            .apply_create_sequence(&CreateSequence::new(&name))?;
        let definition = catalog.get_sequence_impl(&name).unwrap();
        assert!(definition.creation_location().is_none());
        assert!(definition.alter_statements().is_empty());

        let alter = "ALTER SEQUENCE public.s OWNER TO CURRENT_USER";
        let catalog = apply_located_ownership_sql(catalog, alter, alter)?;
        let definition = catalog.get_sequence_impl(&name).unwrap();
        assert!(definition.creation_location().is_none());
        let [applied] = definition.alter_statements() else {
            panic!("expected one applied alteration");
        };
        let location = applied.source_location().unwrap();
        assert_eq!(location.source_path(), Path::new("alter.sql"));
        assert_eq!(location.span().offset(), 0);
        assert_eq!(location.span().len(), alter.len());
        Ok(())
    }
}
