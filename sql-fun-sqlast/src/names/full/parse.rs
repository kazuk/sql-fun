use crate::names::FullName;

impl FullName {
    pub(crate) fn parse_regclass(input: &str) -> Option<Self> {
        Self::parse_identifier_components(input.trim(), true)
    }

    pub(crate) fn parse_components(input: &str) -> Option<Self> {
        Self::parse_identifier_components(input, false)
    }

    fn parse_identifier_components(input: &str, postgres: bool) -> Option<Self> {
        let mut chars = input.chars().peekable();
        let mut parts = Vec::new();
        loop {
            parts.push(parse_component(&mut chars, postgres)?);
            match chars.next() {
                None => break,
                Some('.') if parts.len() < 3 => (),
                _ => return None,
            }
        }
        match parts.as_slice() {
            [local] => Some(Self::from_local_name(local)),
            [schema, local] => Some(Self::with_schema(schema, local)),
            [catalog, schema, local] => Some(Self::with_catalog(catalog, schema, local)),
            _ => None,
        }
    }
}

type IdentifierChars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn skip_ascii_whitespace(chars: &mut IdentifierChars<'_>) {
    while chars.next_if(char::is_ascii_whitespace).is_some() {}
}

fn parse_component(chars: &mut IdentifierChars<'_>, postgres: bool) -> Option<String> {
    if postgres {
        skip_ascii_whitespace(chars);
    }
    let mut part = if chars.next_if_eq(&'"').is_some() {
        quoted_component(chars)?
    } else {
        unquoted_component(chars, postgres)?
    };
    if postgres {
        if part.is_empty() {
            return None;
        }
        skip_ascii_whitespace(chars);
        // PostgreSQL's standard NAMEDATALEN includes the terminating byte.
        part.truncate(part.floor_char_boundary(63));
    }
    Some(part)
}

fn quoted_component(chars: &mut IdentifierChars<'_>) -> Option<String> {
    let mut part = String::new();
    loop {
        let character = chars.next()?;
        if character == '"' && chars.next_if_eq(&'"').is_none() {
            return Some(part);
        }
        part.push(character);
    }
}

fn unquoted_component(chars: &mut IdentifierChars<'_>, postgres: bool) -> Option<String> {
    let mut part = String::new();
    while let Some(&character) = chars.peek() {
        if character == '.' || (postgres && character.is_ascii_whitespace()) {
            break;
        }
        if !postgres && !(character.is_alphanumeric() || matches!(character, '_' | '$')) {
            return None;
        }
        part.push(character);
        chars.next();
    }
    if part.is_empty() {
        return None;
    }
    if postgres {
        part.make_ascii_lowercase();
    }
    Some(part)
}
