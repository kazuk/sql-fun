use ::combine::{Parser, choice};

use crate::sem::{
    CreateIndex, IndexStorageParameter,
    problem::IndexProblemKind,
    storage_setting::{StorageSetting, setting_word},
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

    pub(crate) fn parse(method: &str, name: &str, value: &str) -> Result<Self, IndexProblemKind> {
        let invalid = IndexProblemKind::invalid_value();
        match name {
            "fillfactor" => {
                let value = StorageSetting::integer(value).ok_or(invalid)?;
                if !(10..=100).contains(&value) {
                    return Err(invalid);
                }
                Ok(Self::integer(value))
            }
            "buffering" if method == "gist" => choice((
                setting_word("auto"),
                setting_word("on"),
                setting_word("off"),
            ))
            .parse(value)
            .map(|(option, _)| Self::Buffering(option.to_owned()))
            .map_err(|_| invalid),
            "deduplicate_items" if method == "btree" => Ok(Self::boolean(
                StorageSetting::boolean(value).ok_or(invalid)?,
            )),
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
    pub(crate) fn apply_parameter(
        settings: &mut std::collections::BTreeMap<String, Self>,
        method: &str,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind> {
        if reset {
            // RESET of an unknown name is a successful no-op in PostgreSQL.
            settings.remove(parameter.name());
        } else {
            let value = Self::parse(
                method,
                parameter.name(),
                parameter.value().unwrap_or("true"),
            )?;
            settings.insert(parameter.name().to_owned(), value);
        }
        Ok(())
    }
}

impl CreateIndex {
    pub(crate) fn apply_storage_parameter(
        &mut self,
        parameter: &IndexStorageParameter,
        reset: bool,
    ) -> Result<(), IndexProblemKind> {
        IndexStorageValue::apply_parameter(
            &mut self.storage_parameters,
            &self.access_method,
            parameter,
            reset,
        )
    }
}
