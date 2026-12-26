mod ast;

use crate::{
    context::trigger_relation_name,
    names::FullName,
    sem::{
        AnalysisError, DropDependencyBehavior, ParseContext, SemAst, SemanticVisitor,
        TriggerIdentity, ViewId, create_trigger::TriggerRelation,
    },
};

/// Resolved DROP TRIGGER and the completed lookup outcome.
/// An IF EXISTS no-op retains the requested names and any resolved relation.
#[derive(Debug, Clone)]
pub struct DropTrigger {
    requested: FullName,
    requested_target: Option<FullName>,
    sqlite_target: Option<TriggerRelation>,
    identity: Option<TriggerIdentity>,
    found: bool,
    if_exists: bool,
    behavior: Option<DropDependencyBehavior>,
}
impl DropTrigger {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if let Some(target) = self.target_binding() {
            target.visit(visitor)?;
        }
        Ok(())
    }

    pub(crate) fn new(
        requested: &FullName,
        requested_target: &FullName,
        identity: Option<&TriggerIdentity>,
        found: bool,
        if_exists: bool,
        behavior: DropDependencyBehavior,
    ) -> Self {
        Self {
            requested: requested.clone(),
            requested_target: Some(requested_target.clone()),
            sqlite_target: None,
            identity: identity.cloned(),
            found,
            if_exists,
            behavior: Some(behavior),
        }
    }
    pub(crate) fn sqlite(
        requested: &FullName,
        identity: Option<&TriggerIdentity>,
        target: Option<&TriggerRelation>,
        if_exists: bool,
    ) -> Self {
        Self {
            requested: requested.clone(),
            requested_target: None,
            sqlite_target: target.cloned(),
            identity: identity.cloned(),
            found: target.is_some(),
            if_exists,
            behavior: None,
        }
    }
    pub(crate) const fn target_binding(&self) -> Option<&TriggerRelation> {
        if let Some(target) = &self.sqlite_target {
            Some(target)
        } else if let Some(identity) = &self.identity {
            identity.bound_relation()
        } else {
            None
        }
    }

    /// Current owning relation name in the effective catalog.
    pub fn target<'a>(&'a self, context: &'a impl ParseContext) -> Option<&'a FullName> {
        trigger_relation_name(self.target_binding()?, context)
    }

    /// Bound owning view, when the trigger belongs to a view.
    pub const fn view_target(&self) -> Option<ViewId> {
        if let Some(TriggerRelation::View(id)) = self.target_binding() {
            Some(*id)
        } else {
            None
        }
    }
    /// Trigger name supplied by the statement.
    pub const fn requested_name(&self) -> &FullName {
        &self.requested
    }
    /// ON relation supplied by PostgreSQL; absent in SQLite.
    pub const fn requested_target(&self) -> Option<&FullName> {
        self.requested_target.as_ref()
    }
    /// Resolved dialect-specific identity; absent if unqualified lookup found no object.
    pub const fn identity(&self) -> Option<&TriggerIdentity> {
        self.identity.as_ref()
    }
    /// Whether the trigger lookup found an effective definition.
    pub const fn found(&self) -> bool {
        self.found
    }
    /// Whether missing relations and triggers are accepted as no-ops.
    pub const fn if_exists(&self) -> bool {
        self.if_exists
    }
    /// Requested PostgreSQL dependency behavior; absent in SQLite.
    pub const fn behavior(&self) -> Option<DropDependencyBehavior> {
        self.behavior
    }
    pub(crate) fn apply<C: ParseContext>(&self, context: C) -> Result<C, AnalysisError> {
        if !self.found {
            return Ok(context);
        }
        let identity = self
            .identity
            .as_ref()
            .expect("found trigger has resolved identity");
        let Some(target) = self.target(&context).cloned() else {
            return Ok(context);
        };
        let source = context.get_source_path_with_span().cloned();
        context
            .cancel_trigger(identity, source.as_ref())?
            .dissociate_trigger(&target, identity.name())
    }
}

#[cfg(test)]
mod test_drop_masks_inherited_definition_and_recreation_replaces_the_tombstone {
    use crate::{
        context::{ParseContext, TriggerInfoRead},
        test_helpers,
        test_helpers::heavy,
    };

    #[test]
    fn drop_masks_inherited_definition_and_recreation_replaces_the_tombstone()
    -> testresult::TestResult {
        let parent = heavy::drop_trigger_catalog()?;
        let child = test_helpers::drop_trigger_apply(
            test_helpers::drop_trigger_layer(&parent),
            "DROP TRIGGER audit ON item_view",
        )?
        .into_context()
        .freeze();
        assert!(
            child
                .trigger(&test_helpers::drop_trigger_identity())
                .is_none()
        );
        assert!(
            test_helpers::drop_trigger_layer(&child)
                .trigger(&test_helpers::drop_trigger_identity())
                .is_none()
        );
        assert!(
            parent
                .trigger(&test_helpers::drop_trigger_identity())
                .is_some()
        );
        assert!(
            test_helpers::drop_trigger_layer(&parent)
                .trigger(&test_helpers::drop_trigger_identity())
                .is_some()
        );
        assert_eq!(test_helpers::drop_trigger_active_count(&parent), 2);
        assert_eq!(test_helpers::drop_trigger_active_count(&child), 1);
        let grandchild = test_helpers::drop_trigger_apply(
            test_helpers::drop_trigger_layer(&child),
            test_helpers::DROP_TRIGGER_CREATE_AUDIT,
        )?
        .into_context()
        .freeze();
        assert!(
            grandchild
                .trigger(&test_helpers::drop_trigger_identity())
                .is_some()
        );
        assert_eq!(test_helpers::drop_trigger_active_count(&grandchild), 2);
        assert!(
            child
                .trigger(&test_helpers::drop_trigger_identity())
                .is_none()
        );
        Ok(())
    }
}

#[cfg(test)]
#[cfg(feature = "sqlite")]
mod test_drop_masks_inherited_trigger_and_recreation_preserves_other_links {
    use crate::{
        context::{ParseContext, TriggerInfoRead},
        names::FullName,
        test_helpers,
        test_helpers::heavy,
    };

    #[test]
    fn drop_masks_inherited_trigger_and_recreation_preserves_other_links() -> testresult::TestResult
    {
        let parent = heavy::drop_trigger_sqlite_catalog()?;
        let pair = test_helpers::drop_trigger_sqlite_apply(
            test_helpers::drop_trigger_sqlite_layer(&parent),
            "DROP TRIGGER AUDIT",
        )?;
        let drop = pair.ast().trigger_drop().unwrap();
        assert_eq!(
            drop.identity(),
            Some(&test_helpers::drop_trigger_sqlite_identity())
        );
        assert_eq!(
            drop.target(pair.context()),
            Some(&FullName::with_schema("main", "item_view"))
        );
        assert!(drop.requested_target().is_none());
        assert!(drop.behavior().is_none());
        let child = pair.into_context().freeze();
        assert!(
            child
                .trigger(&test_helpers::drop_trigger_sqlite_identity())
                .is_none()
        );
        assert!(
            test_helpers::drop_trigger_sqlite_layer(&child)
                .trigger(&test_helpers::drop_trigger_sqlite_identity())
                .is_none()
        );
        assert_eq!(test_helpers::drop_trigger_sqlite_active_count(&child), 1);
        assert_eq!(test_helpers::drop_trigger_sqlite_active_count(&parent), 2);
        assert!(
            test_helpers::drop_trigger_sqlite_layer(&parent)
                .trigger(&test_helpers::drop_trigger_sqlite_identity())
                .is_some()
        );
        let recreated = test_helpers::drop_trigger_sqlite_apply(
            test_helpers::drop_trigger_sqlite_layer(&child),
            test_helpers::DROP_TRIGGER_SQLITE_CREATE_AUDIT,
        )?
        .into_context()
        .freeze();
        assert_eq!(
            test_helpers::drop_trigger_sqlite_active_count(&recreated),
            2
        );
        assert!(
            recreated
                .trigger(&test_helpers::drop_trigger_sqlite_identity())
                .is_some()
        );
        Ok(())
    }
}
impl SemAst {
    /// Retain a resolved DROP TRIGGER statement.
    pub fn drop_trigger(statement: &DropTrigger) -> Self {
        Self::DropTrigger(statement.clone())
    }
    /// Inspect DROP TRIGGER semantics and completed lookup outcome.
    pub const fn trigger_drop(&self) -> Option<&DropTrigger> {
        if let Self::DropTrigger(statement) = self {
            Some(statement)
        } else {
            None
        }
    }
}
