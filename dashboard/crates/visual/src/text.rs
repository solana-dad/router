//! **How a value is written**, the same in every visual.

/// A number by its unit: `bps`, `%`, `us`, `ms`, `bytes`, `slot`, `id`, or
/// none.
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
        "%" => format!("{}%", group(plain)),
        _ => group(plain),
    }
}

/// The same, for a value with a fraction (an amount, a mean, an axis): six
/// digits that say something, three of a share, two decimals where it has
/// another unit. The value whole is [`crate::Frame::plain`]'s.
pub fn round(value: f64, unit: &str) -> String {
    let plain = match (unit, value.abs()) {
        ("us" | "ms" | "bytes", _) => value.to_string(),
        ("", v) if v > 0.0 => digits(value, 6),
        ("%", v) if v > 0.0 => digits(value, 3),
        _ => decimals(value, 2),
    };
    number(&plain, unit)
}

/// `value` to its first `count` digits that say something.
fn digits(value: f64, count: i32) -> String {
    let past = count - 1 - value.abs().log10().floor() as i32;
    decimals(value, past.clamp(0, 12) as usize)
}

/// `value` to `count` decimals, and none that says nothing.
fn decimals(value: f64, count: usize) -> String {
    let plain = format!("{value:.count$}");
    match plain.contains('.') {
        true => plain
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string(),
        false => plain,
    }
}

/// The same, where there is room for a few letters alone: an axis.
pub fn brief(value: f64, unit: &str) -> String {
    let (by, after) = match (unit, value.abs()) {
        // What is round here is round in its own unit.
        ("bytes", v) if v > 0.0 => {
            let (by, unit) = size(v);
            return format!("{} {unit}", digits(value / by, 4));
        }
        ("" | "atoms" | "bps", v) if v >= 1e12 => (1e12, "T"),
        ("" | "atoms" | "bps", v) if v >= 1e9 => (1e9, "B"),
        ("" | "atoms" | "bps", v) if v >= 1e6 => (1e6, "M"),
        ("us" | "ms", _) => {
            let said = round(value, unit);
            return said.replace(".00 ", " ").replace(".0 ", " ");
        }
        _ => return round(value, unit),
    };
    round(value / by, "") + after
}

fn duration(us: f64) -> String {
    match us.abs() {
        0.0 => "0".to_string(),
        v if v < 1e3 => format!("{us:.0} µs"),
        v if v < 1e4 => format!("{:.2} ms", us / 1e3),
        v if v < 1e6 => format!("{:.0} ms", us / 1e3),
        v if v < 6e7 => format!("{:.1} s", us / 1e6),
        v => {
            // Two units, the second where it says something: two moments of
            // an axis do not read the same.
            let whole = (v / 1e6).round() as u64;
            let (of, big, small) = match whole < 3_600 {
                true => ((whole / 60, whole % 60), "min", "s"),
                false => ((whole / 3_600, whole % 3_600 / 60), "h", "min"),
            };
            let sign = if us < 0.0 { "-" } else { "" };
            match of {
                (n, 0) => format!("{sign}{n} {big}"),
                (n, rest) => format!("{sign}{n} {big} {rest} {small}"),
            }
        }
    }
}

fn bytes(n: f64) -> String {
    let (by, unit) = size(n);
    let decimals = match unit {
        "B" => 0,
        "GiB" => 2,
        _ => 1,
    };
    format!("{:.decimals$} {unit}", n / by)
}

/// The unit a size reads best in, and its bytes.
fn size(n: f64) -> (f64, &'static str) {
    match n.abs() {
        v if v < 1024.0 => (1.0, "B"),
        v if v < 1048576.0 => (1024.0, "KiB"),
        v if v < 1073741824.0 => (1048576.0, "MiB"),
        _ => (1073741824.0, "GiB"),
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
        assert_eq!(brief(2_000_000.0, "us"), "2 s");
        assert_eq!(brief(60_000.0, "ms"), "1 min");
        assert_eq!(brief(80_000.0, "ms"), "1 min 20 s");
        assert_eq!(round(5_400_000.0, "ms"), "1 h 30 min");
        assert_eq!(brief(102_400.0, "bytes"), "100 KiB");
        assert_eq!(brief(1_310_720.0, "bytes"), "1.25 MiB");
        assert_eq!(brief(0.0, "bytes"), "0 B");
        assert_eq!(round(0.127116, "%"), "0.127%");
        assert_eq!(round(99.7, "%"), "99.7%");
        assert_eq!(round(100.0, "%"), "100%");
        assert_eq!(brief(0.05, "%"), "0.05%");
        assert_eq!(short("11111111111111111111111111111111"), "1111…1111");
        assert_eq!(time(1_766_666_666_123.0, true), "2025-12-25 12:44:26.123");
        assert_eq!(time(1_709_164_800_000.0, true), "2024-02-29 00:00:00.000");
    }
}
