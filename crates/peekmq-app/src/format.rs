//! Number formatting shared by the cards, the table and the status bar.

/// `63981` → `63,981`.
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Messages per second: `0`, `0.4`, `12`, `1,250`.
pub fn rate(value: f64) -> String {
    if value <= 0.0 {
        "0".into()
    } else if value < 10.0 {
        let s = format!("{value:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    } else {
        count(value.round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_get_thousands_separators() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000), "1,000");
        assert_eq!(count(63_981), "63,981");
        assert_eq!(count(1_234_567), "1,234,567");
    }

    #[test]
    fn rates_are_short() {
        assert_eq!(rate(0.0), "0");
        assert_eq!(rate(-1.0), "0");
        assert_eq!(rate(0.44), "0.4");
        assert_eq!(rate(2.0), "2");
        assert_eq!(rate(12.6), "13");
        assert_eq!(rate(1250.0), "1,250");
    }
}
