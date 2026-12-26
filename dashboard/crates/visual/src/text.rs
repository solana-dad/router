//! **How a value is written**, the same in every visual.

/// A number by its unit: `bps`, `us`, `ms`, `bytes`, `slot`, `id`, or none.
/// A whole number is grouped by thousands and never rounded where it has
/// no unit; a time and a size are brought to the unit they read best in.
pub fn number(plain: &str, unit: &str) -> String {
    let value: f64 = plain.parse().unwrap_or(f64::NAN);
    match unit {
        "us" => duration(value),
        "ms" => duration(value * 1e3),
        "bytes" => bytes(value),
        "slot" | "id" => plain.to_string(),
        "bps" => format!("{} bps", group(plain)),
        _ => group(plain),
    }
}

/// The same, for a value with a fraction (an amount, a mean, an axis): six
/// digits that say something, two decimals where it has a unit. The value
/// whole is [`crate::Frame::plain`]'s.
pub fn round(value: f64, unit: &str) -> String {
    let decimals = match (unit, value.abs()) {
        ("us" | "ms" | "bytes", _) => return number(&value.to_string(), unit),
        ("", v) if v > 0.0 => (5.0 - v.log10().floor()).clamp(0.0, 12.0) as usize,
        _ => 2,
    };
    let plain = format!("{value:.decimals$}");
    let plain = match plain.contains('.') {
        true => plain.trim_end_matches('0').trim_end_matches('.'),
        false => &plain,
    };
    number(plain, unit)
}

/// The same, where there is room for a few letters alone: an axis.
pub fn brief(value: f64, unit: &str) -> String {
    let (by, letter) = match value.abs() {
        v if !matches!(unit, "" | "atoms" | "bps") || v < 1e6 => (1.0, ""),
        v if v < 1e9 => (1e6, "M"),
        v if v < 1e12 => (1e9, "B"),
        _ => (1e12, "T"),
    };
    if unit == "bytes" {
        // A round size in bytes is seldom one in KiB: no part of it is said.
        let whole = bytes(value);
        let (n, unit) = whole.split_once(' ').unwrap_or((&whole, ""));
        return match n.parse::<f64>() {
            Ok(n) if n >= 10.0 => format!("{n:.0} {unit}"),
            _ => whole,
        };
    }
    if by == 1.0 {
        return round(value, unit);
    }
    round(value / by, "") + letter
}

fn duration(us: f64) -> String {
    match us.abs() {
        0.0 => "0".to_string(),
        v if v < 1e3 => format!("{us:.0} µs"),
        v if v < 1e4 => format!("{:.2} ms", us / 1e3),
        v if v < 1e6 => format!("{:.0} ms", us / 1e3),
        v if v < 6e7 => format!("{:.1} s", us / 1e6),
        _ => format!("{:.0} min", us / 6e7),
    }
}

fn bytes(n: f64) -> String {
    match n.abs() {
        v if v < 1024.0 => format!("{n:.0} B"),
        v if v < 1048576.0 => format!("{:.1} KiB", n / 1024.0),
        v if v < 1073741824.0 => format!("{:.1} MiB", n / 1048576.0),
        _ => format!("{:.2} GiB", n / 1073741824.0),
    }
}

/// `1234567.5` as `1,234,567.5`.
fn group(plain: &str) -> String {
    let (sign, rest) = plain.strip_prefix('-').map_or(("", plain), |r| ("-", r));
    let (whole, fraction) = rest.split_once('.').map_or((rest, ""), |(w, f)| (w, f));
    if !whole.bytes().all(|b| b.is_ascii_digit()) {
        return plain.to_string();
    }
    let mut out = String::from(sign);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

/// A long word by its two ends.
pub fn short(text: &str) -> String {
    match (text.get(..4), text.get(text.len().saturating_sub(4)..)) {
        (Some(a), Some(b)) if text.len() > 12 => format!("{a}…{b}"),
        _ => text.to_string(),
    }
}

/// A moment, UTC, from Unix milliseconds: the hour alone, or `whole` with
/// its day and its milliseconds.
pub fn time(ms: f64, whole: bool) -> String {
    let ms = ms as i64;
    let (days, day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (h, m, s) = (day / 3_600_000, day / 60_000 % 60, day / 1_000 % 60);
    if !whole {
        return format!("{h:02}:{m:02}:{s:02}");
    }
    // The day of the count of days, by the civil calendar's 400-year era.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, month) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{d:02} {h:02}:{m:02}:{s:02}.{:03}",
        day % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_reads_by_its_unit() {
        assert_eq!(
            number("18446744073709551615", "atoms"),
            "18,446,744,073,709,551,615"
        );
        assert_eq!(number("-1234.5", ""), "-1,234.5");
        assert_eq!(number("950", "us"), "950 µs");
        assert_eq!(number("12000", "us"), "12 ms");
        assert_eq!(number("1048576", "bytes"), "1.0 MiB");
        assert_eq!(number("485000000", "slot"), "485000000");
        assert_eq!(round(12.3456, "bps"), "12.35 bps");
        assert_eq!(round(0.6000000000000001, ""), "0.6");
        assert_eq!(round(0.058788798, ""), "0.0587888");
        assert_eq!(round(300_223_872.4, ""), "300,223,872");
        assert_eq!(round(1_200.0, ""), "1,200");
        assert_eq!(round(0.0, "us"), "0");
        assert_eq!(brief(15_000_000.0, ""), "15M");
        assert_eq!(brief(2_500_000_000.0, "atoms"), "2.5B");
        assert_eq!(brief(250_000.0, ""), "250,000");
        assert_eq!(brief(2_000_000.0, "us"), "2.0 s");
        assert_eq!(brief(1_000_000.0, "bytes"), "977 KiB");
        assert_eq!(brief(2_097_152.0, "bytes"), "2.0 MiB");
        assert_eq!(short("11111111111111111111111111111111"), "1111…1111");
        assert_eq!(time(1_766_666_666_123.0, true), "2025-12-25 12:44:26.123");
        assert_eq!(time(1_709_164_800_000.0, true), "2024-02-29 00:00:00.000");
    }
}
