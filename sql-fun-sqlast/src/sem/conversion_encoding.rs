//! PostgreSQL encoding identities used in conversion declarations.

pub(super) fn canonical_encoding(name: &str, major: Option<u32>) -> Option<&'static str> {
    if name.len() >= 64 {
        return None;
    }
    let key: String = name
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|byte| char::from(byte.to_ascii_lowercase()))
        .collect();
    // Spellings are PostgreSQL pg_char_to_encoding aliases. PostgreSQL 19 removed MULE_INTERNAL.
    match key.as_str() {
        "big5" | "win950" | "windows950" => Some("BIG5"),
        "euccn" => Some("EUC_CN"),
        "eucjis2004" => Some("EUC_JIS_2004"),
        "eucjp" => Some("EUC_JP"),
        "euckr" => Some("EUC_KR"),
        "euctw" => Some("EUC_TW"),
        "gb18030" => Some("GB18030"),
        "gbk" | "win936" | "windows936" => Some("GBK"),
        "iso88595" => Some("ISO_8859_5"),
        "iso88596" => Some("ISO_8859_6"),
        "iso88597" => Some("ISO_8859_7"),
        "iso88598" => Some("ISO_8859_8"),
        "johab" => Some("JOHAB"),
        "koi8" | "koi8r" => Some("KOI8R"),
        "koi8u" => Some("KOI8U"),
        "iso88591" | "latin1" => Some("LATIN1"),
        "iso885916" | "latin10" => Some("LATIN10"),
        "iso88592" | "latin2" => Some("LATIN2"),
        "iso88593" | "latin3" => Some("LATIN3"),
        "iso88594" | "latin4" => Some("LATIN4"),
        "iso88599" | "latin5" => Some("LATIN5"),
        "iso885910" | "latin6" => Some("LATIN6"),
        "iso885913" | "latin7" => Some("LATIN7"),
        "iso885914" | "latin8" => Some("LATIN8"),
        "iso885915" | "latin9" => Some("LATIN9"),
        "muleinternal" if major.is_none_or(|major| major < 19) => Some("MULE_INTERNAL"),
        "shiftjis2004" => Some("SHIFT_JIS_2004"),
        "mskanji" | "shiftjis" | "sjis" | "win932" | "windows932" => Some("SJIS"),
        "sqlascii" => Some("SQL_ASCII"),
        "uhc" | "win949" | "windows949" => Some("UHC"),
        "unicode" | "utf8" => Some("UTF8"),
        "win1250" | "windows1250" => Some("WIN1250"),
        "win" | "win1251" | "windows1251" => Some("WIN1251"),
        "win1252" | "windows1252" => Some("WIN1252"),
        "win1253" | "windows1253" => Some("WIN1253"),
        "win1254" | "windows1254" => Some("WIN1254"),
        "win1255" | "windows1255" => Some("WIN1255"),
        "win1256" | "windows1256" => Some("WIN1256"),
        "win1257" | "windows1257" => Some("WIN1257"),
        "abc" | "tcvn" | "tcvn5712" | "vscii" | "win1258" | "windows1258" => Some("WIN1258"),
        "alt" | "win866" | "windows866" => Some("WIN866"),
        "win874" | "windows874" => Some("WIN874"),
        _ => None,
    }
}
