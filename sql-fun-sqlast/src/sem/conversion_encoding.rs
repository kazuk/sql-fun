//! PostgreSQL encoding identities used in conversion declarations.

use crate::{names::SchemaName, sem::ConversionFailure};

/// Canonical PostgreSQL encoding identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Encoding(&'static str);

impl Encoding {
    const SQL_ASCII: Self = Self("SQL_ASCII");

    /// Canonical spelling understood by PostgreSQL.
    pub const fn name(self) -> &'static str {
        self.0
    }

    /// Resolve a PostgreSQL encoding name or alias for the selected major.
    pub fn parse(name: &str, major: Option<u32>) -> Option<Self> {
        if name.len() >= 64 {
            return None;
        }
        let key: String = name
            .bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|byte| char::from(byte.to_ascii_lowercase()))
            .collect();
        // pg_encname_tbl and clean_encoding_name in PostgreSQL src/common/encnames.c
        // (REL_15_STABLE through REL_19_STABLE). PostgreSQL 19 removed MULE_INTERNAL.
        let canonical = match key.as_str() {
            "big5" | "win950" | "windows950" => "BIG5",
            "euccn" => "EUC_CN",
            "eucjis2004" => "EUC_JIS_2004",
            "eucjp" => "EUC_JP",
            "euckr" => "EUC_KR",
            "euctw" => "EUC_TW",
            "gb18030" => "GB18030",
            "gbk" | "win936" | "windows936" => "GBK",
            "iso88595" => "ISO_8859_5",
            "iso88596" => "ISO_8859_6",
            "iso88597" => "ISO_8859_7",
            "iso88598" => "ISO_8859_8",
            "johab" => "JOHAB",
            "koi8" | "koi8r" => "KOI8R",
            "koi8u" => "KOI8U",
            "iso88591" | "latin1" => "LATIN1",
            "iso885916" | "latin10" => "LATIN10",
            "iso88592" | "latin2" => "LATIN2",
            "iso88593" | "latin3" => "LATIN3",
            "iso88594" | "latin4" => "LATIN4",
            "iso88599" | "latin5" => "LATIN5",
            "iso885910" | "latin6" => "LATIN6",
            "iso885913" | "latin7" => "LATIN7",
            "iso885914" | "latin8" => "LATIN8",
            "iso885915" | "latin9" => "LATIN9",
            "muleinternal" if major.is_none_or(|major| major < 19) => "MULE_INTERNAL",
            "shiftjis2004" => "SHIFT_JIS_2004",
            "mskanji" | "shiftjis" | "sjis" | "win932" | "windows932" => "SJIS",
            "sqlascii" => "SQL_ASCII",
            "uhc" | "win949" | "windows949" => "UHC",
            "unicode" | "utf8" => "UTF8",
            "win1250" | "windows1250" => "WIN1250",
            "win" | "win1251" | "windows1251" => "WIN1251",
            "win1252" | "windows1252" => "WIN1252",
            "win1253" | "windows1253" => "WIN1253",
            "win1254" | "windows1254" => "WIN1254",
            "win1255" | "windows1255" => "WIN1255",
            "win1256" | "windows1256" => "WIN1256",
            "win1257" | "windows1257" => "WIN1257",
            "abc" | "tcvn" | "tcvn5712" | "vscii" | "win1258" | "windows1258" => "WIN1258",
            "alt" | "win866" | "windows866" => "WIN866",
            "win874" | "windows874" => "WIN874",
            _ => return None,
        };
        Some(Self(canonical))
    }
}

#[cfg(test)]
mod test_encoding {
    use crate::sem::Encoding;

    // Complete pg_encname_tbl spellings from REL_15_STABLE through REL_19_STABLE.
    // Canonical names checked with pg_encoding_to_char(pg_char_to_encoding(...)).
    const ALIASES: [(&str, &str); 81] = [
        ("abc", "WIN1258"),
        ("alt", "WIN866"),
        ("big5", "BIG5"),
        ("euccn", "EUC_CN"),
        ("eucjis2004", "EUC_JIS_2004"),
        ("eucjp", "EUC_JP"),
        ("euckr", "EUC_KR"),
        ("euctw", "EUC_TW"),
        ("gb18030", "GB18030"),
        ("gbk", "GBK"),
        ("iso88591", "LATIN1"),
        ("iso885910", "LATIN6"),
        ("iso885913", "LATIN7"),
        ("iso885914", "LATIN8"),
        ("iso885915", "LATIN9"),
        ("iso885916", "LATIN10"),
        ("iso88592", "LATIN2"),
        ("iso88593", "LATIN3"),
        ("iso88594", "LATIN4"),
        ("iso88595", "ISO_8859_5"),
        ("iso88596", "ISO_8859_6"),
        ("iso88597", "ISO_8859_7"),
        ("iso88598", "ISO_8859_8"),
        ("iso88599", "LATIN5"),
        ("johab", "JOHAB"),
        ("koi8", "KOI8R"),
        ("koi8r", "KOI8R"),
        ("koi8u", "KOI8U"),
        ("latin1", "LATIN1"),
        ("latin10", "LATIN10"),
        ("latin2", "LATIN2"),
        ("latin3", "LATIN3"),
        ("latin4", "LATIN4"),
        ("latin5", "LATIN5"),
        ("latin6", "LATIN6"),
        ("latin7", "LATIN7"),
        ("latin8", "LATIN8"),
        ("latin9", "LATIN9"),
        ("mskanji", "SJIS"),
        ("muleinternal", "MULE_INTERNAL"),
        ("shiftjis", "SJIS"),
        ("shiftjis2004", "SHIFT_JIS_2004"),
        ("sjis", "SJIS"),
        ("sqlascii", "SQL_ASCII"),
        ("tcvn", "WIN1258"),
        ("tcvn5712", "WIN1258"),
        ("uhc", "UHC"),
        ("unicode", "UTF8"),
        ("utf8", "UTF8"),
        ("vscii", "WIN1258"),
        ("win", "WIN1251"),
        ("win1250", "WIN1250"),
        ("win1251", "WIN1251"),
        ("win1252", "WIN1252"),
        ("win1253", "WIN1253"),
        ("win1254", "WIN1254"),
        ("win1255", "WIN1255"),
        ("win1256", "WIN1256"),
        ("win1257", "WIN1257"),
        ("win1258", "WIN1258"),
        ("win866", "WIN866"),
        ("win874", "WIN874"),
        ("win932", "SJIS"),
        ("win936", "GBK"),
        ("win949", "UHC"),
        ("win950", "BIG5"),
        ("windows1250", "WIN1250"),
        ("windows1251", "WIN1251"),
        ("windows1252", "WIN1252"),
        ("windows1253", "WIN1253"),
        ("windows1254", "WIN1254"),
        ("windows1255", "WIN1255"),
        ("windows1256", "WIN1256"),
        ("windows1257", "WIN1257"),
        ("windows1258", "WIN1258"),
        ("windows866", "WIN866"),
        ("windows874", "WIN874"),
        ("windows932", "SJIS"),
        ("windows936", "GBK"),
        ("windows949", "UHC"),
        ("windows950", "BIG5"),
    ];

    #[test]
    fn postgres_aliases_resolve_to_canonical_encodings() {
        for major in 15..=19 {
            for (alias, name) in ALIASES {
                let expected = if major == 19 && alias == "muleinternal" {
                    None
                } else {
                    Some(name)
                };
                assert_eq!(
                    Encoding::parse(alias, Some(major)).map(Encoding::name),
                    expected,
                    "PostgreSQL {major}: {alias}"
                );
            }
        }
    }

    #[test]
    fn normalization_checks_length_before_removing_separators() {
        for (input, expected) in [
            (" ISO-8859_1 ", Some("LATIN1")),
            ("KOI8-R", Some("KOI8R")),
            ("WINDOWS - 1251", Some("WIN1251")),
            ("unknown_encoding", None),
            ("", None),
            ("----", None),
            ("UTF 80", None),
        ] {
            assert_eq!(
                Encoding::parse(input, Some(19)).map(Encoding::name),
                expected
            );
        }
        let max_length = format!("utf8{}", "-".repeat(59));
        let too_long = format!("{max_length}-");
        assert_eq!(
            Encoding::parse(&max_length, Some(19)).map(Encoding::name),
            Some("UTF8")
        );
        assert_eq!(Encoding::parse(&too_long, Some(19)), None);
    }
}

/// Ordered source and destination encodings of a PostgreSQL conversion.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct EncodingPair {
    source: Encoding,
    destination: Encoding,
}

impl EncodingPair {
    /// Resolve both endpoints and enforce PostgreSQL's conversion constraints.
    ///
    /// # Errors
    /// Rejects unknown encodings and SQL_ASCII endpoints.
    pub fn parse(
        source: &str,
        destination: &str,
        major: Option<u32>,
    ) -> Result<Self, ConversionFailure> {
        let source = Encoding::parse(source, major)
            .ok_or_else(|| ConversionFailure::UnknownSourceEncoding(source.to_owned()))?;
        let destination = Encoding::parse(destination, major)
            .ok_or_else(|| ConversionFailure::UnknownDestinationEncoding(destination.to_owned()))?;
        if [source, destination].contains(&Encoding::SQL_ASCII) {
            return Err(ConversionFailure::SqlAscii);
        }
        Ok(Self {
            source,
            destination,
        })
    }

    /// Encoding of the input.
    pub const fn source(self) -> Encoding {
        self.source
    }

    /// Encoding of the output.
    pub const fn destination(self) -> Encoding {
        self.destination
    }
}

#[cfg(test)]
mod test_encoding_pair {
    use crate::sem::{ConversionFailure, EncodingPair};

    #[test]
    fn pair_rejects_ascii_and_unknown_endpoints() {
        for major in 15..=19 {
            assert!(matches!(
                EncodingPair::parse("sql-ascii", "utf8", Some(major)),
                Err(ConversionFailure::SqlAscii)
            ));
            assert!(matches!(
                EncodingPair::parse("utf8", "SQL_ASCII", Some(major)),
                Err(ConversionFailure::SqlAscii)
            ));
            assert!(matches!(
                EncodingPair::parse("unknown", "utf8", Some(major)),
                Err(ConversionFailure::UnknownSourceEncoding(_))
            ));
            assert!(matches!(
                EncodingPair::parse("utf8", "unknown", Some(major)),
                Err(ConversionFailure::UnknownDestinationEncoding(_))
            ));
        }
        assert_ne!(
            EncodingPair::parse("utf8", "latin1", Some(19)).ok(),
            EncodingPair::parse("latin1", "utf8", Some(19)).ok()
        );
    }
}

impl std::fmt::Display for EncodingPair {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} to {}",
            self.source.name(),
            self.destination.name()
        )
    }
}

/// Catalog key for the default conversion of one pair in a schema.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DefaultConversionKey {
    schema: SchemaName,
    encodings: EncodingPair,
}

impl DefaultConversionKey {
    /// Identify the default slot for this schema and ordered pair.
    pub fn new(schema: &SchemaName, encodings: EncodingPair) -> Self {
        Self {
            schema: schema.clone(),
            encodings,
        }
    }

    /// Schema containing the default slot.
    pub const fn schema(&self) -> &SchemaName {
        &self.schema
    }

    /// Ordered encoding pair for the default slot.
    pub const fn encodings(&self) -> EncodingPair {
        self.encodings
    }
}
