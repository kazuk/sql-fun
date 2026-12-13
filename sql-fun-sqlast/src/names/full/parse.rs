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
            if postgres {
                while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                    chars.next();
                }
            }
            let mut part = String::new();
            if chars.peek() == Some(&'"') {
                chars.next();
                loop {
                    match chars.next() {
                        Some('"') if chars.peek() == Some(&'"') => {
                            chars.next();
                            part.push('"');
                        }
                        Some('"') => break,
                        Some(character) => part.push(character),
                        None => return None,
                    }
                }
            } else {
                while let Some(&character) = chars.peek() {
                    if character == '.' || (postgres && character.is_ascii_whitespace()) {
                        break;
                    }
                    if !postgres && !(character.is_alphanumeric() || matches!(character, '_' | '$'))
                    {
                        return None;
                    }
                    part.push(if postgres {
                        character.to_ascii_lowercase()
                    } else {
                        character
                    });
                    chars.next();
                }
                if part.is_empty() {
                    return None;
                }
            }
            if postgres {
                if part.is_empty() {
                    return None;
                }
                while chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                    chars.next();
                }
                // PostgreSQL's standard NAMEDATALEN includes the terminating byte.
                part.truncate(part.floor_char_boundary(63));
            }
            parts.push(part);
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
