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

/// Sizes in binary units: `512 B`, `23.7 KiB`, `5.3 MiB`.
pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut size = value as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Bytes per second: `0`, `512 B/s`, `23.7 KiB/s`.
pub fn byte_rate(value: f64) -> String {
    if value < 1.0 {
        "0".into()
    } else {
        format!("{}/s", bytes(value.round() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_use_binary_units() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(24_240), "23.7 KiB");
        assert_eq!(bytes(5_605_582), "5.3 MiB");
    }

    #[test]
    fn byte_rates() {
        assert_eq!(byte_rate(0.2), "0");
        assert_eq!(byte_rate(22.4), "22 B/s");
        assert_eq!(byte_rate(24_240.0), "23.7 KiB/s");
    }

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
