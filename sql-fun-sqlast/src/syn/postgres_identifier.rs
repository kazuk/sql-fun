//! Decode PostgreSQL identifier spelling from scanner tokens.

pub(crate) fn decode_postgres_identifier(
    input: &str,
    token: &::pg_query::protobuf::ScanToken,
    source: &mut std::iter::Peekable<std::slice::Iter<'_, ::pg_query::protobuf::ScanToken>>,
) -> Result<String, String> {
    use ::pg_query::protobuf::Token;
    let raw = &input[token.start as usize..token.end as usize];
    let name = if token.token() == Token::Uident {
        let mut escape = '\\';
        // UESCAPE belongs to this identifier, including intervening comments.
        while source
            .peek()
            .is_some_and(|next| matches!(next.token(), Token::SqlComment | Token::CComment))
        {
            source.next();
        }
        if source
            .peek()
            .is_some_and(|next| next.token() == Token::Uescape)
        {
            source.next();
            while source
                .peek()
                .is_some_and(|next| matches!(next.token(), Token::SqlComment | Token::CComment))
            {
                source.next();
            }
            let next = source
                .next()
                .ok_or_else(|| String::from("missing UESCAPE character"))?;
            if next.token() != Token::Sconst {
                return Err(String::from("invalid UESCAPE character"));
            }
            let end = continued_literal_end(input, next.end as usize, source);
            let decoded = escape_literal(&input[next.start as usize..end])?;
            let mut chars = decoded.chars();
            escape = chars.next().ok_or_else(|| String::from("empty UESCAPE"))?;
            if chars.next().is_some()
                || !escape.is_ascii()
                || escape.is_ascii_hexdigit()
                || escape.is_ascii_whitespace()
                || matches!(escape, '+' | '\'' | '"')
            {
                return Err(String::from("invalid UESCAPE character"));
            }
        }
        unicode_identifier(raw, escape)?
    } else if raw.starts_with('"') {
        raw[1..raw.len() - 1].replace("\"\"", "\"")
    } else {
        raw.to_ascii_lowercase()
    };
    if name.is_empty() || name.contains('\0') {
        return Err(String::from("empty or NUL identifier"));
    }
    Ok(name)
}

fn unicode_identifier(raw: &str, escape: char) -> Result<String, String> {
    let body = raw
        .get(3..raw.len() - 1)
        .ok_or_else(|| String::from("Unicode identifier"))?;
    let body = body.replace("\"\"", "\"");
    let mut chars = body.chars();
    let mut output = String::new();
    while let Some(character) = chars.next() {
        if character != escape {
            output.push(character);
            continue;
        }
        let first = chars
            .next()
            .ok_or_else(|| String::from("incomplete Unicode escape"))?;
        if first == escape {
            output.push(escape);
            continue;
        }
        let mut code = unicode_code(first, &mut chars)?;
        if (0xd800..=0xdbff).contains(&code) {
            if chars.next() != Some(escape) {
                return Err(String::from("unpaired Unicode surrogate"));
            }
            let first = chars
                .next()
                .ok_or_else(|| String::from("incomplete Unicode surrogate"))?;
            let low = unicode_code(first, &mut chars)?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return Err(String::from("invalid Unicode surrogate pair"));
            }
            code = 0x10000 + ((code - 0xd800) << 10) + low - 0xdc00;
        }
        let decoded = char::from_u32(code)
            .filter(|value| *value != '\0')
            .ok_or_else(|| String::from("invalid Unicode code point"))?;
        output.push(decoded);
    }
    Ok(output)
}

fn unicode_code(first: char, chars: &mut std::str::Chars<'_>) -> Result<u32, String> {
    let (mut value, digits) = if first == '+' {
        (0, 6)
    } else {
        (
            first
                .to_digit(16)
                .ok_or_else(|| String::from("invalid Unicode escape"))?,
            3,
        )
    };
    for _ in 0..digits {
        let digit = next_hex_digit(chars)?;
        value = value * 16 + digit;
    }
    Ok(value)
}

fn escape_literal(raw: &str) -> Result<String, String> {
    let escaped = raw.starts_with(['e', 'E']);
    let raw = if escaped { &raw[1..] } else { raw };
    let mut chars = raw.chars().peekable();
    if chars.next() != Some('\'') {
        return Err(String::from("invalid UESCAPE string"));
    }
    let mut output = Vec::new();
    while let Some(character) = chars.next() {
        if character == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                output.push(b'\'');
                continue;
            }
            // The SQL scanner permits newline-separated literal concatenation.
            let tail = chars.clone().collect::<String>();
            if tail.trim().is_empty() {
                return String::from_utf8(output).map_err(|error| error.to_string());
            }
            skip_literal_continuation_trivia(&mut chars);
            if chars.next() != Some('\'') {
                return Err(String::from("invalid UESCAPE string continuation"));
            }
        } else if escaped && character == '\\' {
            let next = chars
                .next()
                .ok_or_else(|| String::from("incomplete escape string"))?;
            let byte = match next {
                'b' => 8,
                'f' => 12,
                'n' => b'\n',
                'r' => b'\r',
                't' => b'\t',
                '0'..='7' => {
                    let mut value = next.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        let Some(character) = chars.peek() else {
                            break;
                        };
                        let Some(digit) = character.to_digit(8) else {
                            break;
                        };
                        chars.next();
                        value = value * 8 + digit;
                    }
                    (value & 255) as u8
                }
                'x' => {
                    let mut value = 0;
                    let mut count = 0;
                    for _ in 0..2 {
                        let Some(character) = chars.peek() else {
                            break;
                        };
                        let Some(digit) = character.to_digit(16) else {
                            break;
                        };
                        chars.next();
                        value = value * 16 + digit;
                        count += 1;
                    }
                    if count == 0 { b'x' } else { value as u8 }
                }
                'u' | 'U' => {
                    let mut value = 0;
                    for _ in 0..if next == 'u' { 4 } else { 8 } {
                        let digit = next_hex_digit(&mut chars)?;
                        value = value * 16 + digit;
                    }
                    let value = char::from_u32(value)
                        .ok_or_else(|| String::from("invalid Unicode escape string"))?;
                    output.extend_from_slice(value.encode_utf8(&mut [0; 4]).as_bytes());
                    continue;
                }
                value => {
                    output.extend_from_slice(value.encode_utf8(&mut [0; 4]).as_bytes());
                    continue;
                }
            };
            output.push(byte);
        } else {
            output.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }
    Err(String::from("unterminated UESCAPE string"))
}

fn next_hex_digit(chars: &mut impl Iterator<Item = char>) -> Result<u32, String> {
    let Some(character) = chars.next() else {
        return Err(String::from("incomplete Unicode escape"));
    };
    character
        .to_digit(16)
        .ok_or_else(|| String::from("invalid Unicode escape"))
}

fn skip_literal_continuation_trivia(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    loop {
        while chars
            .peek()
            .is_some_and(|value| value.is_ascii_whitespace())
        {
            chars.next();
        }
        if chars.peek() != Some(&'-') || chars.clone().nth(1) != Some('-') {
            break;
        }
        for character in chars.by_ref() {
            if matches!(character, '\n' | '\r') {
                break;
            }
        }
    }
}

fn continued_literal_end(
    input: &str,
    mut end: usize,
    source: &mut std::iter::Peekable<std::slice::Iter<'_, ::pg_query::protobuf::ScanToken>>,
) -> usize {
    use ::pg_query::protobuf::Token;
    // Unlike the statement lexer, pg_query::scan emits line comments as tokens.
    // Rejoin only the string continuations accepted by PostgreSQL's quote rule.
    loop {
        let mut continuation = source.clone();
        while continuation
            .peek()
            .is_some_and(|token| token.token() == Token::SqlComment)
        {
            continuation.next();
        }
        let Some(next) = continuation.peek().cloned() else {
            break;
        };
        if next.token() != Token::Sconst
            || !input[next.start as usize..].starts_with('\'')
            || !input[end..next.start as usize].contains(['\n', '\r'])
        {
            break;
        }
        end = next.end as usize;
        continuation.next();
        *source = continuation;
    }
    end
}
