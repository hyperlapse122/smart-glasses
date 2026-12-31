// SPDX-License-Identifier: Apache-2.0
// Adapted from EvenRealities. See NOTICE.

//! Numeric conversions and decimal formatting used by the source protocol.

use std::fmt;

pub fn double_to_int(value: f64) -> i32 {
    value as i32
}

struct Decimal {
    digits: String,
    exponent: i32,
}

impl Decimal {
    fn from_scientific(scientific: &str) -> Self {
        let (mantissa, exponent) = scientific.split_once('e').unwrap();
        Self {
            digits: mantissa.replace('.', ""),
            exponent: exponent.parse().unwrap(),
        }
    }

    fn trim(mut self) -> Self {
        self.digits
            .truncate(self.digits.trim_end_matches('0').len().max(1));
        self
    }
}

fn decimal_parts(absolute: f64) -> Decimal {
    let shortest = Decimal::from_scientific(&format!("{absolute:e}"));
    if absolute == 0.0 {
        return shortest;
    }

    // The source starts at two significant digits and prefers the closest candidate,
    // with ties to even. Explicit precision asks Rust for that rounded candidate.
    // Parsing it checks membership in the original float's rounding interval.
    let min_precision = shortest.digits.len().max(2) - 1;
    for precision in min_precision..=16 {
        let scientific = format!("{absolute:.precision$e}");
        let rounded = Decimal::from_scientific(&scientific);
        if scientific.parse::<f64>() == Ok(absolute) {
            return rounded.trim();
        }

        // At a normal power of two, the interval can extend farther above the
        // value than below it. A rejected rounded candidate can then have an
        // accepted neighbor one decimal step higher.
        let bits = absolute.to_bits();
        if bits > f64::MIN_POSITIVE.to_bits() && bits & ((1 << 52) - 1) == 0 {
            let digits: u64 = rounded.digits.parse().unwrap();
            let next = (digits + 1).to_string();
            let scale = rounded.exponent - precision as i32;
            if format!("{next}e{scale}").parse::<f64>() == Ok(absolute) {
                return Decimal {
                    exponent: scale + next.len() as i32 - 1,
                    digits: next,
                }
                .trim();
            }
        }
    }

    unreachable!("at most 17 significant digits suffice to round-trip an f64")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedDecimalError {
    NonFinite,
    OutputTooLarge,
}

impl fmt::Display for FixedDecimalError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::NonFinite => "cannot format non-finite number",
            Self::OutputTooLarge => "fixed decimal output is too large",
        })
    }
}

impl std::error::Error for FixedDecimalError {}

/// Rounds the source decimal representation, with ties away from zero.
pub fn format_fixed_decimal(
    value: f64,
    fraction_digits: usize,
) -> Result<String, FixedDecimalError> {
    if !value.is_finite() {
        return Err(FixedDecimalError::NonFinite);
    }

    let Decimal {
        mut digits,
        exponent,
    } = decimal_parts(value.abs());
    let keep = fraction_digits as i128 + i128::from(exponent) + 1;
    if keep < 0 {
        digits = "0".into();
    } else if keep < digits.len() as i128 {
        let keep = keep as usize;
        let round_up = digits.as_bytes()[keep] >= b'5';
        let whole: u64 = if keep == 0 {
            0
        } else {
            digits[..keep].parse().unwrap()
        };
        digits = (whole + u64::from(round_up)).to_string();
    }

    let scaled_width = usize::try_from(keep.max(0))
        .map_err(|_| FixedDecimalError::OutputTooLarge)?
        .max(digits.len());
    let padded_width = scaled_width.max(fraction_digits.saturating_add(1));
    let mut out = String::new();
    let capacity = padded_width
        .checked_add(2)
        .ok_or(FixedDecimalError::OutputTooLarge)?;
    out.try_reserve_exact(capacity)
        .map_err(|_| FixedDecimalError::OutputTooLarge)?;
    if value.is_sign_negative() {
        out.push('-');
    }
    out.extend(std::iter::repeat_n('0', padded_width - scaled_width));
    out.push_str(&digits);
    out.extend(std::iter::repeat_n('0', scaled_width - digits.len()));
    if fraction_digits > 0 {
        out.insert(out.len() - fraction_digits, '.');
    }
    Ok(out)
}
