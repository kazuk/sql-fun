//! Installed catalog state.

mod cast;
mod foreign_table;
mod function;
mod index;
mod operator;
mod sql_type;
mod table;
mod view;

pub use self::{
    cast::Cast,
    foreign_table::ForeignTable,
    function::Function,
    index::Index,
    operator::Operator,
    sql_type::Type,
    table::Table,
    view::{View, ViewId},
};
