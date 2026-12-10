use crate::{
    context::ViewInfoRead,
    names::{FullName, TableName},
    sem::{
        AccessKind, AnalysisError, ViewId,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// Destination of a DML statement.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum DmlTarget {
    /// Catalog table name, or requested name when the statement records a failed lookup.
    Named(TableName),
    /// Bound view destination. The binding lives only in the analysis catalog.
    View(DmlViewTarget),
}

/// A view destination whose catalog identity is available in memory.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DmlViewTarget {
    #[serde(skip)]
    id: Option<ViewId>,
}

impl DmlTarget {
    /// Bound view, if this destination is a view.
    pub const fn view_id(&self) -> Option<ViewId> {
        match self {
            Self::View(DmlViewTarget { id }) => *id,
            Self::Named(_) => None,
        }
    }

    /// Retrieve the visible destination name through the effective catalog.
    pub fn name<'a>(&'a self, catalog: &'a impl ViewInfoRead) -> Option<&'a FullName> {
        match self {
            Self::Named(name) => Some(name.full_name()),
            Self::View(DmlViewTarget { id }) => Some(catalog.get_view_by_id((*id)?)?.0),
        }
    }

    /// The retained table name, or the requested name of a failed destination lookup.
    pub const fn table_name(&self) -> Option<&TableName> {
        match self {
            Self::Named(name) => Some(name),
            Self::View(_) => None,
        }
    }

    pub(crate) fn retain_view(&mut self, id: Option<ViewId>) {
        if let Some(id) = id {
            *self = Self::View(DmlViewTarget { id: Some(id) });
        }
    }

    pub(crate) fn walk_identity<V: SemanticVisitorMut>(&self, visitor: &mut V) {
        match self {
            Self::Named(name) => visitor.relation_identity(name.full_name()),
            Self::View(DmlViewTarget { id: Some(id) }) => visitor.view_identity(*id),
            Self::View(DmlViewTarget { id: None }) => (),
        }
    }

    pub(crate) fn visit_identity<V: SemanticVisitor>(&self, visitor: &mut V) {
        match self {
            Self::Named(name) => visitor.relation_identity(name.full_name()),
            Self::View(DmlViewTarget { id: Some(id) }) => visitor.view_identity(*id),
            Self::View(DmlViewTarget { id: None }) => (),
        }
    }

    pub(crate) fn visit_schema<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Named(name) => visitor.schema_relation(name.full_name(), false),
            Self::View(DmlViewTarget { id: Some(id) }) => visitor.schema_view(*id),
            Self::View(DmlViewTarget { id: None }) => Ok(()),
        }
    }

    pub(crate) fn walk_table<V: SemanticVisitorMut>(&mut self, visitor: &mut V) {
        if let Self::Named(name) = self {
            visitor.table_binding(name);
        }
    }

    pub(crate) fn visit_access<V: SemanticVisitor>(&self, visitor: &mut V, kind: AccessKind) {
        match self {
            Self::Named(name) => {
                visitor.access_action(name.full_name(), kind);
                visitor.table_binding(name);
            }
            Self::View(DmlViewTarget { id: Some(id) }) => visitor.access_view_action(*id, kind),
            Self::View(DmlViewTarget { id: None }) => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::sem::dml_target::{DmlTarget, DmlViewTarget};
    use crate::{context::ViewInfoRead, names::FullName, test_helpers::query_access};

    #[test]
    fn serialized_view_target_has_no_catalog_binding() -> testresult::TestResult {
        let catalog = query_access::object_context();
        let name = FullName::with_schema("public", "v");
        let id = catalog.get_view_impl(&name).unwrap().id();
        let target = DmlTarget::View(DmlViewTarget { id: Some(id) });
        assert_eq!(target.name(&catalog), Some(&name));

        let serialized = ::serde_json::to_value(target)?;
        assert_eq!(serialized, ::serde_json::json!({}));
        let decoded: DmlTarget = ::serde_json::from_value(serialized)?;
        assert!(matches!(
            decoded,
            DmlTarget::View(DmlViewTarget { id: None })
        ));
        assert!(decoded.name(&catalog).is_none());
        Ok(())
    }
}
