use ::indexmap::IndexMap;

/// diagnostics level
#[derive(Debug, serde::Deserialize, Clone, Copy, PartialEq)]
pub enum DiagnosticsLevel {
    /// hide always
    Suppress,
    /// show only verbose flagged
    OnlyVerbose,
    /// show warning
    Warning,
    /// show as error, require fail
    Error,
}

/// diagnostics kind
#[derive(Debug, serde::Deserialize, Clone, Copy, Eq, PartialEq, Hash)]
pub enum DiagnosticsKind {
    /// table not found
    TableNotFound,
    /// column not found
    ColumnNotFound,
    /// type not found
    TypeNotFound,
}

impl DiagnosticsKind {
    const fn get_diagnostics_level_default(self) -> DiagnosticsLevel {
        #[expect(clippy::match_same_arms)]
        match self {
            Self::TableNotFound => DiagnosticsLevel::Warning,
            Self::ColumnNotFound => DiagnosticsLevel::Warning,
            Self::TypeNotFound => DiagnosticsLevel::Warning,
        }
    }
}

/// diagnostics configurations
pub struct DiagnosticsConfigurations {
    defaults: Option<Box<Self>>,

    configurations: IndexMap<DiagnosticsKind, DiagnosticsLevel>,
}

impl DiagnosticsConfigurations {
    /// get diagnostics level for kind
    #[must_use]
    pub fn get_diagnostics_lebel(&self, kind: DiagnosticsKind) -> DiagnosticsLevel {
        if let Some(level) = self.configurations.get(&kind).copied() {
            level
        } else if let Some(defaults) = &self.defaults {
            defaults.get_diagnostics_lebel(kind)
        } else {
            kind.get_diagnostics_level_default()
        }
    }
}
