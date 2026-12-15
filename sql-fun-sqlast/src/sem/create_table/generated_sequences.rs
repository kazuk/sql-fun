//! Analysis owned by the semantic definitions in this module.

use crate::sem::ForeignTableId;
use crate::sem::{SequenceId, TableId};
use crate::{
    ast::{
        Column as AstColumn, ColumnConstraint as AstColumnConstraint, Dialect as AstDialect,
        Name as AstName, TableConstraint as AstTableConstraint, TypeName as AstTypeName,
    },
    context::ParseContext,
    names::{ColumnName, FullName, LocalName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CreateSequence, Kind, SourcePathWithSpan,
        create_seq::ColumnOwnershipKind, search_path::postgres_local_name,
    },
};
use ::sql_fun_core::analysis_problem::{DefElemKey, SequenceProblem, SerialProblem};

enum IdentitySequenceName {
    Implicit,
    Explicit(FullName),
    Rejected,
}

#[derive(Default)]
pub(crate) struct GeneratedSequences {
    implicit: Vec<CreateSequence>,
    // PostgreSQL does not reserve explicit names when choosing implicit ones.
    // Any resulting conflict is rejected before publishing the table.
    explicit: Vec<CreateSequence>,
}

impl GeneratedSequences {
    pub(crate) fn foreign_name_conflict(
        &self,
        context: &mut impl ParseContext,
        relation: &FullName,
    ) -> Result<Option<String>, AnalysisError> {
        let mut seen = std::collections::HashSet::new();
        for seq in self.implicit.iter().chain(&self.explicit) {
            if seq.name() == relation
                || !seen.insert(seq.name())
                || !context.permits_relation_creation(seq.name(), Kind::sequence(), false, false)?
            {
                return Ok(Some(format!("conflicting sequence {}", seq.name())));
            }
        }
        Ok(None)
    }
    pub(crate) fn into_foreign_sequences(mut self, id: ForeignTableId) -> Vec<CreateSequence> {
        self.implicit.append(&mut self.explicit);
        for sequence in &mut self.implicit {
            sequence.bind_foreign_owner(id);
        }
        self.implicit
    }
    pub(crate) fn into_sequences(mut self, id: Option<TableId>) -> Vec<CreateSequence> {
        self.implicit.append(&mut self.explicit);
        for sequence in &mut self.implicit {
            sequence.bind_generated_owner(id);
        }
        self.implicit
    }

    pub(super) fn into_sequences_at(
        mut self,
        source: &SourcePathWithSpan,
        id: TableId,
    ) -> Vec<CreateSequence> {
        for sequence in self.implicit.iter_mut().chain(&mut self.explicit) {
            sequence.set_creation_location(Some(source));
        }
        self.into_sequences(Some(id))
    }

    pub(in crate::sem::create_table) fn stage(
        &mut self,
        context: &impl ParseContext,
        table: &TableName,
        column: &str,
        temporary: bool,
    ) -> (FullName, SequenceId) {
        let name = self.next_name(context, table, column);
        let id = Self::stage_definition(
            &mut self.implicit,
            &name,
            column,
            temporary,
            ColumnOwnershipKind::Automatic,
        );
        (name, id)
    }

    pub(crate) fn stage_identity(
        &mut self,
        context: &mut impl ParseContext,
        table: &TableName,
        temporary: bool,
        column: &AstColumn,
    ) -> Result<bool, AnalysisError> {
        let Some(identity) = column
            .constraints()
            .iter()
            .find(|definition| matches!(definition.constraint(), AstColumnConstraint::Identity(_)))
        else {
            return Ok(true);
        };
        let owner = context.creation_name(table.full_name(), temporary)?;
        let (name, definitions) = match Self::identity_name(context, &owner, identity)? {
            IdentitySequenceName::Rejected => return Ok(false),
            IdentitySequenceName::Explicit(name) => {
                if let Some(schema) = name.schema()
                    && Some(schema) != owner.schema()
                {
                    let target = TableName::from(owner.replace_schema(schema));
                    return self
                        .stage_cross_schema_identity(context, &name, target, column, temporary);
                }
                (name, &mut self.explicit)
            }
            IdentitySequenceName::Implicit => {
                let name = self.next_name(context, &TableName::from(owner), column.name());
                (name, &mut self.implicit)
            }
        };
        Self::stage_definition(
            definitions,
            &name,
            column.name(),
            temporary,
            ColumnOwnershipKind::Internal,
        );
        Ok(true)
    }

    fn stage_cross_schema_identity(
        &mut self,
        context: &mut impl ParseContext,
        name: &FullName,
        target: TableName,
        column: &AstColumn,
        temporary: bool,
    ) -> Result<bool, AnalysisError> {
        // PostgreSQL creates the sequence before looking up its owning column.
        if !context.permits_relation_creation(name, Kind::sequence(), false, false)? {
            return Ok(false);
        }
        let mut sequence = CreateSequence::new(name).with_temporary(temporary);
        sequence.resolve_identity_owner(
            context,
            target,
            ColumnName::from(column.name().as_str()),
        )?;
        let applicable = sequence.can_apply();
        self.explicit.push(sequence);
        Ok(applicable)
    }

    fn identity_name(
        context: &mut impl ParseContext,
        owner: &FullName,
        identity: &AstTableConstraint,
    ) -> Result<IdentitySequenceName, AnalysisError> {
        let mut names = identity.extras().identity_sequence_names();
        let Some(requested) = names.next() else {
            return Ok(IdentitySequenceName::Implicit);
        };
        if names.next().is_some() {
            context.report_analysis_problem(AnalysisProblem::duplicate_def_elem_key(
                DefElemKey::new("sequence_name"),
            ))?;
            return Ok(IdentitySequenceName::Rejected);
        }
        Ok(
            match Self::resolve_explicit_name(context, owner, requested)? {
                Some(name) => IdentitySequenceName::Explicit(name),
                None => IdentitySequenceName::Rejected,
            },
        )
    }

    fn resolve_explicit_name(
        context: &mut impl ParseContext,
        owner: &FullName,
        requested: &AstName,
    ) -> Result<Option<FullName>, AnalysisError> {
        let Ok(requested) = postgres_local_name(requested.parts(), context) else {
            context.report_analysis_problem(AnalysisProblem::Sequence(
                SequenceProblem::OwnershipMismatch,
            ))?;
            return Ok(None);
        };
        Ok(Some(FullName::new(
            &owner.catalog().cloned(),
            &requested.schema().or(owner.schema()).cloned(),
            requested.name(),
        )))
    }

    fn stage_definition(
        definitions: &mut Vec<CreateSequence>,
        name: &FullName,
        column: &str,
        temporary: bool,
        kind: ColumnOwnershipKind,
    ) -> SequenceId {
        let mut sequence = CreateSequence::new(name).with_temporary(temporary);
        sequence.stage_generated_owner(ColumnName::from(column), kind);
        let id = sequence.id();
        definitions.push(sequence);
        id
    }

    fn next_name(&self, context: &impl ParseContext, table: &TableName, column: &str) -> FullName {
        for suffix in 0_u64.. {
            let label = if suffix == 0 {
                "seq".to_owned()
            } else {
                format!("seq{suffix}")
            };
            let local = serial_name(table.full_name().name().as_str(), column, &label);
            let name = FullName::new(
                &table.full_name().catalog().cloned(),
                &table.full_name().schema().cloned(),
                &LocalName::from(local.as_str()),
            );
            if context.object_kind(&name).is_none()
                && &name != table.full_name()
                && !self
                    .implicit
                    .iter()
                    .any(|sequence| sequence.name() == &name)
            {
                return name;
            }
        }
        unreachable!("serial sequence name space exhausted")
    }
}

// PostgreSQL makeObjectName: balance byte lengths, then clip at UTF-8 boundaries.
fn serial_name(table: &str, column: &str, label: &str) -> String {
    let (mut left, mut right) = (table.len(), column.len());
    let available = 63 - label.len() - 2;
    while left + right > available {
        if left > right {
            left -= 1;
        } else {
            right -= 1;
        }
    }
    while !table.is_char_boundary(left) {
        left -= 1;
    }
    while !column.is_char_boundary(right) {
        right -= 1;
    }
    format!("{}_{}_{}", &table[..left], &column[..right], label)
}

#[cfg(test)]
mod serial_name_tests {
    use crate::sem::create_table::generated_sequences::serial_name;

    #[rstest::rstest]
    #[case::ordinary("users", "id", "seq", "users_id_seq")]
    #[case::collision("users", "id", "seq1", "users_id_seq1")]
    #[case::balanced(
        "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
        "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
        "seq",
        "abcdefghijklmnopqrstuvwxyzabc_abcdefghijklmnopqrstuvwxyzabc_seq"
    )]
    #[case::utf8(
        "ああああああああああああああああああああ",
        "いいいいいいいいいいいいいいいいいいいい",
        "seq",
        "あああああああああ_いいいいいいいいい_seq"
    )]
    fn follows_postgres_name_clipping(
        #[case] table: &str,
        #[case] column: &str,
        #[case] label: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(serial_name(table, column, label), expected);
    }
}

impl GeneratedSequences {
    pub(crate) fn integer_for_ast_column(
        ast: &AstColumn,
        context: &impl ParseContext,
    ) -> Option<&'static str> {
        if context.dialect() != AstDialect::postgres() {
            return None;
        }
        Self::integer_for_ast_type(ast.type_name().as_ref()?)
    }

    pub(crate) fn validate_ast_column(
        ast: &AstColumn,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        let syntax = ast.type_name().as_ref().expect("serial declaration type");
        let mut problems = Vec::new();
        if !syntax.array_bounds().is_empty() {
            problems.push(SerialProblem::array());
        }
        if !syntax.modifiers().is_empty() {
            problems.push(SerialProblem::modifier());
        }
        for constraint in ast.constraints() {
            if let Some(problem) = Self::conflict_from_ast_constraint(constraint.constraint()) {
                problems.push(problem);
            }
        }
        let valid = problems.is_empty();
        for problem in problems {
            context.report_problem(AnalysisProblem::serial(problem))?;
        }
        Ok(valid)
    }
}

impl GeneratedSequences {
    pub(crate) fn integer_for_ast_type(ast: &AstTypeName) -> Option<&'static str> {
        if ast.percent_type() || ast.set_of() {
            return None;
        }
        let [name] = ast.name().parts() else {
            return None;
        };
        match name.as_str() {
            "smallserial" | "serial2" => Some("int2"),
            "serial" | "serial4" => Some("int4"),
            "bigserial" | "serial8" => Some("int8"),
            _ => None,
        }
    }

    pub(crate) const fn conflict_from_ast_constraint(
        ast: &AstColumnConstraint,
    ) -> Option<SerialProblem> {
        match ast {
            AstColumnConstraint::Nullability(false, _, _) => Some(SerialProblem::nullable()),
            AstColumnConstraint::Default(_) => Some(SerialProblem::default_conflict()),
            AstColumnConstraint::Identity(_) => Some(SerialProblem::identity()),
            AstColumnConstraint::Generated(_, _) => Some(SerialProblem::generated()),
            _ => None,
        }
    }
}
