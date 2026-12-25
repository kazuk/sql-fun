//! Analysis owned by the semantic definitions in this module.

use crate::sem::TableId;
use crate::{
    AstAndContextPair,
    ast::{
        Expr as AstExpr, Literal as AstLiteral, Name as AstName, Sequence as AstSequence,
        SyntaxOption as AstSyntaxOption, SyntaxValue as AstSyntaxValue,
    },
    context::ParseContext,
    names::{ColumnName, FullName, TableName},
    sem::{
        AnalysisError, AnalysisProblem, CreateSequence, Kind, OwnerSpecification, SemAst, ViewId,
        create_seq::{ColumnOwnershipKind, SequenceOwnership, SequenceOwningColumn},
        search_path::expand_relation_search_path,
    },
};
use ::sql_fun_core::analysis_problem::SequenceProblem;

impl CreateSequence {
    pub(crate) fn resolve_identity_owner(
        &mut self,
        context: &mut impl ParseContext,
        table: TableName,
        column: ColumnName,
    ) -> Result<(), AnalysisError> {
        self.owned_by = SequenceOwningColumn::new(table, column)
            .resolve_with_kind(context, ColumnOwnershipKind::Internal)?;
        self.rejected = self.owned_by.is_none();
        Ok(())
    }

    pub(crate) fn owned_column_from_ast_option(
        ast: &AstSyntaxOption,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        if ast.name() != "owned_by" {
            return Ok(None);
        }
        let Some(AstSyntaxValue::Expression(expression)) = &ast.value() else {
            return AnalysisError::raise_unexpected_input("sequence OWNED BY target");
        };
        Self::owned_column_from_ast_expression(expression)
    }

    pub(crate) fn owned_column_from_ast_expression(
        ast: &AstExpr,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        match ast {
            AstExpr::List(parts) => Self::owned_column_from_ast_parts(parts),
            AstExpr::Column(name) => Self::owned_column_from_ast_name(name),
            AstExpr::Literal(literal) => Self::owned_column_from_ast_literal(literal),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identity"),
        }
    }

    pub(crate) fn owned_column_from_ast_parts(
        parts: &[AstExpr],
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        let mut names = Vec::new();
        for part in parts {
            names.push(Self::owned_identifier_from_ast_expression(part)?);
        }
        Self::owned_column_from_ast_name(&AstName::from_parts(&names))
    }

    pub(crate) fn owned_identifier_from_ast_expression(
        ast: &AstExpr,
    ) -> Result<String, AnalysisError> {
        match ast {
            AstExpr::Literal(literal) => Self::owned_identifier_from_ast_literal(literal),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identifier"),
        }
    }

    pub(crate) fn owned_column_from_ast_name(
        ast: &AstName,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        if ast.parts().len() == 1 && ast.parts()[0].eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        let Some((column, table)) = ast.parts().split_last() else {
            return AnalysisError::raise_unexpected_input("sequence OWNED BY column");
        };
        Ok(Some(SequenceOwningColumn::new(
            TableName::from(FullName::from_ast_name(&AstName::from_parts(table))?),
            ColumnName::from(column.as_str()),
        )))
    }

    pub(crate) fn owned_column_from_ast_literal(
        ast: &AstLiteral,
    ) -> Result<Option<SequenceOwningColumn>, AnalysisError> {
        if let AstLiteral::Keyword(keyword) = ast
            && keyword.eq_ignore_ascii_case("none")
        {
            Ok(None)
        } else {
            AnalysisError::raise_unexpected_input("sequence OWNED BY identity")
        }
    }

    pub(crate) fn owned_identifier_from_ast_literal(
        ast: &AstLiteral,
    ) -> Result<String, AnalysisError> {
        match ast {
            AstLiteral::String(name) => Ok(name.clone()),
            _ => AnalysisError::raise_unexpected_input("sequence OWNED BY identifier"),
        }
    }
}

impl SequenceOwningColumn {
    pub(crate) fn resolve(
        self,
        context: &mut impl ParseContext,
    ) -> Result<Option<SequenceOwnership>, AnalysisError> {
        self.resolve_with_kind(context, ColumnOwnershipKind::Automatic)
    }

    fn resolve_with_kind(
        self,
        context: &mut impl ParseContext,
        ownership: ColumnOwnershipKind,
    ) -> Result<Option<SequenceOwnership>, AnalysisError> {
        let Some((relation, kind)) =
            expand_relation_search_path(context, self.table.full_name(), |key| {
                context.object_kind(key).map(|kind| (key.clone(), kind))
            })
        else {
            context.report_analysis_problem(AnalysisProblem::table_not_found(&self.table))?;
            return Ok(None);
        };
        let owner = match kind {
            Kind::Table => context
                .get_table_impl(&relation)
                .filter(|table| table.has_column(&self.column))
                .map(|table| {
                    SequenceOwnership::TableColumn(table.id(), self.column.clone(), ownership)
                }),
            Kind::View => context
                .get_view_impl(&relation)
                .filter(|view| view.has_column(&self.column))
                .map(|view| {
                    SequenceOwnership::ViewColumn(view.id(), self.column.clone(), ownership)
                }),
            _ => {
                context.report_analysis_problem(AnalysisProblem::Sequence(
                    SequenceProblem::OwningWrongKind(relation.to_string().into()),
                ))?;
                return Ok(None);
            }
        };
        let relation = TableName::from(relation);
        if owner.is_none() {
            context.report_analysis_problem(AnalysisProblem::column_not_found_in_table(
                &relation,
                &self.column,
            ))?;
            return Ok(None);
        }
        Ok(owner)
    }
}

impl SequenceOwnership {
    pub(crate) fn permits_sequence(
        &self,
        context: &mut impl ParseContext,
        sequence: &FullName,
        owner: Option<&OwnerSpecification>,
    ) -> Result<bool, AnalysisError> {
        let (relation, relation_owner) = self.bound_owner(context)?;
        let same_schema =
            sequence.catalog() == relation.catalog() && sequence.schema() == relation.schema();
        let different_owners = owner.is_some_and(|owner| owner.conflicts_with(relation_owner));
        if same_schema && !different_owners {
            return Ok(true);
        }
        context.report_analysis_problem(AnalysisProblem::Sequence(
            SequenceProblem::OwnershipMismatch,
        ))?;
        Ok(false)
    }

    fn bound_owner<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<(&'a FullName, Option<&'a OwnerSpecification>), AnalysisError> {
        match self {
            Self::ForeignColumn(id, ..) => {
                let Some(table) = context.foreign_table_by_id(*id) else {
                    return AnalysisError::raise_unexpected_none(
                        "bound sequence owning foreign table",
                    );
                };
                Ok((table.name(), None))
            }
            Self::ViewColumn(id, ..) => Self::view_owner(context, *id),
            Self::Relation(id) | Self::TableColumn(id, ..) => Self::table_owner(context, *id),
            Self::PendingGeneratedColumn(..) => {
                AnalysisError::raise_unexpected_none("bound generated sequence owner")
            }
        }
    }

    fn view_owner(
        context: &impl ParseContext,
        id: ViewId,
    ) -> Result<(&FullName, Option<&OwnerSpecification>), AnalysisError> {
        let Some((name, view)) = context.get_view_by_id(id) else {
            return AnalysisError::raise_unexpected_none("bound sequence owning view");
        };
        Ok((name, view.owner()))
    }

    fn table_owner(
        context: &impl ParseContext,
        id: TableId,
    ) -> Result<(&FullName, Option<&OwnerSpecification>), AnalysisError> {
        let Some((name, table)) = context.get_table_by_id(id) else {
            return AnalysisError::raise_unexpected_none("bound sequence owning table");
        };
        Ok((name, table.owner()))
    }
}

impl CreateSequence {
    pub(crate) fn identity_owner<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<Option<(&'a FullName, &ColumnName)>, AnalysisError> {
        let Some(owner) = self
            .owned_by
            .as_ref()
            .filter(|_| self.is_identity_sequence())
        else {
            return Ok(None);
        };
        let Some(column) = owner.column() else {
            return AnalysisError::raise_unexpected_none("identity sequence owner column");
        };
        Ok(Some((owner.bound_owner(context)?.0, column)))
    }

    pub(crate) fn permits_role_owner_change(
        &self,
        context: &mut impl ParseContext,
        owner: &OwnerSpecification,
    ) -> Result<bool, AnalysisError> {
        if let Some(owning @ SequenceOwnership::ViewColumn(..)) = &self.owned_by
            && Some(owner) != self.owner()
        {
            return owning.permits_sequence(context, self.name(), Some(owner));
        }
        Ok(true)
    }

    pub(crate) fn from_ast_and_apply<TContext>(
        ast: &AstSequence,
        mut context: TContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError>
    where
        TContext: ParseContext,
    {
        let name = FullName::from_ast_name(ast.name())?;
        name.name().lint_identifier_length(&mut context)?;
        let mut sequence = Self::new(&name)
            .with_if_not_exists(ast.if_not_exists())
            .with_temporary(ast.temporary());
        sequence.set_creation_location(context.get_source_path_with_span());
        for option in ast.options() {
            let Some(column) = Self::owned_column_from_ast_option(option)? else {
                continue;
            };
            let Some(owning) = column.resolve(&mut context)? else {
                sequence.rejected = true;
                continue;
            };
            let key = context.creation_name(&name, ast.temporary())?;
            if owning.permits_sequence(&mut context, &key, sequence.owner())? {
                sequence.owned_by = Some(owning);
            } else {
                sequence.rejected = true;
            }
        }
        let context = if sequence.can_apply() {
            context.apply_create_sequence(&sequence)?
        } else {
            context
        };
        Ok(AstAndContextPair::new(
            SemAst::from_create_sequence(&sequence),
            context,
        ))
    }
}

#[cfg(test)]
mod owning_column_tests {
    use crate::{
        context::{
            BaseParseContext, SequenceInfoRead, ViewInfoRead, dependency::DependencyIdentity,
        },
        names::{ColumnName, FullName},
        sem::SemAst,
        test_helpers::{
            ownership::{apply_ownership_sql, ownership_context},
            serial,
        },
    };

    #[test]
    fn alter_reassigns_and_detaches_view_ownership() -> testresult::TestResult {
        let mut context = ownership_context();
        for statement in [
            "CREATE TABLE items (id integer)",
            "CREATE VIEW owner_view AS SELECT id AS output FROM items",
            "CREATE SEQUENCE counter",
            "ALTER SEQUENCE counter OWNER TO alice",
            "ALTER SEQUENCE counter OWNED BY items.id",
            "CREATE VIEW other_view AS SELECT 1 AS output",
            "ALTER VIEW other_view OWNER TO bob",
            "ALTER SEQUENCE counter OWNED BY owner_view.output",
        ] {
            context = apply_ownership_sql(context, statement)?.into_context();
        }
        assert!(context.problems().is_empty());
        let sequence = DependencyIdentity::Sequence(
            context
                .get_sequence_impl(&FullName::with_schema("public", "counter"))
                .unwrap()
                .id(),
        );
        let owner = FullName::with_schema("public", "owner_view");
        let id = ViewInfoRead::get_view_impl(&context, &owner).unwrap().id();
        let view_column = DependencyIdentity::ViewColumn(id, ColumnName::from("output"));
        assert_eq!(
            context.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&context, "public").unwrap()
                ),
                view_column.clone()
            ]
        );

        let context = apply_ownership_sql(
            context,
            "ALTER SEQUENCE counter OWNED BY owner_view.missing",
        )?
        .into_context();
        assert_eq!(context.problems()[0].code(), "column_not_found_in_table");
        assert_eq!(
            context.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&context, "public").unwrap()
                ),
                view_column.clone()
            ]
        );

        let context =
            apply_ownership_sql(context, "ALTER SEQUENCE counter OWNED BY other_view.output")?
                .into_context();
        assert_eq!(context.problems()[1].code(), "sequence_ownership_mismatch");
        assert_eq!(
            context.dependency_targets(&sequence),
            &[
                DependencyIdentity::Schema(
                    crate::context::OwnershipInfoRead::schema_id(&context, "public").unwrap()
                ),
                view_column.clone()
            ]
        );

        let context =
            apply_ownership_sql(context, "ALTER VIEW owner_view OWNER TO bob")?.into_context();
        let context =
            apply_ownership_sql(context, "ALTER SEQUENCE counter OWNER TO alice")?.into_context();
        assert_eq!(context.problems()[2].code(), "sequence_ownership_mismatch");
        let counter = FullName::with_schema("public", "counter");
        assert_eq!(
            context
                .get_sequence_impl(&counter)
                .unwrap()
                .owner()
                .unwrap()
                .name(),
            Some("bob")
        );

        let context =
            apply_ownership_sql(context, "ALTER SEQUENCE counter OWNED BY NONE")?.into_context();
        assert_eq!(
            context.dependency_targets(&sequence),
            &[DependencyIdentity::Schema(
                crate::context::OwnershipInfoRead::schema_id(&context, "public").unwrap()
            )]
        );
        assert!(context.registered_dependents(&view_column).is_empty());
        Ok(())
    }

    #[test]
    fn create_retains_rejected_ownership_in_semantic_result() -> testresult::TestResult {
        let context = serial::context();
        let context = apply_ownership_sql(context, "CREATE SCHEMA other")?.into_context();
        let context =
            apply_ownership_sql(context, "CREATE TABLE items (id integer)")?.into_context();
        let (statement, context) = apply_ownership_sql(
            context,
            "CREATE SEQUENCE other.counter OWNED BY public.items.id",
        )?
        .into_parts();
        let SemAst::CreateSequence(sequence) = statement else {
            panic!("expected analyzed CREATE SEQUENCE");
        };

        assert!(!sequence.can_apply());
        assert_eq!(context.problems()[0].code(), "sequence_ownership_mismatch");
        assert!(
            context
                .get_sequence_impl(&FullName::with_schema("other", "counter"))
                .is_none()
        );
        Ok(())
    }
}
