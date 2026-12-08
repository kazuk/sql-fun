//! Opt-in serialization of retained SQL definitions from the semantic tree.

use crate::stack::with_stack;
use ::serde::{Serialize, Serializer};

pub(super) trait Definition {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
}

pub(super) struct DefinitionRef<'a, T>(&'a T);

impl<'a, T> DefinitionRef<'a, T> {
    pub(super) const fn new(value: &'a T) -> Self {
        Self(value)
    }
}

impl<T: Definition> Serialize for DefinitionRef<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        with_stack(|| self.0.serialize_definition(serializer))
    }
}

impl<T: Definition> Definition for Box<T> {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().serialize_definition(serializer)
    }
}

impl<T: Definition> Definition for Option<T> {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().map(DefinitionRef::new).serialize(serializer)
    }
}

impl<T: Definition> Definition for Vec<T> {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(DefinitionRef::new))
    }
}

// List every field of a mixed node so additions require an explicit decision.
macro_rules! definition_struct {
    ($(#[$attribute:meta])* $type:ident {
        plain: [$($plain:ident),* $(,)?],
        nested: [$($nested:ident),* $(,)?],
        analysis: [$($analysis:ident),* $(,)?] $(,)?
    }) => {
        $(#[$attribute])*
        impl $crate::sem::definition::Definition for $type {
            fn serialize_definition<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                use ::serde::ser::SerializeStruct as _;
                let Self { $($plain,)* $($nested,)* $($analysis: _,)* } = self;
                let count = [$(stringify!($plain),)* $(stringify!($nested),)*].len();
                let mut fields = serializer.serialize_struct(stringify!($type), count)?;
                $(fields.serialize_field(stringify!($plain), $plain)?;)*
                $(fields.serialize_field(
                    stringify!($nested),
                    &$crate::sem::definition::DefinitionRef::new($nested),
                )?;)*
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
        $(, tuples: [$($tuple:ident($($item:ident),+)),* $(,)?])? $(,)?
    }) => {
        impl $crate::sem::definition::Definition for $type {
            fn serialize_definition<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                match self {
                    $(Self::$plain(value) => $crate::sem::definition::variant(
                        serializer, stringify!($plain), value,
                    ),)*
                    $(Self::$nested(value) => $crate::sem::definition::variant(
                        serializer, stringify!($nested),
                        &$crate::sem::definition::DefinitionRef::new(value),
                    ),)*
                    $(Self::$transparent(value) => value.serialize_definition(serializer),)*
                    $(Self::$unit => serializer.serialize_str(stringify!($unit)),)*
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
            ) -> Result<S::Ok, S::Error> {
                let Self(value) = self;
                value.serialize_definition(serializer)
            }
        }
    };
}

pub(super) use {definition_enum, definition_newtype, definition_struct};

impl<T: Definition, const N: usize> Definition for [T; N] {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(DefinitionRef::new))
    }
}

impl<T: Definition> Definition for ::sql_fun_core::IVec<T> {
    fn serialize_definition<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(DefinitionRef::new))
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
