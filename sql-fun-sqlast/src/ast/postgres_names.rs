//! PostgreSQL name assignments with direct source-token anchors.

use crate::ast::client_type::token::decode_postgres_identifier;
use ::sql_fun_core::analysis_problem::StringSpan;

use ::pg_query::{
    NodeEnum, NodeRef,
    protobuf::{Alias, KeywordKind, Node, RangeVar, ScanToken, Token},
};

struct AssignedName {
    name: String,
    span: StringSpan,
}

fn anchored_names(root: &NodeEnum, sql: &str, tokens: &[ScanToken]) -> Vec<AssignedName> {
    let mut names = NameAnchors {
        sql,
        tokens,
        names: Vec::new(),
    };
    for (node, _, _, _) in root.nodes() {
        match node {
            NodeRef::SelectStmt(select) => {
                for target in &select.target_list {
                    if let Some(NodeEnum::ResTarget(target)) = &target.node
                        && !target.name.is_empty()
                        && let Some(token) = names.output_alias(target.location)
                    {
                        names.record(token.start, &target.name);
                    }
                }
            }
            NodeRef::CommonTableExpr(cte) => {
                if let Some(mut tokens) = names.record(cte.location, &cte.ctename) {
                    names.column_aliases(&mut tokens, &cte.aliascolnames);
                }
            }
            NodeRef::CreateStmt(table) => {
                if let Some(relation) = &table.relation {
                    names.relation_name(relation);
                }
                names.columns_and_constraints(&table.table_elts);
            }
            NodeRef::AlterTableStmt(table) => {
                for command in &table.cmds {
                    if let Some(NodeEnum::AlterTableCmd(command)) = &command.node {
                        names.columns_and_constraints(command.def.as_deref().into_iter());
                    }
                }
            }
            NodeRef::RangeVar(relation) => {
                if let Some(alias) = &relation.alias
                    && let Some(token) = names.relation_end(relation)
                    && let Some(alias_token) = names.alias_after(token)
                {
                    names.record_alias(alias_token, alias);
                }
            }
            NodeRef::RangeSubselect(source) => {
                if let Some(alias) = &source.alias
                    && let Some(NodeEnum::SelectStmt(select)) = source
                        .subquery
                        .as_ref()
                        .and_then(|query| query.node.as_ref())
                    && let Some(open) = names.subquery_open(select)
                    && let Some(close) = names.matching_close(open)
                    && let Some(token) = names.optional_as_after(close.end)
                {
                    names.record_alias(token, alias);
                }
            }
            NodeRef::RangeFunction(source) => {
                names.columns_and_constraints(&source.coldeflist);
                if let Some(alias) = &source.alias
                    && !source.is_rowsfrom
                    && let Some(NodeEnum::List(functions)) =
                        source.functions.first().and_then(|node| node.node.as_ref())
                    && let Some(NodeEnum::FuncCall(function)) =
                        functions.items.first().and_then(|node| node.node.as_ref())
                    && let Some(close) = names.function_end(function.location, &function.funcname)
                {
                    let location = if source.ordinality {
                        names
                            .next_token(close.end)
                            .filter(|token| token.token() == Token::With)
                            .and_then(|with| names.next_token(with.end))
                            .filter(|token| token.token() == Token::Ordinality)
                            .map(|token| token.end)
                    } else {
                        Some(close.end)
                    };
                    if let Some(token) =
                        location.and_then(|location| names.optional_as_after(location))
                    {
                        names.record_alias(token, alias);
                    }
                }
            }
            NodeRef::CreateSeqStmt(sequence) => {
                if let Some(relation) = &sequence.sequence {
                    names.relation_name(relation);
                }
            }
            NodeRef::ViewStmt(view) => {
                if let Some(relation) = &view.view
                    && let Some(token) = names.relation_end(relation)
                    && let Some(mut tail) = names.record(token.start, &relation.relname)
                {
                    names.column_aliases(&mut tail, &view.aliases);
                }
            }
            NodeRef::RenameStmt(rename) => {
                if let Some(token) = tokens.iter().rev().find(|token| token.token() == Token::To)
                    && let Some(next) = names.next_token(token.end)
                {
                    names.record(next.start, &rename.newname);
                }
            }
            _ => {}
        }
    }
    names.names
}

struct NameAnchors<'a> {
    sql: &'a str,
    tokens: &'a [ScanToken],
    names: Vec<AssignedName>,
}

impl<'a> NameAnchors<'a> {
    fn next_token(&self, location: i32) -> Option<&'a ScanToken> {
        let index = self.tokens.partition_point(|token| token.start < location);
        self.tokens[index..].iter().find(|token| !is_comment(token))
    }

    fn output_alias(&self, location: i32) -> Option<&'a ScanToken> {
        let start = self.tokens.partition_point(|token| token.start < location);
        let mut depth = 0_u32;
        let mut last = None;
        for token in &self.tokens[start..] {
            if is_comment(token) {
                continue;
            }
            if depth == 0 {
                match token.token() {
                    Token::As => return self.next_token(token.end),
                    Token::Ascii41
                    | Token::Ascii44
                    | Token::Ascii59
                    | Token::From
                    | Token::Into
                    | Token::Where
                    | Token::GroupP
                    | Token::Having
                    | Token::Window
                    | Token::Order
                    | Token::Limit
                    | Token::Offset
                    | Token::Fetch
                    | Token::For
                    | Token::Union
                    | Token::Except
                    | Token::Intersect => break,
                    _ => {}
                }
            }
            match token.token() {
                Token::Ascii40 | Token::Ascii91 => depth += 1,
                Token::Ascii41 | Token::Ascii93 => depth = depth.saturating_sub(1),
                _ => {}
            }
            last = Some(token);
        }
        last.filter(|token| token.start > location)
    }

    fn record_alias(&mut self, token: &ScanToken, alias: &Alias) {
        if let Some(mut tail) = self.record(token.start, &alias.aliasname) {
            self.column_aliases(&mut tail, &alias.colnames);
        }
    }

    fn optional_as_after(&self, location: i32) -> Option<&'a ScanToken> {
        let next = self.next_token(location)?;
        if next.token() == Token::As {
            self.next_token(next.end)
        } else {
            Some(next)
        }
    }

    fn matching_close(&self, open: &ScanToken) -> Option<&'a ScanToken> {
        if open.token() != Token::Ascii40 {
            return None;
        }
        let index = self
            .tokens
            .partition_point(|token| token.start < open.start);
        let mut nesting = 0;
        for token in &self.tokens[index..] {
            match token.token() {
                Token::Ascii40 => nesting += 1,
                Token::Ascii41 => {
                    nesting -= 1;
                    if nesting == 0 {
                        return Some(token);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn function_end(&self, location: i32, components: &[Node]) -> Option<&'a ScanToken> {
        let mut token = self.next_token(location)?;
        if token.start != location {
            return None;
        }
        for _ in 1..components.len() {
            token = self.qualified_component_after(token)?;
        }
        self.matching_close(self.after_identifier(token)?)
    }

    fn subquery_open(&self, select: &::pg_query::protobuf::SelectStmt) -> Option<&'a ScanToken> {
        let mut select = select;
        while let Some(left) = &select.larg {
            select = left;
        }
        let mut location = if let Some(with) = &select.with_clause {
            with.location
        } else {
            let NodeEnum::ResTarget(target) = select.target_list.first()?.node.as_ref()? else {
                return None;
            };
            target.location
        };
        if select.with_clause.is_none() {
            let start = self.tokens.partition_point(|token| token.start < location);
            let mut prefix = self.tokens[..start]
                .iter()
                .rev()
                .filter(|token| !is_comment(token));
            let mut token = prefix.next()?;
            if matches!(token.token(), Token::All | Token::Distinct) {
                token = prefix.next()?;
            }
            if token.token() != Token::Select {
                return None;
            }
            location = token.start;
        }
        let index = self.tokens.partition_point(|token| token.start < location);
        self.tokens[..index]
            .iter()
            .rev()
            .find(|token| !is_comment(token))
            .filter(|token| token.token() == Token::Ascii40)
    }

    fn relation_end(&self, relation: &RangeVar) -> Option<&'a ScanToken> {
        let mut token = self.next_token(relation.location)?;
        if token.start != relation.location {
            return None;
        }
        if !relation.catalogname.is_empty() {
            token = self.qualified_component_after(token)?;
        }
        if !relation.schemaname.is_empty() {
            token = self.qualified_component_after(token)?;
        }
        Some(token)
    }

    fn qualified_component_after(&self, component: &ScanToken) -> Option<&'a ScanToken> {
        let dot = self.after_identifier(component)?;
        if dot.token() != Token::Ascii46 {
            return None;
        }
        self.next_token(dot.end)
    }

    fn after_identifier(&self, token: &ScanToken) -> Option<&'a ScanToken> {
        let index = self
            .tokens
            .partition_point(|candidate| candidate.start <= token.start);
        let mut following = self.tokens[index..].iter().peekable();
        decode_postgres_identifier(self.sql, token, &mut following).ok()?;
        following.find(|candidate| !is_comment(candidate))
    }

    fn relation_name(&mut self, relation: &RangeVar) {
        if let Some(token) = self.relation_end(relation) {
            self.record(token.start, &relation.relname);
        }
    }

    fn alias_after(&self, token: &ScanToken) -> Option<&'a ScanToken> {
        let mut next = self.after_identifier(token)?;
        if next.token() == Token::Ascii42 {
            next = self.next_token(next.end)?;
        }
        if next.token() == Token::As {
            next = self.next_token(next.end)?;
        }
        Some(next)
    }

    fn column_aliases(
        &mut self,
        tokens: &mut std::iter::Peekable<std::slice::Iter<'a, ScanToken>>,
        columns: &[Node],
    ) {
        if columns.is_empty() {
            return;
        }
        let Some(open) = tokens.find(|token| !is_comment(token)) else {
            return;
        };
        if open.token() != Token::Ascii40 {
            return;
        }
        for column in columns {
            let Some(NodeEnum::String(name)) = &column.node else {
                return;
            };
            let Some(token) = tokens.find(|token| !is_comment(token)) else {
                return;
            };
            let Some(tail) = self.record(token.start, &name.sval) else {
                return;
            };
            *tokens = tail;
            if !tokens
                .find(|token| !is_comment(token))
                .is_some_and(|token| token.token() == Token::Ascii44)
            {
                return;
            }
        }
    }

    fn columns_and_constraints<'definition>(
        &mut self,
        definitions: impl IntoIterator<Item = &'definition Node>,
    ) {
        for definition in definitions {
            match &definition.node {
                Some(NodeEnum::ColumnDef(column)) => {
                    self.record(column.location, &column.colname);
                    self.columns_and_constraints(&column.constraints);
                }
                Some(NodeEnum::Constraint(constraint)) if !constraint.conname.is_empty() => {
                    let position = self
                        .tokens
                        .partition_point(|token| token.start < constraint.location);
                    let mut tokens = self.tokens[position..].iter().filter(|token| {
                        !matches!(token.token(), Token::CComment | Token::SqlComment)
                    });
                    if let Some(keyword) = tokens.next()
                        && keyword.token() == Token::Constraint
                        && let Some(name) = tokens.next()
                    {
                        self.record(name.start, &constraint.conname);
                    }
                }
                _ => {}
            }
        }
    }

    fn record(
        &mut self,
        location: i32,
        parsed: &str,
    ) -> Option<std::iter::Peekable<std::slice::Iter<'a, ScanToken>>> {
        let index = self.tokens.partition_point(|token| token.start < location);
        let token = self.tokens.get(index)?;
        if token.start != location
            || !(matches!(token.token(), Token::Ident | Token::Uident)
                || token.keyword_kind() != KeywordKind::NoKeyword)
            || parsed.is_empty()
        {
            return None;
        }
        let mut following = self.tokens[index + 1..].iter().peekable();
        let name = decode_postgres_identifier(self.sql, token, &mut following).ok()?;
        if !name.starts_with(parsed) {
            return None;
        }
        let start = token.start as usize;
        self.names.push(AssignedName {
            name,
            span: StringSpan::new(start, token.end as usize - start),
        });
        Some(following)
    }
}

fn is_comment(token: &ScanToken) -> bool {
    matches!(token.token(), Token::CComment | Token::SqlComment)
}

/// Report PostgreSQL name assignments exceeding the configured byte limit.
///
/// The source must be an individual original statement. Returned diagnostic
/// spans are byte offsets relative to that statement.
#[must_use]
pub fn lint_postgres_identifier_assignments(
    sql: &str,
    limit: u64,
) -> Vec<::sql_fun_core::analysis_problem::AnalysisProblem> {
    use ::sql_fun_core::analysis_problem::{AnalysisProblem, LintProblem};
    let Ok(parsed) = ::pg_query::parse(sql, ::pg_query::ParserOptions::default()) else {
        return Vec::new();
    };
    let Ok(scanned) = ::pg_query::scan(sql) else {
        return Vec::new();
    };
    let [statement] = parsed.protobuf.stmts.as_slice() else {
        return Vec::new();
    };
    let Some(root) = statement
        .stmt
        .as_deref()
        .and_then(|stmt| stmt.node.as_ref())
    else {
        return Vec::new();
    };
    anchored_names(root, sql, &scanned.tokens)
        .into_iter()
        .filter(|assignment| assignment.name.len() as u64 > limit)
        .map(|assignment| {
            AnalysisProblem::lint(
                &LintProblem::long_identifier(&assignment.name, limit)
                    .with_span(Some(assignment.span)),
            )
        })
        .collect()
}

#[cfg(test)]
mod test_lint_postgres_identifier_assignments {
    use crate::lint_postgres_identifier_assignments;
    use ::sql_fun_core::analysis_problem::DiagnosticMessage;

    #[rstest::rstest]
    #[case("CREATE TABLE public.long_table (long_column int)", &["long_table", "long_column"])]
    #[case("ALTER TABLE long_table RENAME TO newer_table", &["newer_table"])]
    #[case("SELECT long_reference AS longer_alias FROM long_table", &["longer_alias"])]
    #[case("SELECT 1 longer_alias FROM long_table AS other_alias", &["longer_alias", "other_alias"])]
    #[case("SELECT 1 FROM (SELECT 2) AS longer_alias(longer_column)", &["longer_alias", "longer_column"])]
    #[case("SELECT 1 FROM generate_series(1, 3) AS longer_alias(longer_column)", &["longer_alias", "longer_column"])]
    #[case("WITH long_cte(long_column) AS (SELECT 1) SELECT long_column FROM long_cte", &["long_cte", "long_column"])]
    fn finds_assigned_names(#[case] sql: &str, #[case] expected: &[&str]) {
        let mut spans: Vec<_> = lint_postgres_identifier_assignments(sql, 5)
            .into_iter()
            .map(|problem| problem.statement_relative_span().unwrap())
            .collect();
        spans.sort_by_key(|span| span.offset());
        let names: Vec<_> = spans
            .into_iter()
            .map(|span| &sql[span.offset()..span.offset() + span.len()])
            .collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn measures_the_complete_decoded_spelling() {
        let name = "é".repeat(35);
        let sql = format!(r#"SELECT 1 AS "{name}""#);
        let problems = lint_postgres_identifier_assignments(&sql, 69);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].diagnostic_message().contains("70 bytes"));
        assert!(lint_postgres_identifier_assignments(&sql, 70).is_empty());
    }
}
