use crate::names::SchemaName;

/// search path
pub trait SearchPathRead {
    /// get search path
    fn get_search_path(&self) -> &[SchemaName];

    /// Whether the current path was assigned by SQL.
    fn search_path_from_sql(&self) -> bool {
        false
    }

    /// gets default schema.
    ///
    /// # Note
    ///
    /// returns first item of current search path
    fn get_default_schema(&self) -> Option<SchemaName>;
}
