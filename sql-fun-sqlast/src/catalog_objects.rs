//! Installed catalog state.

mod sql_type;
mod table;

pub use self::{
    sql_type::{ResolvedType, Type},
    // Installed relations
    table::Table,
};
