//! Installed catalog state.

mod access_method;
mod cast;
mod collation;
mod conversion;
mod event_trigger;
mod extension;
mod foreign_data_wrapper;
mod foreign_server;
mod foreign_table;
mod function;
mod index;
mod language;
mod large_object;
mod operator;
mod operator_class;
mod operator_family;
mod role;
mod rule;
mod schema;
mod sequence;
mod sql_type;
mod table;
mod tablespace;
mod text_search_configuration;
mod text_search_dictionary;
mod text_search_parser;
mod text_search_template;
mod transform;
mod trigger;
mod user_mapping;
mod view;
pub(crate) use self::{
    function::BuiltinFunctionProperties, operator::VisibleOperatorSignatures,
    table::TableDeclaration,
};

pub use self::{
    access_method::AccessMethod,
    cast::Cast,
    collation::{Collation, CollationId},
    conversion::Conversion,
    event_trigger::{EventTrigger, EventTriggerId},
    extension::Extension,
    foreign_data_wrapper::ForeignDataWrapper,
    foreign_server::ForeignServer,
    foreign_table::ForeignTable,
    function::Function,
    index::Index,
    language::Language,
    large_object::LargeObject,
    operator::{AmbiguousOperator, Operator, OperatorOperandIdentity, SelectedOperator},
    operator_class::OperatorClass,
    operator_family::OperatorFamily,
    role::Role,
    rule::Rule,
    schema::Schema,
    sequence::Sequence,
    sql_type::Type,
    table::Table,
    tablespace::{Tablespace, TablespaceId, TablespaceMember},
    text_search_configuration::TextSearchConfiguration,
    text_search_dictionary::TextSearchDictionary,
    text_search_parser::TextSearchParser,
    text_search_template::TextSearchTemplate,
    transform::Transform,
    trigger::Trigger,
    user_mapping::UserMapping,
    view::{View, ViewId},
};

use crate::{
    context::{ParseContext, dependency::DependencyIdentity},
    sem::AnalysisError,
};

/// Rules and triggers owned by an installed relation.
pub trait RelationDependencies {
    /// Identity used to look up the relation in the dependency graph.
    fn dependency_identity(&self) -> DependencyIdentity;

    /// Installed rules owned by this relation.
    fn owned_rules<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<Vec<&'a Rule>, AnalysisError> {
        let owner = &self.dependency_identity();
        let mut rules = Vec::new();
        for edge in context.registered_dependents(owner) {
            if let DependencyIdentity::Rule(identity) = edge.dependent() {
                let rule = context.rule(identity).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("registered dependent rule is absent")
                })?;
                if rule.identity().dependency_owner().as_ref() == Some(owner) {
                    rules.push(rule);
                }
            }
        }
        Ok(rules)
    }

    /// Installed triggers owned by this relation.
    fn owned_triggers<'a>(
        &self,
        context: &'a impl ParseContext,
    ) -> Result<Vec<&'a Trigger>, AnalysisError> {
        let owner = &self.dependency_identity();
        let mut triggers = Vec::new();
        for edge in context.registered_dependents(owner) {
            if let DependencyIdentity::Trigger(identity) = edge.dependent() {
                let trigger = context.trigger(identity).ok_or_else(|| {
                    AnalysisError::unexpected_input_error("registered dependent trigger is absent")
                })?;
                if let Some(target) = trigger.target_binding()
                    && target.dependency_identity().as_ref() == Some(owner)
                {
                    triggers.push(trigger);
                }
            }
        }
        Ok(triggers)
    }
}
