//! Analysis of indexes required by partition attachment.

use crate::{
    catalog_objects::{Index, Table},
    context::{ParseContext, dependency::DependencyIdentity},
    names::FullName,
    sem::{AnalysisError, Constraint, CreateIndex, TableId, TablespaceReference},
};

/// Validated index changes for one partition attachment.
#[derive(Clone, Debug, Default)]
pub struct PartitionIndexPlan {
    changes: Vec<PartitionIndexChange>,
}

#[derive(Clone, Debug, derive_getters::Getters)]
pub(crate) struct PartitionIndexChange {
    #[getter(copy)]
    child: TableId,
    index: Index,
    action: PartitionIndexAction,
}

#[derive(Clone, Debug)]
pub(crate) enum PartitionIndexAction {
    Attach,
    Create(Option<Box<Constraint>>),
}

impl PartitionIndexPlan {
    pub(crate) fn changes(&self) -> &[PartitionIndexChange] {
        &self.changes
    }

    pub(crate) fn analyze(
        parent: &Table,
        child_name: &FullName,
        child: &Table,
        declared: &[CreateIndex],
        context: &mut impl ParseContext,
    ) -> Result<Option<Self>, AnalysisError> {
        let indexes: Vec<_> = context
            .indexes_for_table_id(parent.id())
            .into_iter()
            .cloned()
            .collect();
        let declared: Vec<_> = declared
            .iter()
            .cloned()
            .map(|index| Index::from_create_index(index, context))
            .collect();
        let mut plan = Self::default();
        for index in indexes {
            let constraint = if let Some(owner) = index.owning_constraint() {
                parent.catalog_constraint(owner)
            } else {
                None
            };
            if !plan.analyze_branch(&index, child_name, child, constraint, &declared, context)? {
                return Ok(None);
            }
        }
        Ok(Some(plan))
    }

    fn analyze_branch(
        &mut self,
        parent: &Index,
        child_name: &FullName,
        child: &Table,
        constraint: Option<&Constraint>,
        declared: &[Index],
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let mut candidates: Vec<_> = declared
            .iter()
            .chain(context.indexes_for_table_id(child.id()))
            .cloned()
            .collect();
        for change in self
            .changes
            .iter()
            .filter(|change| change.child == child.id())
        {
            if let Some(candidate) = candidates
                .iter_mut()
                .find(|index| index.id() == change.index.id())
            {
                *candidate = change.index.clone();
            } else {
                candidates.push(change.index.clone());
            }
        }
        let next = if let Some(index) = candidates
            .iter()
            .find(|index| index.partition_parent() == Some(&parent.id()))
        {
            index.clone()
        } else {
            let name = parent.partition_name(child_name, constraint, context, |name| {
                child.catalog_constraint(name.name().as_str()).is_some()
                    || declared.iter().any(|index| index.name() == name)
                    || self
                        .changes
                        .iter()
                        .any(|change| change.index.name() == name)
            });
            let mut copy = parent.for_partition(child, &name, context)?;
            if let Some(candidate) = candidates.iter().find(|index| {
                index.matches_partition_index(&copy)
                    && self.matches_constraint(child, index, constraint)
            }) {
                let mut index = candidate.clone();
                index.attach_to_index(parent.id());
                self.changes.push(PartitionIndexChange {
                    child: child.id(),
                    index: index.clone(),
                    action: PartitionIndexAction::Attach,
                });
                index
            } else {
                let reference = TablespaceReference::for_creation(
                    None,
                    child.temporary(),
                    parent.resolved_tablespace(),
                    child.is_partitioned(),
                    context,
                )?;
                let Some(tablespace) = reference.id() else {
                    return Ok(false);
                };
                copy.set_resolved_tablespace(tablespace);
                let constraint = constraint.cloned().map(|mut key| {
                    if !key.bind_partition_index(name.name().as_str(), copy.id(), parent.id()) {
                        key.rename_index_backed_constraint(name.name().as_str());
                    }
                    Box::new(key)
                });
                self.changes.push(PartitionIndexChange {
                    child: child.id(),
                    index: copy.clone(),
                    action: PartitionIndexAction::Create(constraint),
                });
                copy
            }
        };
        self.analyze_descendants(&next, child.id(), constraint, context)
    }

    fn analyze_descendants(
        &mut self,
        parent: &Index,
        child: TableId,
        constraint: Option<&Constraint>,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        for target in context
            .partition_children(&DependencyIdentity::Table(child))
            .to_vec()
        {
            if let DependencyIdentity::Table(id) = target
                && let Some((name, table)) = context.get_table_by_id(id)
            {
                let name = name.clone();
                let table = table.clone();
                if !self.analyze_branch(parent, &name, &table, constraint, &[], context)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn matches_constraint(
        &self,
        child: &Table,
        candidate: &Index,
        parent: Option<&Constraint>,
    ) -> bool {
        if !matches!(
            parent,
            Some(Constraint::PrimaryKey(_) | Constraint::Unique(_))
        ) {
            return true;
        }
        let Some(owner) = candidate.owning_constraint() else {
            return false;
        };
        let child_constraint = if let Some(constraint) = child.catalog_constraint(owner) {
            Some(constraint)
        } else {
            self.changes.iter().find_map(|change| {
                if change.index.id() == candidate.id()
                    && let PartitionIndexAction::Create(Some(constraint)) = &change.action
                {
                    Some(constraint.as_ref())
                } else {
                    None
                }
            })
        };
        matches!(
            (parent, child_constraint),
            (
                Some(Constraint::PrimaryKey(_)),
                Some(Constraint::PrimaryKey(_))
            ) | (Some(Constraint::Unique(_)), Some(Constraint::Unique(_)))
        )
    }
}
