//! PostgreSQL numeric storage setting values.

pub(super) struct StorageSetting;

impl StorageSetting {
    // PostgreSQL's integer reloptions use GUC integer parsing: base-prefixed
    // integers and floating point input rounded to the nearest even integer.
    fn radix_prefix(value: &str, prefix: [char; 2]) -> Option<&str> {
        value.strip_prefix('0')?.strip_prefix(prefix)
    }
    pub(in crate::sem) fn integer(value: &str) -> Option<i32> {
        let value = value.trim_matches(|character: char| character.is_ascii_whitespace());
        let unsigned = value.strip_prefix('+').unwrap_or(value);
        let negative = unsigned.starts_with('-');
        let digits = unsigned.strip_prefix('-').unwrap_or(unsigned);
        let (digits, radix) = if let Some(hex) = Self::radix_prefix(digits, ['x', 'X']) {
            (hex, 16)
        } else if let Some(binary) = Self::radix_prefix(digits, ['b', 'B']) {
            (binary, 2)
        } else if digits.starts_with('0') {
            (digits, 8)
        } else {
            (digits, 10)
        };
        let remainder = digits.trim_start_matches(|character: char| character.is_digit(radix));
        if remainder.starts_with(['.', 'e', 'E']) {
            let number = Self::real(value)?.round_ties_even();
            if number < f64::from(i32::MIN) || number > f64::from(i32::MAX) {
                return None;
            }
            return Some(number as i32);
        }
        if !remainder.is_empty() {
            return None;
        }
        let number = i64::from_str_radix(digits, radix).ok()?;
        i32::try_from(if negative { -number } else { number }).ok()
    }

    // PostgreSQL real reloptions accept hexadecimal fractions as well as decimal input.
    pub(in crate::sem) fn real(value: &str) -> Option<f64> {
        let value = value.trim_matches(|character: char| character.is_ascii_whitespace());
        let unsigned = value.strip_prefix('+').unwrap_or(value);
        let negative = unsigned.starts_with('-');
        let unsigned = unsigned.strip_prefix('-').unwrap_or(unsigned);
        if unsigned.starts_with(['+', '-']) {
            return None;
        }
        if let Some(hex) = Self::radix_prefix(unsigned, ['x', 'X']) {
            let scaled = Self::hexadecimal_setting(hex)?;
            return Some(if negative { -scaled } else { scaled });
        }
        let number = value.parse::<f64>().ok()?;
        // PostgreSQL rejects strtod range errors, including nonzero underflow.
        if !number.is_finite() || number.is_subnormal() {
            return None;
        }
        if number == 0.0
            && unsigned
                .split(['e', 'E'])
                .next()
                .unwrap_or("")
                .chars()
                .any(|character| character != '0' && character != '.')
        {
            return None;
        }
        Some(number)
    }

    fn hexadecimal_setting(hex: &str) -> Option<f64> {
        let (mantissa, exponent) = match hex.split_once(['p', 'P']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
            None => (hex, 0),
        };
        let number = Self::hexadecimal_mantissa(mantissa)?;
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

    fn hexadecimal_mantissa(mantissa: &str) -> Option<f64> {
        let mut number = 0.0;
        let mut fraction = None;
        let mut count = 0;
        for character in mantissa.chars() {
            if character == '.' && fraction.is_none() {
                fraction = Some(1.0);
                continue;
            }
            let digit = f64::from(character.to_digit(16)?);
            count += 1;
            if let Some(place) = &mut fraction {
                *place /= 16.0;
                number += digit * *place;
            } else {
                number = number * 16.0 + digit;
            }
        }
        if count == 0 { None } else { Some(number) }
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
