use std::fmt::Display;

/// table constraint name
#[derive(Debug, Clone, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConstraintName(String);

impl From<&Self> for ConstraintName {
    fn from(value: &Self) -> Self {
        value.clone()
    }
}

impl ConstraintName {
    /// create from string
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self(String::from(name))
    }

    /// get as &str
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl From<String> for ConstraintName {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for ConstraintName {
    fn from(value: &str) -> Self {
        Self(String::from(value))
    }
}

impl Display for ConstraintName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::borrow::Borrow<str> for ConstraintName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl std::ops::Deref for ConstraintName {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        self.as_str()
    }
}
