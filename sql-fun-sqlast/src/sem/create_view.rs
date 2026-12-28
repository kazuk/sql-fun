mod ddl;
use crate::{
    names::FullName,
    sem::{
        AnalysisError, ResultColumnCollection, SelectStatement, SemanticVisitor,
        SourcePathWithSpan, ViewCheckOption, ViewColumnLineage, ViewOption,
    },
};

/// Analyzed CREATE VIEW statement.
#[derive(Debug, Clone)]
pub struct CreateView {
    temporary: bool,
    if_not_exists: bool,
    replace: bool,

    name: FullName,
    creation_location: Option<SourcePathWithSpan>,
    query: SelectStatement,
    lineage: ViewColumnLineage,
    options: Vec<ViewOption>,
    check_option: ViewCheckOption,
    materialized: bool,
}

impl CreateView {
    pub(super) fn visit_references<V: SemanticVisitor>(
        &self,
        visitor: &mut V,
    ) -> Result<(), AnalysisError> {
        self.query().visit(visitor)
    }

    /// Source location of the CREATE statement that established the current definition.
    pub const fn creation_location(&self) -> Option<&SourcePathWithSpan> {
        self.creation_location.as_ref()
    }

    pub(crate) fn with_creation_location(mut self, location: Option<&SourcePathWithSpan>) -> Self {
        self.creation_location = location.cloned();
        self
    }

    /// View options from its defining declaration.
    pub fn options(&self) -> &[ViewOption] {
        &self.options
    }
    /// Declared CHECK OPTION.
    pub const fn check_option(&self) -> ViewCheckOption {
        self.check_option
    }
    pub(crate) fn with_options(mut self, options: &[ViewOption], check: ViewCheckOption) -> Self {
        self.options = options.to_vec();
        self.check_option = check;
        self
    }
    /// The resolved defining query.
    pub const fn query(&self) -> &SelectStatement {
        &self.query
    }
    /// Proven output-column lineage, independent of writability policy.
    pub const fn column_lineage(&self) -> &ViewColumnLineage {
        &self.lineage
    }
    pub(crate) fn with_column_lineage(mut self, lineage: &ViewColumnLineage) -> Self {
        self.lineage = lineage.clone();
        self
    }
    pub(crate) const fn temporary(&self) -> bool {
        self.temporary
    }
    pub(crate) const fn with_temporary(mut self, value: bool) -> Self {
        self.temporary = value;
        self
    }

    pub(crate) const fn if_not_exists(&self) -> bool {
        self.if_not_exists
    }
    pub(crate) const fn with_if_not_exists(mut self, value: bool) -> Self {
        self.if_not_exists = value;
        self
    }
    pub(crate) const fn replace(&self) -> bool {
        self.replace
    }
    pub(crate) const fn with_replace(mut self, value: bool) -> Self {
        self.replace = value;
        self
    }
    pub(crate) fn result_columns(&self) -> &ResultColumnCollection {
        self.query.result_columns()
    }

    /// create instance
    #[must_use]
    pub fn new(name: &FullName, query: &SelectStatement, materialized: bool) -> Self {
        Self {
            temporary: false,
            if_not_exists: false,
            replace: false,
            name: name.clone(),
            creation_location: None,
            query: query.clone(),
            lineage: ViewColumnLineage::from_query(query),
            options: Vec::new(),
            check_option: ViewCheckOption::none(),
            materialized,
        }
    }

    /// name of view
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// view is materialized
    #[must_use]
    pub const fn is_materialized(&self) -> bool {
        self.materialized
    }
}
