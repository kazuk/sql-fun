use crate::{
    context::ParseContext,
    names::{FullName, TableName},
    sem::{
        AccessKind, AnalysisError, TableId, ViewId,
        traversal::{SemanticVisitor, SemanticVisitorMut},
    },
};

/// Destination of a DML statement.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum DmlTarget {
    /// Requested name when the statement has no completed catalog binding.
    Named(TableName),
    /// Bound table destination.
    #[serde(skip)]
    Table(TableId),
    /// Bound view destination. The binding lives only in the analysis catalog.
    #[serde(skip)]
    View(DmlViewTarget),
}

/// A view destination whose catalog identity is available in memory.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct DmlViewTarget {
    id: ViewId,
}

impl DmlTarget {
    /// Bound view, if this destination is a view.
    pub const fn view_id(&self) -> Option<ViewId> {
        match self {
            Self::View(DmlViewTarget { id }) => Some(*id),
            Self::Named(_) | Self::Table(_) => None,
        }
    }

    /// Bound table, if this destination is a table.
    pub const fn table_id(&self) -> Option<TableId> {
        match self {
            Self::Table(id) => Some(*id),
            Self::Named(_) | Self::View(_) => None,
        }
    }

    /// Retrieve the visible destination name through the effective catalog.
    pub fn name<'a>(&'a self, catalog: &'a impl ParseContext) -> Option<&'a FullName> {
        match self {
            Self::Named(name) => Some(name.full_name()),
            Self::Table(id) => Some(catalog.get_table_by_id(*id)?.0),
            Self::View(DmlViewTarget { id }) => Some(catalog.get_view_by_id(*id)?.0),
        }
    }

    /// The name of a destination without a completed catalog binding.
    pub const fn table_name(&self) -> Option<&TableName> {
        match self {
            Self::Named(name) => Some(name),
            Self::View(_) | Self::Table(_) => None,
        }
    }

    pub(crate) fn retain_binding(&mut self, context: &impl ParseContext, view: Option<ViewId>) {
        if let Some(id) = view {
            *self = Self::View(DmlViewTarget { id });
        } else if let Self::Named(name) = self
            && let Some(table) = context.get_table_impl(name.full_name())
        {
            *self = Self::Table(table.id());
        }
    }

    pub(crate) fn walk_identity<V: SemanticVisitorMut>(&self, visitor: &mut V) {
        match self {
            Self::Named(name) => visitor.relation_identity(name.full_name()),
            Self::Table(id) => visitor.table_identity(*id),
            Self::View(DmlViewTarget { id }) => visitor.view_identity(*id),
        }
    }

    pub(crate) fn visit_identity<V: SemanticVisitor>(&self, visitor: &mut V) {
        match self {
            Self::Named(name) => visitor.relation_identity(name.full_name()),
            Self::Table(id) => visitor.table_identity(*id),
            Self::View(DmlViewTarget { id }) => visitor.view_identity(*id),
        }
    }

    pub(crate) fn visit_schema<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        match self {
            Self::Named(name) => visitor.schema_relation(name.full_name(), false),
            Self::Table(id) => visitor.schema_table(*id),
            Self::View(DmlViewTarget { id }) => visitor.schema_view(*id),
        }
    }

    pub(crate) fn walk_table<V: SemanticVisitorMut>(&mut self, visitor: &mut V) {
        if let Self::Named(name) = self {
            visitor.table_binding(name);
        }
    }

    pub(crate) fn visit_access<V: SemanticVisitor>(&self, visitor: &mut V, kind: AccessKind) {
        match self {
            Self::Named(name) => Self::visit_named_access(name, visitor, kind),
            Self::Table(id) => visitor.access_table_action(*id, kind),
            Self::View(DmlViewTarget { id }) => visitor.access_view_action(*id, kind),
        }
    }

    fn visit_named_access<V: SemanticVisitor>(name: &TableName, visitor: &mut V, kind: AccessKind) {
        visitor.access_action(name.full_name(), kind);
        visitor.table_binding(name);
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        context::{TableInfoRead, ViewInfoRead},
        names::FullName,
        sem::dml_target::{DmlTarget, DmlViewTarget},
        test_helpers::query_access,
    };

    #[test]
    fn serde_cannot_create_or_serialize_a_bound_target() -> testresult::TestResult {
        let catalog = query_access::object_context();
        let name = FullName::with_schema("public", "v");
        let id = catalog.get_view_impl(&name).unwrap().id();
        let target = DmlTarget::View(DmlViewTarget { id });
        assert_eq!(target.name(&catalog), Some(&name));

        assert!(::serde_json::to_value(target).is_err());

        let name = FullName::with_schema("public", "a");
        let id = catalog.get_table_impl(&name).unwrap().id();
        let target = DmlTarget::Table(id);
        assert_eq!(target.name(&catalog), Some(&name));
        assert!(::serde_json::to_value(target).is_err());

        assert!(::serde_json::from_value::<DmlTarget>(::serde_json::json!({})).is_err());
        assert!(::serde_json::from_value::<DmlTarget>(::serde_json::Value::Null).is_err());
        Ok(())
    }
}
