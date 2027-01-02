//! Installed encoding conversions and their catalog-facing metadata.

use crate::{
    ast::ObjectKind,
    context::ParseContext,
    names::FullName,
    sem::{
        AnalysisError, ConversionDefinition, ConversionId, DatabaseNameError, DefaultConversionKey,
        EncodingPair, OwnershipIdentity, OwnershipLookup, expand_search_path_inst,
        postgres_local_name,
    },
};

/// An installed PostgreSQL encoding conversion.
#[derive(Clone, Debug)]
pub struct Conversion {
    id: ConversionId,
    name: FullName,
    encodings: EncodingPair,
    callback: Vec<String>,
    default: bool,
}

impl Conversion {
    pub(crate) fn lookup<'a>(
        parts: &'a [String],
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, DatabaseNameError<'a>> {
        let name = postgres_local_name(parts, context)?;
        Ok(
            match expand_search_path_inst(context, &name, |key| {
                context.conversion(key).map(Self::id)
            }) {
                Some(id) => OwnershipLookup::Resolved(OwnershipIdentity::Conversion(id)),
                None => Self::missing_lookup(&name),
            },
        )
    }

    pub(crate) fn lookup_membership(
        parts: &[String],
        context: &impl ParseContext,
    ) -> Result<OwnershipLookup, AnalysisError> {
        match Self::lookup(parts, context) {
            Ok(lookup) => Ok(lookup),
            Err(DatabaseNameError::InvalidName) => {
                Ok(OwnershipLookup::MissingQualifiedName(parts.to_vec()))
            }
            Err(_) => {
                FullName::from_identifier_parts(parts).map(|name| Self::missing_lookup(&name))
            }
        }
    }

    fn missing_lookup(name: &FullName) -> OwnershipLookup {
        OwnershipLookup::NotFound(OwnershipIdentity::named(ObjectKind::CONVERSION, name))
    }

    pub(crate) fn from_definition(
        definition: &ConversionDefinition,
        _context: &impl ParseContext,
    ) -> Self {
        Self {
            id: ConversionId::allocate(),
            name: definition.name().clone(),
            encodings: definition.encodings(),
            callback: definition.callback().to_vec(),
            default: definition.is_default(),
        }
    }

    /// Stable identity of this conversion.
    #[must_use]
    pub const fn id(&self) -> ConversionId {
        self.id
    }

    pub(crate) fn set_catalog_name(&mut self, name: FullName) {
        self.name = name;
    }

    /// Qualified conversion name.
    #[must_use]
    pub const fn name(&self) -> &FullName {
        &self.name
    }

    /// Canonical source and destination encodings, in that order.
    #[must_use]
    pub const fn encodings(&self) -> EncodingPair {
        self.encodings
    }

    /// Callback identifier components as written.
    #[must_use]
    pub fn callback(&self) -> &[String] {
        &self.callback
    }

    /// Whether this conversion occupies its schema's default slot.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.default
    }

    pub(crate) fn default_key(&self) -> Option<DefaultConversionKey> {
        if self.is_default() {
            Some(DefaultConversionKey::new(
                self.name.schema().expect("qualified conversion"),
                self.encodings,
            ))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod lookup_tests {
    use crate::{
        catalog_objects::Conversion,
        context::ParseContext,
        sem::OwnershipLookup,
        test_helpers::{self, TestParseContext, schema_creation_child},
    };

    #[test]
    fn conversion_lookup_accepts_the_selected_database_and_quoted_components()
    -> testresult::TestResult {
        let metadata = ::serde_json::from_value(::serde_json::json!({
            "engine": "PostgreSQL", "dialect": "postgres", "version": "18",
            "database-name": "Local.DB",
        }))?;
        let context = schema_creation_child(
            TestParseContext::default()
                .with_metadata(&metadata)
                .freeze(),
        );
        let context = test_helpers::schema_postgres(
            r#"CREATE SCHEMA "Sales.EU";
               CREATE CONVERSION "Sales.EU"."Import.V1"
                   FOR 'KOI8R' TO 'WIN1251' FROM pg_catalog.koi8r_to_win1251;
               CREATE EXTENSION conversion_probe;
               ALTER EXTENSION conversion_probe
                   ADD CONVERSION "Local.DB"."Sales.EU"."Import.V1";
               ALTER EXTENSION conversion_probe
                   DROP CONVERSION "Local.DB"."Sales.EU"."Import.V1";"#,
            context,
        )?;

        let [database, schema, name] = ["Local.DB", "Sales.EU", "Import.V1"].map(str::to_owned);
        let qualified = [database, schema.clone(), name.clone()];
        let local = [schema, name];
        let expected = Conversion::lookup(&local, &context)?;
        assert!(matches!(expected, OwnershipLookup::Resolved(_)));
        assert_eq!(Conversion::lookup(&qualified, &context)?, expected);
        let context = test_helpers::schema_postgres(
            r#"DROP CONVERSION "Local.DB"."Sales.EU"."Import.V1";"#,
            context,
        )?;
        assert!(Conversion::lookup(&local, &context)?.is_missing());
        Ok(())
    }

    #[test]
    fn membership_lookup_keeps_rejected_qualification() -> testresult::TestResult {
        let context = TestParseContext::default();
        let name = ["Other.DB", "Sales.EU", "Import.V1"].map(str::to_owned);
        let lookup = Conversion::lookup_membership(&name, &context)?;
        assert_eq!(lookup.code(), "ownership_target_not_found");
        assert!(
            lookup
                .diagnostic_message(&context)
                .contains(r#""Other.DB"."Sales.EU"."Import.V1""#)
        );

        let name = ["catalog", "schema", "extra", "Import.V1"].map(str::to_owned);
        let lookup = Conversion::lookup_membership(&name, &context)?;
        assert_eq!(lookup, OwnershipLookup::MissingQualifiedName(name.to_vec()));
        assert_eq!(lookup.code(), "ownership_target_not_found");
        Ok(())
    }
}
