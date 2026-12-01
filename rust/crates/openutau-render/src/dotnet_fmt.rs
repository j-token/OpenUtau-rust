//! .NET number formatting as used by resampler and wavtool command lines, which external tools
//! parse, so the text must match the C# output.

/// `double.ToString()` (shortest round-trip, scientific from 1E+15 and from 1E-05 down).
pub fn double(value: f64) -> String {
    shortest(format!("{value:e}"), 15)
}

/// `float.ToString()` (shortest round-trip, scientific from 1E+07 and from 1E-05 down).
pub fn float(value: f32) -> String {
    shortest(format!("{value:e}"), 7)
}

fn shortest(scientific: String, max_fixed_exponent: i32) -> String {
    if scientific == "NaN" {
        return "NaN".into();
    }
    if scientific.contains("inf") {
        return if scientific.starts_with('-') { "-∞".into() } else { "∞".into() };
    }
    let (mantissa, exponent) = scientific.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if negative { "-" } else { "" };
    if digits.chars().all(|c| c == '0') {
        return format!("{sign}0");
    }
    if exponent >= max_fixed_exponent || exponent <= -5 {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{first}{fraction}E{exponent_sign}{:02}", exponent.abs());
    }
    if exponent < 0 {
        return format!("{sign}0.{}{digits}", "0".repeat((-exponent - 1) as usize));
    }
    let integer_len = exponent as usize + 1;
    if digits.len() <= integer_len {
        format!("{sign}{digits}{}", "0".repeat(integer_len - digits.len()))
    } else {
        format!("{sign}{}.{}", &digits[..integer_len], &digits[integer_len..])
    }
}

/// `ToString("G999")`: every significant digit of the exact binary value.
pub fn g999(value: f64) -> String {
    let exact = format!("{value:.1100}");
    let trimmed = exact.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        return "-0".into();
    }
    trimmed.to_string()
}

/// `ToString("F1")`: one decimal, midpoints of the exact value rounded away from zero.
pub fn f1(value: f64) -> String {
    let scaled = value * 10.0;
    let is_exact_midpoint = scaled.fract().abs() == 0.5;
    if is_exact_midpoint {
        return format!("{:.1}", scaled.round() / 10.0);
    }
    format!("{value:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_print_like_dotnet() {
        assert_eq!(double(100.0), "100");
        assert_eq!(double(-12.5), "-12.5");
        assert_eq!(double(0.1), "0.1");
        assert_eq!(double(0.0001), "0.0001");
        assert_eq!(double(0.00001), "1E-05");
        assert_eq!(double(1e15), "1E+15");
        assert_eq!(double(123456789012345.0), "123456789012345");
        assert_eq!(double(0.0), "0");
    }

    #[test]
    fn floats_print_like_dotnet() {
        assert_eq!(float(36.7), "36.7");
        assert_eq!(float(1e7), "1E+07");
    }

    #[test]
    fn g999_prints_the_exact_value() {
        assert_eq!(g999(120.0), "120");
        assert_eq!(g999(0.5), "0.5");
        assert_eq!(g999(0.1), "0.1000000000000000055511151231257827021181583404541015625");
    }

    #[test]
    fn f1_rounds_midpoints_away_from_zero() {
        assert_eq!(f1(12.25), "12.3");
        assert_eq!(f1(12.24), "12.2");
        assert_eq!(f1(500.0), "500.0");
    }
}
