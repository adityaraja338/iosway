//! Timestamps without a date crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// JS `new Date(t).toISOString()`: `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC.
pub fn iso_string(t: SystemTime) -> String {
    let ms: i64 = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        // Before 1970: JS's TimeClip truncates toward zero.
        Err(e) => -(e.duration().as_millis() as i64),
    };
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss, mmm) = (
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000,
    );
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!("{year}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{mmm:03}Z")
}

/// Days since 1970-01-01 to (year, month, day) in the proleptic Gregorian
/// calendar (Howard Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The screenshot name for a given time (see [`screenshot_name`]).
pub fn screenshot_name_at(t: SystemTime) -> String {
    let iso: String = iso_string(t)
        .chars()
        .map(|c| if c == ':' || c == '.' { '-' } else { c })
        .collect();
    format!("screenshot-{iso}.png")
}

/// The default `sim screenshot` file name, as Node builds it from
/// `new Date().toISOString().replace(/[:.]/g, '-')`:
/// `screenshot-YYYY-MM-DDTHH-MM-SS-mmmZ.png`, in UTC, from the current time.
pub fn screenshot_name() -> String {
    screenshot_name_at(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(ms: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(ms)
    }

    #[test]
    fn iso_strings_match_js() {
        // new Date(n).toISOString()
        assert_eq!(iso_string(at(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_string(at(951_782_400_000)), "2000-02-29T00:00:00.000Z");
        assert_eq!(
            iso_string(at(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            iso_string(at(1_709_251_199_999)),
            "2024-02-29T23:59:59.999Z"
        );
        assert_eq!(
            iso_string(at(4_102_444_800_000)),
            "2100-01-01T00:00:00.000Z"
        );
        assert_eq!(
            iso_string(UNIX_EPOCH + Duration::from_nanos(1_700_000_000_123_999_999)),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            iso_string(UNIX_EPOCH - Duration::from_millis(1)),
            "1969-12-31T23:59:59.999Z"
        );
        // new Date(-0.5): truncated toward zero
        assert_eq!(
            iso_string(UNIX_EPOCH - Duration::from_micros(500)),
            "1970-01-01T00:00:00.000Z"
        );
        assert_eq!(
            iso_string(UNIX_EPOCH - Duration::from_millis(86_400_001)),
            "1969-12-30T23:59:59.999Z"
        );
    }

    #[test]
    fn screenshot_names() {
        assert_eq!(
            screenshot_name_at(at(1_700_000_000_123)),
            "screenshot-2023-11-14T22-13-20-123Z.png"
        );
        let now = screenshot_name();
        assert!(now.starts_with("screenshot-") && now.ends_with("Z.png"));
        assert_eq!(now.len(), "screenshot-2023-11-14T22-13-20-123Z.png".len());
        assert!(!now.contains(':'));
    }
}
