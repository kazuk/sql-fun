//! PostgreSQL storage setting values.

use ::combine::{
    Parser, attempt, choice, eof, look_ahead, optional,
    parser::{
        char::{char, string_cmp},
        range::{recognize, recognize_with_value, take_while, take_while1},
    },
    satisfy, value,
};

pub(super) struct StorageSetting;

impl StorageSetting {
    pub(in crate::sem) fn integer(value: &str) -> Option<i32> {
        let ((negative, number), _) = numeric_setting(IntegerInput::parser()).parse(value).ok()?;
        number.into_value(negative)
    }
}

#[cfg(test)]
mod integer_tests {
    use crate::sem::storage_setting::StorageSetting;

    #[rstest::rstest]
    #[case(" \t+0B1001011\n", Some(75))]
    #[case("-0X80000000", Some(i32::MIN))]
    #[case("0x80000000", None)]
    #[case("0x.8P7", Some(64))]
    #[case("0x1p6", None)]
    #[case("078.5", None)]
    #[case("07e1", Some(70))]
    #[case("+-0", None)]
    #[case("-+0", None)]
    #[case("++0", None)]
    #[case("--0", None)]
    fn integer_values(#[case] text: &str, #[case] expected: Option<i32>) {
        assert_eq!(StorageSetting::integer(text), expected);
    }
}

impl StorageSetting {
    pub(in crate::sem) fn real(value: &str) -> Option<f64> {
        let ((negative, input), _) = numeric_setting(RealInput::parser()).parse(value).ok()?;
        input.into_value(negative)
    }
}

#[cfg(test)]
mod real_tests {
    use crate::sem::storage_setting::StorageSetting;

    #[rstest::rstest]
    #[case(" \t+.5e+0\r", Some(0.5))]
    #[case("0X.8P+1", Some(1.0))]
    #[case("0x4b.", Some(75.0))]
    #[case("0x1.1p-1074", None)]
    #[case("0x1p-1075", None)]
    #[case("0e-9999", Some(0.0))]
    #[case("1e+", None)]
    #[case("0x1p-", None)]
    #[case("0x.", None)]
    #[case("+-0x0", None)]
    #[case("1.0 trailing", None)]
    fn real_values(#[case] text: &str, #[case] expected: Option<f64>) {
        assert_eq!(StorageSetting::real(text), expected);
    }
}

impl StorageSetting {
    pub(super) fn boolean(value: &str) -> Option<bool> {
        choice((
            choice((
                setting_word("true"),
                setting_word("tru"),
                setting_word("tr"),
                setting_word("t"),
                setting_word("yes"),
                setting_word("ye"),
                setting_word("y"),
                setting_word("on"),
                setting_word("1"),
            ))
            .map(|_| true),
            choice((
                setting_word("false"),
                setting_word("fals"),
                setting_word("fal"),
                setting_word("fa"),
                setting_word("f"),
                setting_word("no"),
                setting_word("n"),
                setting_word("off"),
                setting_word("of"),
                setting_word("0"),
            ))
            .map(|_| false),
        ))
        .parse(value)
        .map(|(result, _)| result)
        .ok()
    }
}

enum IntegerInput<'a> {
    Radix(&'a str, u32),
    Real(RealInput<'a>),
}

impl<'a> IntegerInput<'a> {
    fn parser() -> impl Parser<&'a str, Output = Self> {
        // PostgreSQL retries as a real only when radix-specific scanning stops
        // at a decimal point or decimal exponent marker.
        let real_marker = integer_radix()
            .then(|radix| take_while(move |digit: char| digit.is_digit(radix)))
            .with(satisfy(|marker| matches!(marker, '.' | 'e' | 'E')));
        choice((
            attempt(look_ahead(real_marker))
                .with(RealInput::parser())
                .map(Self::Real),
            integer_radix().then(|radix| {
                take_while1(move |digit: char| digit.is_digit(radix))
                    .map(move |digits| Self::Radix(digits, radix))
            }),
        ))
    }

    fn into_value(self, negative: bool) -> Option<i32> {
        match self {
            Self::Radix(digits, radix) => {
                let magnitude = i64::from_str_radix(digits, radix).ok()?;
                i32::try_from(if negative { -magnitude } else { magnitude }).ok()
            }
            Self::Real(input) => {
                let number = input.into_value(negative)?.round_ties_even();
                if (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&number) {
                    Some(number as i32)
                } else {
                    None
                }
            }
        }
    }
}

type Mantissa<'a> = (&'a str, &'a str);

enum RealInput<'a> {
    Decimal(&'a str, Mantissa<'a>),
    Hexadecimal(Mantissa<'a>, Option<&'a str>),
}

impl<'a> RealInput<'a> {
    fn parser() -> impl Parser<&'a str, Output = Self> {
        choice((
            radix_prefix('x')
                .with((
                    mantissa(|digit| digit.is_ascii_hexdigit()),
                    optional(exponent('p')),
                ))
                .map(|(mantissa, exponent)| Self::Hexadecimal(mantissa, exponent)),
            recognize_with_value(
                mantissa(|digit| digit.is_ascii_digit()).skip(optional(exponent('e'))),
            )
            .map(|(text, mantissa)| Self::Decimal(text, mantissa)),
        ))
    }

    fn into_value(self, negative: bool) -> Option<f64> {
        let number = match self {
            Self::Decimal(text, (whole, fraction)) => {
                let number = text.parse::<f64>().ok()?;
                // PostgreSQL rejects strtod range errors, including nonzero underflow.
                if !number.is_finite()
                    || number.is_subnormal()
                    || (number == 0.0
                        && whole
                            .bytes()
                            .chain(fraction.bytes())
                            .any(|digit| digit != b'0'))
                {
                    return None;
                }
                number
            }
            Self::Hexadecimal(mantissa, exponent) => Self::hexadecimal_setting(mantissa, exponent)?,
        };
        Some(if negative { -number } else { number })
    }

    fn hexadecimal_setting((whole, fraction): Mantissa<'_>, exponent: Option<&str>) -> Option<f64> {
        let exponent = exponent.unwrap_or("0").parse::<i32>().ok()?;
        let mut number = 0.0;
        for digit in whole.chars() {
            number = number * 16.0 + f64::from(digit.to_digit(16)?);
        }
        let mut place = 1.0;
        for digit in fraction.chars() {
            place /= 16.0;
            number += f64::from(digit.to_digit(16)?) * place;
        }
        let scaled = Self::scale_binary(number, exponent);
        if !scaled.is_finite() || (scaled == 0.0 && number != 0.0) {
            return None;
        }
        // A hexadecimal subnormal is accepted only when scaling was exact.
        if scaled.is_subnormal() && Self::scale_binary(scaled, exponent.checked_neg()?) != number {
            return None;
        }
        Some(scaled)
    }

    fn scale_binary(mut number: f64, mut exponent: i32) -> f64 {
        // Chunking avoids overflowing the scale factor for a representable
        // subnormal result, such as 0x1p-1074.
        while exponent > 512 && number.is_finite() && number != 0.0 {
            number *= 2.0_f64.powi(512);
            exponent -= 512;
        }
        while exponent < -512 && number.is_finite() && number != 0.0 {
            number *= 2.0_f64.powi(-512);
            exponent += 512;
        }
        if number == 0.0 || !number.is_finite() {
            number
        } else {
            number * 2.0_f64.powi(exponent)
        }
    }
}

fn sign<'a>() -> impl Parser<&'a str, Output = Option<char>> {
    optional(satisfy(|character| matches!(character, '+' | '-')))
}

fn numeric_setting<'a, P: Parser<&'a str>>(
    input: P,
) -> impl Parser<&'a str, Output = (bool, P::Output)> {
    take_while(|character: char| character.is_ascii_whitespace())
        .with((sign(), input))
        .skip(take_while(|character: char| {
            character.is_ascii_whitespace()
        }))
        .skip(eof())
        .map(|(sign, input)| (sign == Some('-'), input))
}

fn radix_prefix<'a>(prefix: char) -> impl Parser<&'a str, Output = char> {
    attempt(char('0').with(satisfy(move |letter: char| {
        letter.eq_ignore_ascii_case(&prefix)
    })))
}

fn integer_radix<'a>() -> impl Parser<&'a str, Output = u32> {
    choice((
        radix_prefix('x').map(|_| 16),
        radix_prefix('b').map(|_| 2),
        look_ahead(char('0')).map(|_| 8),
        value(10),
    ))
}

fn mantissa<'a>(is_digit: fn(char) -> bool) -> impl Parser<&'a str, Output = Mantissa<'a>> {
    choice((
        (
            take_while1(is_digit),
            optional(char('.').with(take_while(is_digit))),
        )
            .map(|(whole, fraction)| (whole, fraction.unwrap_or(""))),
        char('.')
            .with(take_while1(is_digit))
            .map(|fraction| ("", fraction)),
    ))
}

fn exponent<'a>(marker: char) -> impl Parser<&'a str, Output = &'a str> {
    satisfy(move |letter: char| letter.eq_ignore_ascii_case(&marker)).with(recognize((
        sign(),
        take_while1(|digit: char| digit.is_ascii_digit()),
    )))
}

pub(super) fn setting_word<'a>(word: &'static str) -> impl Parser<&'a str, Output = &'static str> {
    attempt(
        string_cmp(word, |actual, expected| {
            actual.eq_ignore_ascii_case(&expected)
        })
        .skip(eof()),
    )
}
