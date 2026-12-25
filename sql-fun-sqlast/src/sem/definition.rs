//! Opt-in serialization of retained SQL definitions from the semantic tree.

use crate::{context::BaseParseContext, stack::with_stack};

pub(super) type Catalog<'a> = Option<&'a dyn BaseParseContext>;
use ::serde::{Serialize, Serializer};

pub(super) trait Definition {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error>;
}

pub(super) struct DefinitionRef<'a, T> {
    value: &'a T,
    catalog: Catalog<'a>,
}

impl<'a, T> DefinitionRef<'a, T> {
    pub(super) const fn new(value: &'a T) -> Self {
        Self::with_catalog(value, None)
    }

    pub(super) const fn with_catalog(value: &'a T, catalog: Catalog<'a>) -> Self {
        Self { value, catalog }
    }
}

impl<T: Definition> Serialize for DefinitionRef<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        with_stack(|| self.value.serialize_definition(serializer, self.catalog))
    }
}

impl<T: Definition> Definition for Box<T> {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        self.as_ref().serialize_definition(serializer, catalog)
    }
}

impl<T: Definition> Definition for Option<T> {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        self.as_ref()
            .map(|value| DefinitionRef::with_catalog(value, catalog))
            .serialize(serializer)
    }
}

impl<T: Definition> Definition for Vec<T> {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            self.iter()
                .map(|value| DefinitionRef::with_catalog(value, catalog)),
        )
    }
}

// List every field of a mixed node so additions require an explicit decision.
macro_rules! definition_struct {
    ($(#[$attribute:meta])* $type:ident {
        plain: [$($plain:ident),* $(,)?],
        nested: [$($nested:ident),* $(,)?],
        analysis: [$($analysis:ident),* $(,)?]
        $(, relation: $wire:literal = $lookup:ident($id:ident))? $(,)?
    }) => {
        $(#[$attribute])*
        impl $crate::sem::definition::Definition for $type {
            fn serialize_definition<S: ::serde::Serializer>(
                &self,
                serializer: S,
                catalog: $crate::sem::definition::Catalog<'_>,
            ) -> Result<S::Ok, S::Error> {
                use ::serde::ser::SerializeStruct as _;
                let Self { $($plain,)* $($nested,)* $($analysis: _,)* $($id,)? } = self;
                let count = [$(stringify!($plain),)* $(stringify!($nested),)* $($wire,)?].len();
                let mut fields = serializer.serialize_struct(stringify!($type), count)?;
                $(fields.serialize_field(stringify!($plain), $plain)?;)*
                $(fields.serialize_field(
                    stringify!($nested),
                    &$crate::sem::definition::DefinitionRef::with_catalog($nested, catalog),
                )?;)*
                $(let name = if let Some(catalog) = catalog { catalog.$lookup(*$id).map(|(name, _)| name) } else { None };
                fields.serialize_field($wire, &name)?;)?
                let _ = catalog;
                fields.end()
            }
        }
    };
}

macro_rules! definition_enum {
    ($type:ident {
        plain: [$($plain:ident),* $(,)?],
        nested: [$($nested:ident),* $(,)?],
        transparent: [$($transparent:ident),* $(,)?],
        unit: [$($unit:ident),* $(,)?]
        $(, bound: [$($bound:ident),*])?
        $(, tuples: [$($tuple:ident($($item:ident),+)),* $(,)?])? $(,)?
    }) => {
        impl $crate::sem::definition::Definition for $type {
            fn serialize_definition<S: ::serde::Serializer>(
                &self,
                serializer: S,
                catalog: $crate::sem::definition::Catalog<'_>,
            ) -> Result<S::Ok, S::Error> {
                let _ = catalog;
                match self {
                    $(Self::$plain(value) => $crate::sem::definition::variant(
                        serializer, stringify!($plain), value,
                    ),)*
                    $(Self::$nested(value) => $crate::sem::definition::variant(
                        serializer, stringify!($nested),
                        &$crate::sem::definition::DefinitionRef::with_catalog(value, catalog),
                    ),)*
                    $(Self::$transparent(value) => value.serialize_definition(serializer, catalog),)*
                    $(Self::$unit => serializer.serialize_str(stringify!($unit)),)*
                    $($(Self::$bound(_, value) => $crate::sem::definition::variant(serializer, stringify!($bound), &$crate::sem::definition::DefinitionRef::with_catalog(value, catalog)),)*)?
                    $($(Self::$tuple($($item),+) => $crate::sem::definition::variant(
                        serializer, stringify!($tuple), &($($item,)+),
                    ),)*)?
                }
            }
        }
    };
}

macro_rules! definition_newtype {
    ($type:ident) => {
        impl $crate::sem::definition::Definition for $type {
            fn serialize_definition<S: ::serde::Serializer>(
                &self,
                serializer: S,
                catalog: $crate::sem::definition::Catalog<'_>,
            ) -> Result<S::Ok, S::Error> {
                let Self(value) = self;
                value.serialize_definition(serializer, catalog)
            }
        }
    };
}

pub(super) use definition_enum;
pub(super) use definition_newtype;
pub(super) use definition_struct;

impl<T: Definition, const N: usize> Definition for [T; N] {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            self.iter()
                .map(|value| DefinitionRef::with_catalog(value, catalog)),
        )
    }
}

impl<T: Definition> Definition for ::sql_fun_core::IVec<T> {
    fn serialize_definition<S: Serializer>(
        &self,
        serializer: S,
        catalog: Catalog<'_>,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            self.iter()
                .map(|value| DefinitionRef::with_catalog(value, catalog)),
        )
    }
}

// The definition uses named JSON tags independently of Serde variant ordinals.
pub(super) fn variant<S: Serializer, T: Serialize>(
    serializer: S,
    tag: &str,
    value: &T,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map([(tag, value)])
}
