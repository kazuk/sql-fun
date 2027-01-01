//! Binds SEARCH/CYCLE keys and publishes the generated CTE output.

use std::collections::HashSet;

use crate::{
    ast::{Cte, Cycle, QueryBody},
    context::ParseContext,
    names::{ColumnName, LocalName},
    sem::{
        AnalysisError, AnalysisProblem, ColumnCollection, ColumnDefinition, CommonType,
        CteStatement, OperatorIdentity, OperatorLookupService, PgBuiltInType, QueryProblem,
        ResultColumnCollection, ScalarAnalysisContext, SemScalarExpr, SemanticVisitor,
        SemanticVisitorMut, TypeDefinition, TypeReference,
    },
};

/// A recursive CTE with SEARCH or CYCLE output columns.
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SearchCycleCte {
    body: CteStatement,
    search: Option<PathColumn>,
    cycle: Option<CycleColumns>,
    columns: ResultColumnCollection,
    valid: bool,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct PathColumn {
    name: ColumnName,
    keys: Vec<KeyBinding>,
    breadth_first: bool,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct KeyBinding {
    name: ColumnName,
    position: Option<usize>,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
struct CycleColumns {
    mark: ColumnName,
    value: Option<SemScalarExpr>,
    default: Option<SemScalarExpr>,
    mark_type: Option<TypeReference>,
    comparison: Option<OperatorIdentity>,
    path: PathColumn,
}

impl SearchCycleCte {
    pub(super) fn lint_names(
        entry: &Cte,
        context: &mut impl ParseContext,
    ) -> Result<(), AnalysisError> {
        if let Some(search) = entry.search() {
            LocalName::from(search.sequence()).lint_identifier_length(context)?;
        }
        if let Some(cycle) = entry.cycle() {
            LocalName::from(cycle.mark()).lint_identifier_length(context)?;
            LocalName::from(cycle.path()).lint_identifier_length(context)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_generated_name_lint {
    use crate::{
        ast::{Dialect, StatementNode},
        parse_statements,
        sem::cte::SearchCycleCte,
        test_helpers,
        test_helpers::configuration,
    };

    #[test]
    fn checks_each_generated_name_assignment_once() {
        let mut context = test_helpers::indirection_schema("", true).unwrap();
        context.set_lint_configuration(&configuration("[lint.long_identifier]\nenable = true"));
        let sql = r#"WITH RECURSIVE t(n) AS (SELECT 1 UNION ALL SELECT n FROM t WHERE false)
            SEARCH BREADTH FIRST BY n SET sssssssssssssssssssssssssssssssssssssssssssssssssssssssssss
            CYCLE n SET mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm
            USING ppppppppppppppppppppppppppppppppppppppppppppppppppppppppppp
            SELECT t.*, t.* FROM t"#;
        let statement = parse_statements(sql, Dialect::postgres())
            .next()
            .unwrap()
            .unwrap();
        let StatementNode::Query(query) = statement.into_test_node() else {
            panic!("expected query");
        };
        let [entry] = query.with().entries().as_slice() else {
            panic!("expected one CTE");
        };
        SearchCycleCte::lint_names(entry, &mut context).unwrap();
        assert_eq!(
            context
                .problems()
                .iter()
                .map(|problem| problem.code())
                .collect::<Vec<_>>(),
            ["long_identifier", "long_identifier", "long_identifier"],
        );
    }
}

impl SearchCycleCte {
    pub(super) fn attach(
        entry: &Cte,
        body: CteStatement,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<CteStatement, AnalysisError> {
        let mut valid = Self::validate_shape(entry, &body, context)?;
        let base = body.result_columns().cloned().unwrap_or_default();
        let search = entry.search().as_ref().map(|search| {
            PathColumn::bind(
                search.sequence(),
                search.columns(),
                search.breadth_first(),
                &base,
            )
        });
        let cycle = entry
            .cycle()
            .as_ref()
            .map(|cycle| CycleColumns::bind(cycle, &base, context, scope))
            .transpose()?;

        let mut generated = HashSet::new();
        if let Some(search) = &search {
            valid &= search.validate(context, "SEARCH")?;
            valid &= Self::validate_name(context, &base, &mut generated, &search.name)?;
        }
        if let Some(cycle) = &cycle {
            valid &= cycle.mark_type.is_some();
            valid &= cycle.path.validate(context, "CYCLE")?;
            valid &= Self::validate_name(context, &base, &mut generated, &cycle.mark)?;
            valid &= Self::validate_name(context, &base, &mut generated, &cycle.path.name)?;
        }
        let mut result = Self {
            body,
            search,
            cycle,
            columns: base,
            valid,
        };
        result.refresh_columns();
        Ok(CteStatement::SearchCycle(Box::new(result)))
    }

    fn validate_shape(
        entry: &Cte,
        body: &CteStatement,
        context: &mut impl ParseContext,
    ) -> Result<bool, AnalysisError> {
        if matches!(body, CteStatement::InvalidRecursive(_)) {
            return Ok(false);
        }
        let Some((_, set)) = entry
            .body()
            .recursive_union(entry.name(), context.dialect())
        else {
            return reject(context, "SEARCH and CYCLE require a recursive UNION");
        };
        if matches!(set.left().body(), QueryBody::Set(_))
            || matches!(set.right().body(), QueryBody::Set(_))
        {
            return reject(
                context,
                "each arm of a UNION with SEARCH or CYCLE must be a SELECT",
            );
        }
        if !set.right().has_top_level_cte_source(entry.name()) {
            return reject(
                context,
                "SEARCH and CYCLE require a top-level recursive source in the right arm",
            );
        }
        Ok(true)
    }

    fn validate_name(
        context: &mut impl ParseContext,
        base: &ResultColumnCollection,
        generated: &mut HashSet<ColumnName>,
        name: &ColumnName,
    ) -> Result<bool, AnalysisError> {
        if base.has_column(name) || !generated.insert(name.clone()) {
            return reject(context, &format!("generated column {name} is already used"));
        }
        Ok(true)
    }

    pub(super) const fn columns(&self) -> &ResultColumnCollection {
        &self.columns
    }

    pub(super) fn resolved_column(
        &self,
        name: &ColumnName,
        index: Option<usize>,
        skip: usize,
    ) -> Option<ColumnDefinition> {
        let result = if let Some(index) = index {
            self.columns.get_column_at(index)
        } else {
            self.columns.get_column_with_skip_count(name, skip)
        };
        result.map(|column| column.create_column_definition())
    }

    fn refresh_columns(&mut self) {
        self.columns = self.body.result_columns().cloned().unwrap_or_default();
        if !self.valid {
            return;
        }
        if let Some(search) = &self.search {
            search.append_to(&mut self.columns);
        }
        if let Some(cycle) = &self.cycle {
            self.columns
                .append_generated(&cycle.mark, cycle.mark_type.clone(), cycle.not_null());
            cycle.path.append_to(&mut self.columns);
        }
    }

    pub(super) fn walk<V: SemanticVisitorMut>(
        &mut self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        if !self.valid && !matches!(self.body, CteStatement::InvalidRecursive(_)) {
            visitor.invalid_recursive_cte();
        }
        if let Some(cycle) = &mut self.cycle {
            for value in [&mut cycle.value, &mut cycle.default].into_iter().flatten() {
                value.walk(visitor)?;
            }
        }
        self.body.walk(visitor)?;
        self.refresh_columns();
        Ok(())
    }

    pub(super) fn visit<V: SemanticVisitor>(&self, visitor: &mut V) -> Result<(), AnalysisError> {
        if let Some(cycle) = &self.cycle {
            for value in [&cycle.value, &cycle.default].into_iter().flatten() {
                value.visit(visitor)?;
            }
            if let Some(operator) = &cycle.comparison {
                visitor.operator_overload(operator);
            }
        }
        self.body.visit(visitor)?;
        if self.valid {
            if let Some(search) = &self.search {
                visitor.generated_cte_output(&search.name, search.key_positions());
            }
            if let Some(cycle) = &self.cycle {
                visitor.generated_cte_output(&cycle.mark, cycle.path.key_positions());
                visitor.generated_cte_output(&cycle.path.name, cycle.path.key_positions());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_search_bindings {
    use crate::{
        ast::Dialect,
        names::ColumnName,
        sem::{CteStatement, PgBuiltInType, TypeDefinition},
        test_helpers::resolve,
    };

    #[rstest::rstest]
    #[case("n", Some(0))]
    #[case("missing", None)]
    fn binds_against_aliased_output(#[case] key: &str, #[case] position: Option<usize>) {
        let sql = format!(
            "WITH RECURSIVE t(n) AS (SELECT 1 AS original UNION ALL SELECT n FROM t WHERE false)
             SEARCH BREADTH FIRST BY {key} SET seq SELECT * FROM t"
        );
        let (query, _) = resolve(&sql, Dialect::postgres(), true).unwrap();
        let cte = &query.query_clauses().unwrap().with()[0];
        let CteStatement::SearchCycle(cte) = cte.statement() else {
            panic!("expected retained SEARCH definition");
        };
        let [key] = cte.search.as_ref().unwrap().keys.as_slice() else {
            panic!("expected one key");
        };
        assert_eq!(key.position, position);
        let generated = cte
            .columns()
            .get_result_column_def(&ColumnName::from("seq"));
        if position.is_some() {
            let ty = generated.unwrap().get_type_cloned().unwrap();
            let Some(TypeDefinition::ImplicitComposite(fields)) = ty.type_definition() else {
                panic!("expected stored anonymous row definition");
            };
            assert_eq!(
                fields.get_at(0).unwrap().get_type_cloned(),
                Some(PgBuiltInType::int8())
            );
            assert_eq!(
                fields.get_at(1).unwrap().get_type_cloned(),
                Some(PgBuiltInType::int4())
            );
        } else {
            assert!(generated.is_none());
        }
    }
}

impl PathColumn {
    fn bind(
        name: &str,
        keys: &[String],
        breadth_first: bool,
        base: &ResultColumnCollection,
    ) -> Self {
        let keys = keys
            .iter()
            .map(|key| {
                let name = ColumnName::from(key.as_str());
                let position = base.output_position(&name);
                KeyBinding { name, position }
            })
            .collect();
        Self {
            name: ColumnName::from(name),
            keys,
            breadth_first,
        }
    }

    fn validate(
        &self,
        context: &mut impl ParseContext,
        clause: &str,
    ) -> Result<bool, AnalysisError> {
        let mut names = HashSet::new();
        let mut valid = true;
        for key in &self.keys {
            if key.position.is_none() {
                valid &= reject(
                    context,
                    &format!("{clause} column {} is absent from the CTE output", key.name),
                )?;
            } else if !names.insert(&key.name) {
                valid &= reject(
                    context,
                    &format!("{clause} column {} is specified more than once", key.name),
                )?;
            }
        }
        Ok(valid)
    }

    fn key_positions(&self) -> impl Iterator<Item = usize> + '_ {
        self.keys.iter().filter_map(|key| key.position)
    }

    fn append_to(&self, columns: &mut ResultColumnCollection) {
        let mut fields = ColumnCollection::default();
        if self.breadth_first {
            fields.push(&ColumnDefinition::new(
                &Some(ColumnName::from("*DEPTH*")),
                Some(&PgBuiltInType::int8()),
                Some(true),
                &[],
            ));
        }
        for index in self.key_positions() {
            if let Some(column) = columns.get_column_at(index) {
                fields.push(&column.create_column_definition());
            }
        }
        let row = TypeReference::dynamic(&TypeDefinition::implicit_composite(&fields));
        let ty = if self.breadth_first {
            row
        } else {
            row.array_type()
        };
        columns.append_generated(&self.name, Some(ty), Some(true));
    }
}

impl CycleColumns {
    fn bind(
        cycle: &Cycle,
        base: &ResultColumnCollection,
        context: &mut impl ParseContext,
        scope: &ScalarAnalysisContext<'_>,
    ) -> Result<Self, AnalysisError> {
        let value = cycle
            .value()
            .as_ref()
            .map(|expr| SemScalarExpr::from_ast_scalar_in(expr, context, scope))
            .transpose()?;
        let default = cycle
            .default()
            .as_ref()
            .map(|expr| SemScalarExpr::from_ast_scalar_in(expr, context, scope))
            .transpose()?;
        let (mark_type, comparison) = match (&value, &default) {
            (None, None) => (Some(PgBuiltInType::bool()), None),
            (Some(value), Some(default)) => Self::resolve_type(context, value, default)?,
            _ => {
                return Err(AnalysisError::unexpected_input_error(
                    "incomplete CYCLE mark values",
                ));
            }
        };
        Ok(Self {
            mark: ColumnName::from(cycle.mark().as_str()),
            value,
            default,
            mark_type,
            comparison,
            path: PathColumn::bind(cycle.path(), cycle.columns(), false, base),
        })
    }

    fn resolve_type(
        context: &mut impl ParseContext,
        value: &SemScalarExpr,
        default: &SemScalarExpr,
    ) -> Result<(Option<TypeReference>, Option<OperatorIdentity>), AnalysisError> {
        let [Some(value), Some(default)] = [value, default].map(SemScalarExpr::common_type_input)
        else {
            return Ok((None, None));
        };
        let Ok(ty) = CommonType::select_common_type(context, &[value, default]) else {
            reject(context, "CYCLE mark and default have incompatible types")?;
            return Ok((None, None));
        };
        let lookup = OperatorLookupService::new(context);
        if let Some(equality) = lookup.type_equality(&ty)
            && let Some(negator) = lookup
                .settings(&equality)
                .expect("resolved CYCLE equality operator has no binding or settings")
                .1
                .negator()
        {
            let comparison = context
                .operator_by_id(negator)
                .expect("CYCLE negator has no binding")
                .with_id(Some(negator));
            return Ok((Some(ty), Some(comparison)));
        }
        reject(
            context,
            &format!("CYCLE mark type {ty} has no equality operator with a negator"),
        )?;
        Ok((None, None))
    }

    fn not_null(&self) -> Option<bool> {
        match (&self.value, &self.default) {
            (None, None) => Some(true),
            (Some(value), Some(default)) => match (value.is_not_null(), default.is_not_null()) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            _ => None,
        }
    }
}

fn reject(context: &mut impl ParseContext, detail: &str) -> Result<bool, AnalysisError> {
    context.report_analysis_problem(AnalysisProblem::query(
        QueryProblem::invalid_recursive_cte(detail),
    ))?;
    Ok(false)
}

crate::sem::definition::definition_struct!(SearchCycleCte {
    plain: [],
    nested: [body, search, cycle],
    analysis: [columns, valid],
});
crate::sem::definition::definition_struct!(PathColumn {
    plain: [name, breadth_first],
    nested: [keys],
    analysis: [],
});
crate::sem::definition::definition_struct!(KeyBinding {
    plain: [name],
    nested: [],
    analysis: [position],
});
crate::sem::definition::definition_struct!(CycleColumns {
    plain: [mark],
    nested: [value, default, path],
    analysis: [mark_type, comparison],
});
