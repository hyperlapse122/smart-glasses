//! Numeric conversions and decimal formatting used by the source protocol.

use std::fmt;

pub const INT64_MIN: i64 = i64::MIN;
pub const INT64_MAX: i64 = i64::MAX;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub fn parse_int64(text: &str) -> Option<i64> {
    text.parse().ok()
}

/// Converts a floating-point input only if it lies in the safe integer range.
pub fn int64_from_safe_number(value: f64) -> Option<i64> {
    (value.abs() <= MAX_SAFE_INTEGER as f64 && value.fract() == 0.0).then_some(value as i64)
}

pub fn int64_to_safe_number(value: i64) -> Option<f64> {
    (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER)
        .contains(&value)
        .then_some(value as f64)
}

pub fn format_int64(value: i64) -> String {
    value.to_string()
}

pub fn double_to_int(value: f64) -> i32 {
    value as i32
}

/// Rounds ties toward positive infinity, then applies JVM integer saturation.
pub fn round_to_int(value: f64) -> i32 {
    let floor = value.floor();
    double_to_int(if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    })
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

pub fn format_java_double(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value.is_infinite() {
        return format!("{sign}Infinity");
    }

    let Decimal { digits, exponent } = decimal_parts(value.abs());
    match exponent {
        -3..=-1 => format!("{sign}0.{}{digits}", "0".repeat((-exponent - 1) as usize)),
        0..=6 => {
            let whole = exponent as usize + 1;
            if digits.len() > whole {
                let (integer, fraction) = digits.split_at(whole);
                format!("{sign}{integer}.{fraction}")
            } else {
                format!("{sign}{digits}{}.0", "0".repeat(whole - digits.len()))
            }
        }
        _ => {
            let (first, fraction) = digits.split_at(1);
            let fraction = if fraction.is_empty() { "0" } else { fraction };
            format!("{sign}{first}.{fraction}E{exponent}")
        }
    }
}

pub use format_java_double as format_double;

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
