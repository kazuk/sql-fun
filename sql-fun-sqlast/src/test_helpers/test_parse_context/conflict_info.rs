use crate::catalog_objects::CollationId;

use crate::{
    catalog_objects::{Collation, OperatorClass},
    context::{ConflictInfoRead, ConflictMasters},
    names::{FullName, TableName},
    sem::{
        AnalysisError, CatalogNameLookup, ConflictArbiterInference, DatabaseCollation,
        InsertArbiter, InsertConflict, InsertInferenceModifiers, infer_from_catalog,
    },
    test_helpers::test_parse_context::{TestContext, TestParseContext},
};

impl TestParseContext {
    pub(crate) fn set_conflict_masters(&mut self, masters: &ConflictMasters) {
        self.masters = Some(masters.clone());
    }

    pub(crate) fn expect_conflict_target(&mut self, target: &TableName) {
        self.expected_conflict_target = Some(target.clone());
    }
    pub(crate) fn set_collation_lookup(&mut self, name: &FullName, result: &CatalogNameLookup) {
        self.collation_results.insert(name.clone(), result.clone());
    }
    pub(crate) fn set_operator_class_lookup(
        &mut self,
        name: &FullName,
        result: &CatalogNameLookup,
    ) {
        self.operator_class_results
            .insert((name.clone(), "btree".to_owned()), result.clone());
    }
    pub(crate) fn expect_conflict_modifiers(
        &mut self,
        modifiers: &[InsertInferenceModifiers],
        arbiters: &[InsertArbiter],
    ) {
        self.expected_conflict_modifiers = Some(modifiers.to_vec());
        self.conflict_arbiters = arbiters.to_vec();
    }
}
impl<Constraints: std::fmt::Debug> ConflictInfoRead for TestContext<Constraints> {
    fn collation_id(&self, name: &FullName) -> Option<CollationId> {
        self.collation_definition(name)?.id()
    }
    fn collation_by_id(&self, id: CollationId) -> Option<&Collation> {
        self.masters.as_ref()?.collation_by_id(id)
    }
    fn database_collation(&self) -> Option<&DatabaseCollation> {
        let masters = self.masters.as_ref()?;
        masters.database()
    }
    fn collation_definition(&self, name: &FullName) -> Option<&Collation> {
        let masters = self.masters.as_ref()?;
        masters.qualified_collation(name)
    }
    fn operator_class_definition(&self, name: &FullName, method: &str) -> Option<&OperatorClass> {
        let masters = self.masters.as_ref()?;
        masters.operator_class(name, method)
    }
    fn lookup_sqlite_collation(&self, name: &FullName) -> CatalogNameLookup {
        self.masters
            .as_ref()
            .expect("explicit test namespace")
            .sqlite_lookup(name)
    }
    fn lookup_collation(&self, name: &FullName) -> CatalogNameLookup {
        self.collation_results
            .get(name)
            .cloned()
            .unwrap_or_else(|| CatalogNameLookup::missing(name))
    }
    fn lookup_operator_class(&self, name: &FullName, method: &str) -> CatalogNameLookup {
        self.operator_class_results
            .get(&(name.clone(), method.to_owned()))
            .cloned()
            .unwrap_or_else(|| CatalogNameLookup::missing(name))
    }
    fn infer_conflict_arbiters(
        &self,
        table: &TableName,
        conflict: &InsertConflict,
    ) -> Result<ConflictArbiterInference, AnalysisError> {
        if let Some(expected) = &self.expected_conflict_modifiers {
            if let Some(expected) = &self.expected_conflict_target {
                assert_eq!(table, expected);
            } else {
                assert_eq!(table.full_name(), &FullName::with_schema("public", "items"));
            }
            assert_eq!(
                conflict.modifiers(),
                expected,
                "bound modifiers supplied to catalog inference"
            );
            Ok(ConflictArbiterInference::complete(&self.conflict_arbiters))
        } else {
            infer_from_catalog(self, table, conflict)
        }
    }
}
