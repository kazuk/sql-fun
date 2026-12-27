use crate::sem::{
    CreateIndex, IndexStorageParameter, problem::IndexProblemKind, storage_setting::StorageSetting,
};

/// A validated index storage parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum IndexStorageValue {
    /// Integral setting (fillfactor).
    Integer(i32),
    /// GiST build buffering policy.
    Buffering(String),
    /// Boolean setting (deduplicate_items).
    Boolean(bool),
    /// Floating point setting (vacuum_cleanup_index_scale_factor).
    Real(f64),
}
impl IndexStorageValue {
    const fn integer(value: i32) -> Self {
        Self::Integer(value)
    }
    const fn boolean(value: bool) -> Self {
        Self::Boolean(value)
    }
    const fn real(value: f64) -> Self {
        Self::Real(value)
    }
    /// Integral value, if this is an integral setting.
    pub const fn as_integer(&self) -> Option<i32> {
        if let Self::Integer(value) = self {
            Some(*value)
        } else {
            None
        }
    }
    /// Boolean value, if this is a Boolean setting.
    pub const fn as_boolean(&self) -> Option<bool> {
        if let Self::Boolean(value) = self {
            Some(*value)
        } else {
            None
        }
    }
    /// Real value, if this is a real setting.
    pub const fn as_real(&self) -> Option<f64> {
        if let Self::Real(value) = self {
            Some(*value)
        } else {
            None
        }
    }

    fn parse(method: &str, name: &str, value: &str) -> Result<Self, IndexProblemKind> {
        let invalid = IndexProblemKind::invalid_value();
        match name {
            "fillfactor" => {
                let value = StorageSetting::integer(value).ok_or(invalid)?;
                if !(10..=100).contains(&value) {
                    return Err(invalid);
                }
                Ok(Self::integer(value))
            }
            "buffering" if method == "gist" => ["auto", "on", "off"]
                .into_iter()
                .find(|option| option.eq_ignore_ascii_case(value))
                .map(|option| Self::Buffering(option.to_owned()))
                .ok_or(invalid),
            "deduplicate_items" if method == "btree" => {
                Ok(Self::boolean(boolean_setting(value).ok_or(invalid)?))
            }
            "vacuum_cleanup_index_scale_factor" if method == "btree" => {
                let value = StorageSetting::real(value).ok_or(invalid)?;
                if !(0.0..=1e10).contains(&value) {
                    return Err(invalid);
                }
                Ok(Self::real(value))
            }
            _ => Err(IndexProblemKind::unknown_parameter()),
        }
    }
}

fn boolean_setting(value: &str) -> Option<bool> {
    let value = value.to_ascii_lowercase();
    if value.is_empty() || value == "o" {
        return None;
    }
    if value == "1"
        || "true".starts_with(&value)
        || "yes".starts_with(&value)
        || "on".starts_with(&value)
    {
        Some(true)
    } else if value == "0"
        || "false".starts_with(&value)
        || "no".starts_with(&value)
        || "off".starts_with(&value)
    {
        Some(false)
    } else {
        None
    }
}

impl CreateIndex {
    pub(crate) fn apply_storage_parameter(
        &mut self,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind> {
        if reset {
            // RESET of an unknown name is a successful no-op in PostgreSQL.
            self.storage_parameters.remove(parameter.name());
        } else {
            let value = IndexStorageValue::parse(
                self.access_method(),
                parameter.name(),
                parameter.value().unwrap_or("true"),
            )?;
            self.storage_parameters
                .insert(parameter.name().to_owned(), value);
        }
        Ok(())
    }
}
