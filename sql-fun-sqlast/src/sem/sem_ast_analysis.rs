//! Analysis owned by the semantic definitions in this module.

use crate::{
    AstAndContextPair, CacheContext,
    ast::{Statement as AstStatement, StatementNode as AstStatementNode},
    context::ParseContext,
    sem::{
        AlterFunction, AlterOperator, AlterOperatorFamily, AlterOwner, AlterProcedure,
        AlterSequence, AlterTextSearchConfiguration, AnalysisError, AnalysisProblem, Comment,
        CreateAccessMethod, CreateCollation, CreateCompositeType, CreateConversion, CreateDomain,
        CreateEnum, CreateEventTrigger, CreateExtension, CreateForeignDataWrapper,
        CreateForeignServer, CreateForeignTable, CreateFunction, CreateIndex, CreateLanguage,
        CreateOperator, CreateOperatorClass, CreateOperatorFamily, CreateRule, CreateSchema,
        CreateSequence, CreateTable, CreateTableAs, CreateTextSearchConfiguration,
        CreateTextSearchDictionary, CreateTextSearchParser, CreateTextSearchTemplate,
        CreateTransform, CreateTrigger, CreateView, DeleteStatement, DropCast, DropCollation,
        DropConversion, DropExtension, DropForeignDataWrapper, DropFunction, DropIndex,
        DropOperator, DropOperatorClass, DropOperatorFamily, DropProcedure, DropRule, DropSchema,
        DropSequence, DropTable, DropTrigger, DropType, DropView, EngineFeatureValidation,
        EventTriggerChange, ExtensionMembershipChange, InsertStatement, MergeStatement,
        ObjectPrivilegeChange, ParameterConstraints, ProcedureCall, RelationAlteration,
        RenameSchema, RoleMembershipDeclaration, SelectStatement, SemAst, SqliteMaintenance,
        TablespaceChange, UpdateStatement, UserMappingChange, VariableSet, cast::CreateCast,
    },
    stack::with_stack,
};

impl SemAst {
    pub(crate) fn from_ast_node(
        ast: &AstStatementNode,
        context: &mut impl ParseContext,
        cache: &mut CacheContext,
    ) -> Result<Self, AnalysisError> {
        if !EngineFeatureValidation::statement(ast, context)? {
            return Ok(Self::unresolved_statement());
        }
        match ast {
            AstStatementNode::ObjectPrivileges(ast) => {
                ObjectPrivilegeChange::analyze(ast, context).map(Self::ObjectPrivileges)
            }
            AstStatementNode::RoleMembership(ast) => {
                RoleMembershipDeclaration::analyze(ast, context).map(Self::RoleMembership)
            }
            AstStatementNode::ExtensionMembership(ast) => Ok(Self::ExtensionMembership(Box::new(
                ExtensionMembershipChange::analyze(ast, context)?,
            ))),
            AstStatementNode::AlterProcedure(ast) => {
                AlterProcedure::analyze(ast, context).map(Self::alter_procedure)
            }
            AstStatementNode::AlterFunction(ast) => {
                AlterFunction::analyze(ast, context).map(Self::AlterFunction)
            }
            AstStatementNode::DropProcedure(ast) => {
                DropProcedure::analyze(ast, context).map(Self::drop_procedure)
            }
            AstStatementNode::DropFunction(ast) => {
                DropFunction::analyze(ast, context).map(Self::DropFunction)
            }
            AstStatementNode::DropType(ast) => DropType::analyze(ast, context).map(Self::DropType),
            AstStatementNode::DropCast(ast) => {
                DropCast::analyze(ast, context).map(|statement| Self::DropCast(Box::new(statement)))
            }
            AstStatementNode::DropForeignDataWrapper(ast) => {
                DropForeignDataWrapper::analyze(ast, context).map(Self::drop_foreign_data_wrapper)
            }
            AstStatementNode::DropExtension(ast) => {
                DropExtension::analyze(ast, context).map(Self::drop_extension)
            }
            AstStatementNode::DropIndex(ast) => {
                DropIndex::analyze(ast, context).map(Self::drop_index)
            }
            AstStatementNode::RenameSchema(ast) => {
                RenameSchema::analyze(ast, context).map(Self::RenameSchema)
            }
            AstStatementNode::DropSchema(ast) => {
                DropSchema::analyze(ast, context).map(Self::drop_schema)
            }
            AstStatementNode::DropSequence(ast) => {
                DropSequence::analyze(ast, context).map(Self::DropSequence)
            }
            AstStatementNode::DropView(ast) => DropView::analyze(ast, context).map(Self::DropView),
            AstStatementNode::DropMaterializedView(ast) => {
                DropView::analyze_materialized(ast, context).map(Self::DropMaterializedView)
            }
            AstStatementNode::CreateAggregate(aggregate) => Ok(Self::create_function(
                &CreateFunction::from_aggregate(aggregate, context)?,
            )),
            AstStatementNode::DropOperator(ast) => DropOperator::analyze(ast, context)
                .map(|statement| Self::DropOperator(Box::new(statement))),
            AstStatementNode::DropConversion(ast) => {
                DropConversion::analyze(ast, context).map(Self::DropConversion)
            }
            AstStatementNode::CreateConversion(ast) => CreateConversion::analyze(ast, context)
                .map(|statement| Self::CreateConversion(Box::new(statement))),
            AstStatementNode::CreateTextSearchTemplate(ast) => {
                CreateTextSearchTemplate::analyze(ast, context)
                    .map(|statement| Self::CreateTextSearchTemplate(Box::new(statement)))
            }
            AstStatementNode::CreateTextSearchParser(ast) => {
                CreateTextSearchParser::analyze(ast, context)
                    .map(|statement| Self::CreateTextSearchParser(Box::new(statement)))
            }
            AstStatementNode::CreateCollation(ast, if_not_exists) => {
                CreateCollation::analyze(ast, *if_not_exists, context)
                    .map(|statement| Self::CreateCollation(Box::new(statement)))
            }
            AstStatementNode::DropCollation(ast) => DropCollation::analyze(ast, context)
                .map(|statement| Self::DropCollation(Box::new(statement))),
            AstStatementNode::DropOperatorClass(ast) => {
                DropOperatorClass::analyze(ast, context).map(Self::drop_operator_class)
            }
            AstStatementNode::DropOperatorFamily(ast) => {
                DropOperatorFamily::analyze(ast, context).map(Self::drop_operator_family)
            }
            AstStatementNode::AlterTextSearchConfiguration(ast) => {
                AlterTextSearchConfiguration::analyze(ast, context)
                    .map(|statement| Self::AlterTextSearchConfiguration(Box::new(statement)))
            }
            AstStatementNode::CreateTextSearchConfiguration(ast) => {
                CreateTextSearchConfiguration::analyze(ast, context)
                    .map(|statement| Self::CreateTextSearchConfiguration(Box::new(statement)))
            }
            AstStatementNode::CreateTextSearchDictionary(ast) => {
                CreateTextSearchDictionary::analyze(ast, context)
                    .map(|statement| Self::CreateTextSearchDictionary(Box::new(statement)))
            }
            AstStatementNode::AlterOperator(ast) => Ok(Self::AlterOperator(Box::new(
                AlterOperator::analyze(ast, context)?,
            ))),
            AstStatementNode::CreateOperator(ast) => Ok(Self::CreateOperator(Box::new(
                CreateOperator::analyze(ast, context)?,
            ))),
            AstStatementNode::Tablespace(ast) => {
                TablespaceChange::analyze(ast, context).map(Self::tablespace)
            }
            AstStatementNode::CreateAccessMethod(ast) => CreateAccessMethod::analyze(ast, context)
                .map(|statement| Self::CreateAccessMethod(Box::new(statement))),
            AstStatementNode::CreateOperatorFamily(ast) => {
                CreateOperatorFamily::analyze(ast, context)
                    .map(|statement| Self::CreateOperatorFamily(Box::new(statement)))
            }
            AstStatementNode::AlterOperatorFamily(ast) => {
                AlterOperatorFamily::analyze(ast, context)
                    .map(|statement| Self::AlterOperatorFamily(Box::new(statement)))
            }
            AstStatementNode::CreateOperatorClass(ast) => {
                CreateOperatorClass::analyze(ast, context)
                    .map(|statement| Self::CreateOperatorClass(Box::new(statement)))
            }
            AstStatementNode::CreateLanguage(ast) => CreateLanguage::analyze(ast, context)
                .map(|language| Self::CreateLanguage(Box::new(language))),
            AstStatementNode::CreateTransform(ast) => CreateTransform::analyze(ast, context)
                .map(|statement| Self::CreateTransform(Box::new(statement))),
            AstStatementNode::CreateCast(ast) => Ok(CreateCast::analyze(ast, context)?
                .map_or_else(Self::unresolved_statement, |cast| {
                    Self::CreateCast(Box::new(cast))
                })),
            AstStatementNode::CreateType(ast) => ast.analyze(context),
            AstStatementNode::AlterTypeSettings(ast) => ast.analyze(context),
            AstStatementNode::AlterEnum(ast) => Ok(Self::AlterEnum(ast.analyze(context)?)),
            AstStatementNode::Call(ast) => Ok(Self::Call(Box::new(ProcedureCall::analyze(
                ast, context, cache,
            )?))),
            AstStatementNode::Do(ast) => {
                let span = ast.keyword_span().map(|span| {
                    ::sql_fun_core::analysis_problem::StringSpan::new(span.offset(), span.len())
                });
                context.report_analysis_problem(AnalysisProblem::OpaqueDoBody(span))?;
                Ok(Self::Do)
            }
            AstStatementNode::Notify(_) => {
                todo!("standalone NOTIFY semantic analysis (#1098)")
            }
            AstStatementNode::DefaultPrivileges(_) => {
                todo!("ALTER DEFAULT PRIVILEGES interpretation (#955)")
            }
            AstStatementNode::UserMapping(ast) => Ok(Self::user_mapping(
                UserMappingChange::analyze(ast, context)?,
            )),
            AstStatementNode::ForeignServer(ast) => Ok(Self::create_foreign_server(
                CreateForeignServer::analyze(ast, context)?,
            )),
            AstStatementNode::AlterEventTrigger(ast) | AstStatementNode::DropEventTrigger(ast) => {
                Ok(Self::event_trigger_change(EventTriggerChange::analyze(
                    ast, context,
                )?))
            }
            AstStatementNode::CreateEventTrigger(ast) => Ok(Self::CreateEventTrigger(Box::new(
                CreateEventTrigger::analyze(ast, context)?,
            ))),
            AstStatementNode::ForeignDataWrapper(ast) => Ok(Self::CreateForeignDataWrapper(
                Box::new(CreateForeignDataWrapper::analyze(ast, context)?),
            )),
            AstStatementNode::ForeignTable(ast) => Ok(Self::CreateForeignTable(Box::new(
                CreateForeignTable::analyze(ast, context)?,
            ))),
            AstStatementNode::Query(query) => Ok(Self::select(&SelectStatement::from_ast(
                query, context, cache,
            )?)),
            AstStatementNode::Insert(insert) => Ok(Self::from_insert_resolution(
                InsertStatement::from_ast(insert, context, cache)?.as_ref(),
            )),
            AstStatementNode::Update(update) => Ok(Self::from_update_resolution(
                UpdateStatement::from_ast(update, context, cache)?.as_ref(),
            )),
            AstStatementNode::Delete(delete) => Ok(Self::delete(&DeleteStatement::from_ast(
                delete, context, cache,
            )?)),
            AstStatementNode::Merge(merge) => Ok(Self::merge(&MergeStatement::from_ast(
                merge, context, cache,
            )?)),
            AstStatementNode::CreateRule(rule) => Ok(Self::from_create_rule_resolution(
                CreateRule::from_ast(rule, context)?.as_ref(),
            )),
            AstStatementNode::Reindex(target) => {
                SqliteMaintenance::analyze_reindex(target.as_ref(), context)
            }
            AstStatementNode::OptimizeIndex(target) => {
                SqliteMaintenance::analyze_optimize_index(target.as_ref(), context)
            }
            AstStatementNode::Analyze(target) => {
                SqliteMaintenance::analyze_statistics(target.as_ref(), context)
            }
            AstStatementNode::Vacuum(statement) => {
                SqliteMaintenance::vacuum(statement, context, cache)
            }
            AstStatementNode::DropTrigger(trigger) => Ok(Self::from_drop_trigger_resolution(
                DropTrigger::from_ast(trigger, context)?.as_ref(),
            )),
            AstStatementNode::CreateTrigger(trigger) => Ok(Self::from_create_trigger_resolution(
                CreateTrigger::from_ast(trigger, context)?.as_ref(),
            )),
            AstStatementNode::DropRule(rule) => Ok(Self::from_drop_rule_resolution(
                DropRule::from_ast(rule, context)?.as_ref(),
            )),
            AstStatementNode::View(_) => {
                AnalysisError::raise_unexpected_input("view requires catalog application")
            }
            AstStatementNode::Extension(_) => {
                AnalysisError::raise_unexpected_input("extension requires catalog application")
            }
            AstStatementNode::VariableSet(_) => {
                AnalysisError::raise_unexpected_input("variable set requires catalog application")
            }
            AstStatementNode::EnumType(_) => {
                AnalysisError::raise_unexpected_input("enum type requires catalog application")
            }
            AstStatementNode::Sequence(_) => {
                AnalysisError::raise_unexpected_input("sequence requires catalog application")
            }
            AstStatementNode::DropTable(_) => {
                AnalysisError::raise_unexpected_input("drop table requires catalog application")
            }
            AstStatementNode::AlterSequence(_) => {
                AnalysisError::raise_unexpected_input("alter sequence requires catalog application")
            }
            AstStatementNode::Comment(_) => {
                AnalysisError::raise_unexpected_input("comment requires catalog application")
            }
            AstStatementNode::AlterOwner(alteration) => Ok(Self::alter_owner(
                &AlterOwner::from_ast(alteration, context)?,
            )),
            AstStatementNode::CompositeType(composite_type) => Ok(Self::create_composite_type(
                &CreateCompositeType::from_ast(composite_type, context)?,
            )),
            AstStatementNode::AlterRelation(_) => {
                AnalysisError::raise_unexpected_input("statement requires catalog application")
            }
            AstStatementNode::Function(function) => Ok(Self::create_function(
                &CreateFunction::from_ast(function, context)?,
            )),
            AstStatementNode::Index(index) => {
                Ok(Self::create_index(&CreateIndex::from_ast(index, context)?))
            }
            AstStatementNode::TableAs(_) => {
                AnalysisError::raise_unexpected_input("table as requires catalog application")
            }
            AstStatementNode::Table(_) => {
                AnalysisError::raise_unexpected_input("table requires source metadata")
            }
            AstStatementNode::Schema(_) => {
                AnalysisError::raise_unexpected_input("schema requires catalog application")
            }
            AstStatementNode::Domain(domain) => Ok(Self::create_domain(&CreateDomain::from_ast(
                domain, context,
            )?)),
        }
    }
    pub(crate) fn apply_ast_node<TContext: ParseContext>(
        ast: &AstStatementNode,
        context: TContext,
        cache: &mut CacheContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        with_stack(|| Self::apply_ast_node_body(ast, context, cache))
    }

    #[inline(never)]
    fn apply_ast_node_body<TContext: ParseContext>(
        ast: &AstStatementNode,
        mut context: TContext,
        cache: &mut CacheContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        context.set_parameter_constraints(&ParameterConstraints::default());
        if !EngineFeatureValidation::statement(ast, &mut context)? {
            return Ok(AstAndContextPair::new(
                Self::unresolved_statement(),
                context,
            ));
        }
        match ast {
            AstStatementNode::CreateType(ast) => ast.analyze_and_apply(context),
            AstStatementNode::AlterTypeSettings(ast) => ast.analyze_and_apply(context),
            AstStatementNode::AlterEnum(ast) => ast.analyze_and_apply(context),
            AstStatementNode::ExtensionMembership(_) => {
                let statement = Self::from_ast_node(ast, &mut context, cache)?;
                if let Self::ExtensionMembership(change) = &statement
                    && change.applicable()
                {
                    context.apply_extension_membership(change);
                }
                Ok(AstAndContextPair::new(statement, context))
            }
            AstStatementNode::RoleMembership(ast) => {
                let declaration = RoleMembershipDeclaration::analyze(ast, &mut context)?;
                let context = if declaration.is_applicable() {
                    context.apply_role_membership(&declaration)?
                } else {
                    context
                };
                Ok(AstAndContextPair::new(
                    Self::RoleMembership(declaration),
                    context,
                ))
            }
            AstStatementNode::ObjectPrivileges(ast) => {
                let change = ObjectPrivilegeChange::analyze(ast, &mut context)?;
                let context = if change.is_applicable() {
                    context.apply_object_privileges(&change)?
                } else {
                    context
                };
                Ok(AstAndContextPair::new(
                    Self::ObjectPrivileges(change),
                    context,
                ))
            }
            AstStatementNode::ForeignTable(ast) => {
                let statement = CreateForeignTable::analyze(ast, &mut context)?;
                if let Some(definition) = statement.definition() {
                    context.register_foreign_table(definition)?;
                }
                Ok(AstAndContextPair::new(
                    Self::CreateForeignTable(Box::new(statement)),
                    context,
                ))
            }
            AstStatementNode::UserMapping(ast) => {
                UserMappingChange::analyze_and_apply(ast, context)
            }
            AstStatementNode::ForeignServer(ast) => {
                CreateForeignServer::analyze_and_apply(ast, context)
            }
            AstStatementNode::AlterEventTrigger(ast) | AstStatementNode::DropEventTrigger(ast) => {
                EventTriggerChange::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateEventTrigger(ast) => {
                CreateEventTrigger::analyze_and_apply(ast, context)
            }
            AstStatementNode::ForeignDataWrapper(ast) => {
                CreateForeignDataWrapper::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTrigger(trigger) => CreateTrigger::apply_ast(trigger, context),
            AstStatementNode::DropTrigger(trigger) => DropTrigger::apply_ast(trigger, context),
            AstStatementNode::CreateRule(rule) => CreateRule::apply_ast(rule, context),
            AstStatementNode::DropRule(rule) => DropRule::apply_ast(rule, context),
            AstStatementNode::View(view) => CreateView::from_ast_and_apply(view, context, cache),
            AstStatementNode::Extension(extension) => {
                CreateExtension::from_ast_and_apply(extension, context)
            }
            AstStatementNode::VariableSet(variable_set) => {
                VariableSet::from_ast_and_apply(variable_set, context)
            }
            AstStatementNode::EnumType(enum_type) => {
                CreateEnum::from_ast_and_apply(enum_type, context)
            }
            AstStatementNode::Sequence(sequence) => {
                CreateSequence::from_ast_and_apply(sequence, context)
            }
            AstStatementNode::AlterProcedure(ast) => {
                AlterProcedure::analyze_and_apply(ast, context)
            }
            AstStatementNode::AlterFunction(ast) => {
                let statement = AlterFunction::analyze(ast, &mut context)?;
                let context = context.apply_alter_function(&statement)?;
                Ok(AstAndContextPair::new(
                    Self::AlterFunction(statement),
                    context,
                ))
            }
            AstStatementNode::DropOperator(ast) => DropOperator::analyze_and_apply(ast, context),
            AstStatementNode::DropProcedure(ast) => DropProcedure::analyze_and_apply(ast, context),
            AstStatementNode::DropFunction(ast) => {
                let statement = DropFunction::analyze(ast, &mut context)?;
                let context = context.apply_drop_function(&statement)?;
                Ok(AstAndContextPair::new(
                    Self::DropFunction(statement),
                    context,
                ))
            }
            AstStatementNode::DropSequence(ast) => DropSequence::analyze_and_apply(ast, context),
            AstStatementNode::DropForeignDataWrapper(ast) => {
                DropForeignDataWrapper::analyze_and_apply(ast, context)
            }
            AstStatementNode::DropExtension(ast) => DropExtension::analyze_and_apply(ast, context),
            AstStatementNode::DropIndex(ast) => DropIndex::analyze_and_apply(ast, context),
            AstStatementNode::RenameSchema(ast) => RenameSchema::analyze_and_apply(ast, context),
            AstStatementNode::DropSchema(ast) => DropSchema::analyze_and_apply(ast, context),
            AstStatementNode::DropType(ast) => DropType::analyze_and_apply(ast, context),
            AstStatementNode::DropCast(ast) => DropCast::analyze_and_apply(ast, context),
            AstStatementNode::DropView(ast) => {
                let statement = DropView::analyze(ast, &mut context)?;
                let context = context.apply_drop_view(&statement)?;
                Ok(AstAndContextPair::new(Self::DropView(statement), context))
            }
            AstStatementNode::DropMaterializedView(ast) => {
                let statement = DropView::analyze_materialized(ast, &mut context)?;
                let context = context.apply_drop_view(&statement)?;
                Ok(AstAndContextPair::new(
                    Self::DropMaterializedView(statement),
                    context,
                ))
            }
            AstStatementNode::DropTable(drop_table) => {
                DropTable::from_ast_and_apply(drop_table, context)
            }
            AstStatementNode::AlterSequence(alter_sequence) => {
                AlterSequence::from_ast_and_apply(alter_sequence, context)
            }
            AstStatementNode::Comment(comment) => Comment::from_ast_and_apply(comment, context),
            AstStatementNode::AlterOwner(alteration) => {
                AlterOwner::from_ast_and_apply(alteration, context)
            }
            AstStatementNode::CompositeType(composite_type) => {
                CreateCompositeType::from_ast_and_apply(composite_type, context)
            }
            AstStatementNode::AlterRelation(statement) => {
                RelationAlteration::from_ast_and_apply(statement, context)
            }
            AstStatementNode::Domain(domain) => CreateDomain::from_ast_and_apply(domain, context),
            AstStatementNode::DropConversion(ast) => {
                DropConversion::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateConversion(ast) => {
                CreateConversion::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTextSearchTemplate(ast) => {
                CreateTextSearchTemplate::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTextSearchParser(ast) => {
                CreateTextSearchParser::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateCollation(ast, if_not_exists) => {
                CreateCollation::analyze_and_apply(ast, *if_not_exists, context)
            }
            AstStatementNode::DropCollation(ast) => DropCollation::analyze_and_apply(ast, context),
            AstStatementNode::DropOperatorClass(ast) => {
                DropOperatorClass::analyze_and_apply(ast, context)
            }
            AstStatementNode::DropOperatorFamily(ast) => {
                DropOperatorFamily::analyze_and_apply(ast, context)
            }
            AstStatementNode::AlterTextSearchConfiguration(ast) => {
                AlterTextSearchConfiguration::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTextSearchConfiguration(ast) => {
                CreateTextSearchConfiguration::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTextSearchDictionary(ast) => {
                CreateTextSearchDictionary::analyze_and_apply(ast, context)
            }
            AstStatementNode::Tablespace(ast) => TablespaceChange::analyze_and_apply(ast, context),
            AstStatementNode::CreateAccessMethod(ast) => {
                CreateAccessMethod::analyze_and_apply(ast, context)
            }
            AstStatementNode::AlterOperatorFamily(ast) => {
                AlterOperatorFamily::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateOperatorFamily(ast) => {
                let statement = CreateOperatorFamily::analyze(ast, &mut context)?;
                let context = statement.apply(context);
                Ok(AstAndContextPair::new(
                    Self::CreateOperatorFamily(Box::new(statement)),
                    context,
                ))
            }
            AstStatementNode::CreateOperatorClass(ast) => {
                let statement = CreateOperatorClass::analyze(ast, &mut context)?;
                let context = statement.apply(context);
                Ok(AstAndContextPair::new(
                    Self::CreateOperatorClass(Box::new(statement)),
                    context,
                ))
            }
            AstStatementNode::AlterOperator(ast) => {
                let statement = AlterOperator::analyze(ast, &mut context)?;
                let context = context.apply_alter_operator(&statement)?;
                Ok(AstAndContextPair::new(
                    Self::AlterOperator(Box::new(statement)),
                    context,
                ))
            }
            AstStatementNode::CreateLanguage(ast) => {
                CreateLanguage::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateTransform(ast) => {
                CreateTransform::analyze_and_apply(ast, context)
            }
            AstStatementNode::CreateCast(ast) => {
                let Some(cast) = CreateCast::analyze(ast, &mut context)? else {
                    return Ok(AstAndContextPair::new(
                        Self::unresolved_statement(),
                        context,
                    ));
                };
                let context = context.apply_create_cast(&cast)?;
                Ok(AstAndContextPair::new(
                    Self::CreateCast(Box::new(cast)),
                    context,
                ))
            }
            AstStatementNode::CreateOperator(ast) => {
                let statement = CreateOperator::analyze(ast, &mut context)?;
                let context = context.apply_create_operator(&statement)?;
                Ok(AstAndContextPair::new(
                    Self::CreateOperator(Box::new(statement)),
                    context,
                ))
            }
            AstStatementNode::CreateAggregate(aggregate) => {
                let statement = CreateFunction::from_aggregate(aggregate, &mut context)?;
                let context = context.apply_create_function(&statement, false)?;
                Ok(AstAndContextPair::new(
                    Self::create_function(&statement),
                    context,
                ))
            }
            AstStatementNode::Function(function) => {
                CreateFunction::from_ast_and_apply(function, context)
            }
            AstStatementNode::Schema(schema) => {
                CreateSchema::from_ast_and_apply(schema, context, cache)
            }
            AstStatementNode::Index(index) => CreateIndex::from_ast_and_apply(index, context),
            AstStatementNode::TableAs(table_as) => {
                CreateTableAs::from_ast_and_apply(table_as, context, cache)
            }
            AstStatementNode::Table(table) => CreateTable::from_ast_and_apply(table, context),
            _ => Ok(AstAndContextPair::new(
                Self::from_ast_node(ast, &mut context, cache)?,
                context,
            )),
        }
    }
}

impl SemAst {
    /// Analyze this common statement directly using the supplied context.
    ///
    /// No SQL reparsing or catalog-file discovery occurs. This uses the same
    /// resolver and diagnostic reporting as the normal semantic-analysis path.
    ///
    /// The caller retains and reuses `cache_context` across analyses against
    /// the same immutable schema base. It memoizes calculation facts without
    /// changing analysis results. The caller owns this association; the cache
    /// performs no environment validation.
    ///
    /// # Panics
    ///
    /// CREATE TRIGGER analysis is not implemented yet (#602 / #555).
    /// ALTER DEFAULT PRIVILEGES interpretation remains
    /// unimplemented (#955), after syntax-version checks succeed.
    /// CREATE ACCESS METHOD analysis is unimplemented (#1223).
    /// CREATE TEXT SEARCH TEMPLATE analysis and application are unimplemented (#1236).
    /// ALTER OPERATOR SET analysis is unimplemented (#1232).
    /// CREATE OPERATOR CLASS analysis is unimplemented (#1220).
    /// SQLite maintenance analysis can reach unfinished attached database
    /// and index catalog lookups (#550 and #552).
    ///
    /// # Errors
    ///
    /// Returns a dialect mismatch, resolver, or diagnostic reporting error.
    /// The statement dialect must match the supplied context metadata.
    pub fn from_ast<TContext: ParseContext>(
        statement: &AstStatement,
        context: TContext,
        cache_context: &mut CacheContext,
    ) -> Result<AstAndContextPair<TContext>, AnalysisError> {
        AnalysisError::check_dialect(statement.dialect(), context.dialect())?;
        Self::apply_ast_node(statement.node(), context, cache_context)
    }
}

#[cfg(test)]
mod tests {

    use crate::{
        CacheContext,
        ast::Dialect,
        context::{BaseContext, FrozenBaseContext, MutSourcePathWithSpan, SchemaFileContext},
        parse_statements,
        sem::SourcePathWithSpan,
        test_helpers::{context_args, source_span},
    };
    use ::sql_fun_core::SqlFunArgs;
    use ::testresult::TestResult;
    use std::path::Path;

    #[rstest::rstest]
    // Commit ff1dd9dc363baf02952f1ca843be03ac6873b396 removed the timed-out CREATE TABLE case.
    #[case(r#"create type user_kind as enum('member', 'guest')"#)]
    #[case(r#"CREATE TYPE compfoo AS (f1 int, f2 text)"#)]
    // Timed-out CREATE EXTENSION case was removed in 7478fcdb18d7be808cc336fd2cbbcf420c087f23.
    #[case(
        r#"CREATE FUNCTION hstore_subscript_handler(internal)
RETURNS internal
AS 'MODULE_PATHNAME', 'hstore_subscript_handler'
LANGUAGE C STRICT IMMUTABLE PARALLEL SAFE;"#
    )]
    #[case("SET statement_timeout = 0;")]
    // Timed-out CREATE DOMAIN case removed in 9da2dd3fcbd67a4cdcb8abf33b552c0c0eceacbe.
    #[case("ALTER TYPE public.user_kind OWNER TO application_owner;")]
    #[case("CREATE VIEW users_view AS SELECT 1 AS id;")]
    #[case("CREATE SCHEMA app CREATE TABLE app.users (id integer);")]
    fn test_schema_file_context_accepts_top_level_statements(
        #[case] sql: &str,
        context_args: SqlFunArgs,
        source_span: SourcePathWithSpan,
    ) -> TestResult {
        use crate::sem::SemAst;

        let parsed = parse_statements(sql, Dialect::postgres())
            .next()
            .expect("statement")?;

        eprintln!("{parsed:?}");

        let collection = context_args.load_metadata()?;
        let selected = collection.get("default").expect("selected test metadata");
        let base_context = BaseContext::new(&context_args, selected)?;
        let path = Path::new("test.sql");
        let mut file_context = {
            let analysis_base = &FrozenBaseContext::from(base_context);
            SchemaFileContext::new(path, analysis_base, &context_args, selected)
        };
        file_context.set_source_path_with_span(&source_span);
        let (_ast, _context) =
            SemAst::from_ast(&parsed, file_context, &mut CacheContext::new())?.into_parts();

        Ok(())
    }
}

impl SemAst {
    fn from_insert_resolution(value: Option<&InsertStatement>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::insert)
    }
    fn from_update_resolution(value: Option<&UpdateStatement>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::update)
    }
    fn from_create_rule_resolution(value: Option<&CreateRule>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::create_rule)
    }
    fn from_drop_trigger_resolution(value: Option<&DropTrigger>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::drop_trigger)
    }
    fn from_create_trigger_resolution(value: Option<&CreateTrigger>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::create_trigger)
    }
    fn from_drop_rule_resolution(value: Option<&DropRule>) -> Self {
        value.map_or_else(Self::unresolved_statement, Self::drop_rule)
    }
    pub(crate) fn create_composite_type(value: &CreateCompositeType) -> Self {
        Self::CreateCompType(value.clone())
    }
}

impl SemAst {
    pub(crate) fn from_comment(value: &Comment) -> Self {
        Self::Comment(value.clone())
    }
    pub(crate) fn from_drop_table(value: &DropTable) -> Self {
        Self::DropTable(value.clone())
    }
    pub(crate) fn from_create_sequence(value: &CreateSequence) -> Self {
        Self::CreateSequence(value.clone())
    }
    pub(crate) fn from_create_enum(value: &CreateEnum) -> Self {
        Self::CreateEnum(value.clone())
    }
    pub(crate) fn from_variable_set(value: &VariableSet) -> Self {
        Self::VariableSet(value.clone())
    }
    pub(crate) fn drop_operator_class(statement: DropOperatorClass) -> Self {
        Self::DropOperatorClass(Box::new(statement))
    }
    pub(crate) fn drop_operator_family(statement: DropOperatorFamily) -> Self {
        Self::DropOperatorFamily(Box::new(statement))
    }

    pub(crate) const fn drop_foreign_data_wrapper(value: DropForeignDataWrapper) -> Self {
        Self::DropForeignDataWrapper(value)
    }
    pub(crate) const fn drop_extension(value: DropExtension) -> Self {
        Self::DropExtension(value)
    }
    pub(crate) const fn drop_index(value: DropIndex) -> Self {
        Self::DropIndex(value)
    }
    pub(crate) const fn drop_schema(value: DropSchema) -> Self {
        Self::DropSchema(value)
    }

    pub(crate) fn from_create_extension(value: &CreateExtension) -> Self {
        Self::CreateExtension(value.clone())
    }
    pub(crate) fn from_create_view(value: &CreateView) -> Self {
        Self::CreateView(value.clone())
    }
}
