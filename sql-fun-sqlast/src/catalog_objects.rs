//! Installed catalog state.

mod cast;
mod sql_type;
mod table;

pub use self::{
    cast::Cast,
    sql_type::Type,
    // Installed relations
    table::Table,
};
