use crate::{
    catalog_objects::Table,
    names::ColumnName,
    sem::{AnalysisError, CheckConstraint, ColumnConstraintTrait, Constraint, PartitionRow},
};

/// Accumulated effective constraints for a partition.
pub(crate) struct PartitionConstraints(Vec<Constraint>);

impl PartitionConstraints {
    pub(crate) const fn new(constraints: Vec<Constraint>) -> Self {
        Self(constraints)
    }

    pub(crate) fn inherit_not_null(&mut self, name: &ColumnName, parent: &Table, child: &Table) {
        if child.inheritable_not_null(name).is_none()
            && !self
                .0
                .iter()
                .any(|c| matches!(c, Constraint::NotNull(n, true) if n.column_name() == name))
            && let Some(n) = parent.inheritable_not_null(name)
        {
            self.0
                .push(Constraint::NotNull(n.for_partition(child.name()), true));
        }
    }

    pub(crate) fn merge_check(
        &mut self,
        row: &mut PartitionRow,
        check: CheckConstraint,
        local: &[CheckConstraint],
    ) -> Result<(), AnalysisError> {
        let mut check = row.bind(check)?;
        for existing in self.0.iter().filter_map(Constraint::as_check).chain(local) {
            if existing.same_inherited_check(&check)
                && !existing.no_inherit()
                && (!check.validated() || existing.validated())
            {
                return Ok(());
            }
            if !check.name().is_empty() && existing.name() == check.name() {
                check.disallow();
            }
        }
        self.0.push(Constraint::Check(check));
        Ok(())
    }

    pub(crate) fn into_constraints(self) -> Vec<Constraint> {
        self.0
    }

    pub(crate) fn sort(&mut self) {
        self.0.sort_by(|a, b| a.name().cmp(b.name()));
    }

    pub(crate) fn check_conflict(&self) -> Option<String> {
        self.0.iter().find_map(|constraint| {
            let check = constraint.as_check()?;
            if check.can_apply() {
                None
            } else {
                Some(format!("incompatible partition CHECK {}", check.name()))
            }
        })
    }

    pub(crate) fn materialize(self, table: &mut Table) -> Result<(), AnalysisError> {
        for constraint in self.0 {
            match &constraint {
                Constraint::Check(check) if !table.has_matching_inherited_check(check) => {
                    table.record_declared_constraint(&constraint)?;
                }
                Constraint::NotNull(n, true)
                    if table.inheritable_not_null(n.column_name()).is_none() =>
                {
                    table.apply_not_null_constraint(&constraint);
                    table.record_declared_constraint(&constraint)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
