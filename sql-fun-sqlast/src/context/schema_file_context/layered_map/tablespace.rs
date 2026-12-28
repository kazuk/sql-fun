//! Layered storage for cluster-wide PostgreSQL tablespace names.

use crate::{
    catalog_objects::{Tablespace, TablespaceId},
    context::{
        FrozenBaseContext, TablespaceInfoRead,
        schema_file_context::layered_map::{Definition, IdentifiedDefinition, LayeredCatalogMap},
    },
    sem::{
        AnalysisError, OwnerSpecification, SourcePathWithSpan, TablespaceChange, TablespaceUpdate,
    },
};

impl Definition<String> for Tablespace {
    type Deletion = Option<SourcePathWithSpan>;

    fn inherited<'a>(base: &'a FrozenBaseContext, key: &String) -> Option<&'a Self> {
        base.tablespace(key)
    }
}

impl IdentifiedDefinition<String> for Tablespace {
    type Id = TablespaceId;

    fn identity(&self) -> TablespaceId {
        self.id()
    }

    fn inherited_key(base: &FrozenBaseContext, id: TablespaceId) -> Option<&String> {
        Some(base.tablespace_by_id(id)?.name_key())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TablespaceCatalog(LayeredCatalogMap<String, Tablespace>);

impl TablespaceCatalog {
    pub(crate) fn postgres_builtins() -> Self {
        let mut catalog = Self::default();
        for (id, name) in [
            (TablespaceId::PG_DEFAULT, "pg_default"),
            (TablespaceId::GLOBAL, "pg_global"),
        ] {
            let definition = Tablespace::builtin(id, name);
            catalog.0.insert(&name.to_owned(), definition);
        }
        catalog
    }

    pub(in crate::context) fn new(base: &FrozenBaseContext) -> Self {
        Self(LayeredCatalogMap::new(base))
    }

    pub(in crate::context) fn get(&self, name: &str) -> Option<&Tablespace> {
        self.0.get(&name.to_owned())
    }

    pub(in crate::context) fn apply(
        &mut self,
        statement: &TablespaceChange,
        space: Option<Tablespace>,
        source: Option<SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        match statement.update() {
            Some(TablespaceUpdate::Create(_)) => self.apply_creation(statement.name(), space),
            Some(TablespaceUpdate::Options(target, _)) => self.apply_options(*target, space),
            Some(TablespaceUpdate::Rename(target, new_name)) => {
                self.apply_rename(*target, new_name, space)
            }
            Some(TablespaceUpdate::Drop(target)) => self.apply_drop(*target, source),
            None => Ok(()),
        }
    }

    fn apply_creation(
        &mut self,
        name: &str,
        space: Option<Tablespace>,
    ) -> Result<(), AnalysisError> {
        let Some(space) = space else {
            return AnalysisError::raise_unexpected_none("tablespace catalog creation");
        };
        self.0.insert(&name.to_owned(), space);
        Ok(())
    }

    fn apply_options(
        &mut self,
        target: TablespaceId,
        space: Option<Tablespace>,
    ) -> Result<(), AnalysisError> {
        let Some((name, _)) = self.0.by_id(target) else {
            return AnalysisError::raise_unexpected_none("resolved tablespace");
        };
        let name = name.clone();
        let Some(space) = space else {
            return AnalysisError::raise_unexpected_none("tablespace catalog update");
        };
        self.0.insert(&name, space);
        Ok(())
    }

    fn apply_rename(
        &mut self,
        target: TablespaceId,
        new_name: &str,
        space: Option<Tablespace>,
    ) -> Result<(), AnalysisError> {
        let Some((name, _)) = self.0.by_id(target) else {
            return AnalysisError::raise_unexpected_none("resolved tablespace");
        };
        let name = name.clone();
        let Some(space) = space else {
            return AnalysisError::raise_unexpected_none("tablespace catalog rename");
        };
        let new_name = new_name.to_owned();
        self.0.rekey(&name, &new_name)?;
        self.0.insert(&new_name, space);
        Ok(())
    }

    fn apply_drop(
        &mut self,
        target: TablespaceId,
        source: Option<SourcePathWithSpan>,
    ) -> Result<(), AnalysisError> {
        let Some((name, space)) = self.0.by_id(target) else {
            return AnalysisError::raise_unexpected_none("resolved tablespace");
        };
        let (name, space) = (name.clone(), space.clone());
        self.0.remove(&name, space, source);
        Ok(())
    }

    pub(in crate::context) fn change_owner(
        &mut self,
        name: &str,
        owner: &OwnerSpecification,
        source: Option<SourcePathWithSpan>,
    ) {
        if let Some(mut space) = self.get(name).cloned() {
            space.set_owner(owner.clone());
            space.record_alteration(source);
            self.0.insert(&name.to_owned(), space);
        }
    }

    pub(in crate::context) fn visit_effective(&self, visit: &mut dyn FnMut(&Tablespace)) {
        for &id in self.0.keys.keys() {
            if let Some(space) = self.by_id(id) {
                visit(space);
            }
        }
        if let Some(base) = &self.0.base {
            base.visit_tablespaces(&mut |space| {
                if !self.0.keys.contains_key(&space.id()) && self.by_id(space.id()).is_some() {
                    visit(space);
                }
            });
        }
    }

    pub(in crate::context) fn by_id(&self, id: TablespaceId) -> Option<&Tablespace> {
        Some(self.0.by_id(id)?.1)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{ParseContext, TablespaceInfoRead},
        test_helpers::{apply, postgres, schema_creation_child},
    };

    #[test]
    fn changes_preserve_effective_identity_and_parent_layer() -> testresult::TestResult {
        let parent = postgres(
            "CREATE TABLESPACE fast LOCATION '/catalog-fixture' WITH (random_page_cost = 2);",
        )?
        .freeze();
        let id = parent.tablespace("fast").expect("created tablespace").id();
        let altered = apply(
            schema_creation_child(parent.clone()),
            "ALTER TABLESPACE fast RENAME TO storage;
             ALTER TABLESPACE storage OWNER TO SESSION_USER;
             ALTER TABLESPACE storage SET (seq_page_cost = 3);
             ALTER TABLESPACE storage RESET (random_page_cost);",
        )?
        .freeze();
        assert!(altered.tablespace("fast").is_none());
        let storage = altered.tablespace_by_id(id).expect("renamed tablespace");
        assert_eq!(storage.name(), "storage");
        assert_eq!(
            storage.owner().expect("updated owner").session_keyword(),
            Some("SESSION_USER")
        );
        assert_eq!(
            storage.options().get("seq_page_cost").map(String::as_str),
            Some("3")
        );
        assert!(!storage.options().contains_key("random_page_cost"));
        assert_eq!(
            parent.tablespace("fast").expect("unchanged parent").id(),
            id
        );

        let dropped = apply(
            schema_creation_child(altered),
            "DROP TABLESPACE storage;
             DROP TABLESPACE IF EXISTS storage;
             CREATE TABLESPACE storage LOCATION '/catalog-fixture';",
        )?
        .freeze();
        assert!(dropped.tablespace_by_id(id).is_none());
        assert_ne!(
            dropped.tablespace("storage").expect("new tablespace").id(),
            id
        );
        Ok(())
    }
}
