//! Installed catalog state.

mod sql_type;
mod table;

pub use self::{
    sql_type::Type,
    // Installed relations
    table::Table,
};
