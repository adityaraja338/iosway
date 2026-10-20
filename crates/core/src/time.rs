//! Timestamps without a date crate.

use std::time::SystemTime;

/// JS `new Date(t).toISOString()`: `YYYY-MM-DDTHH:MM:SS.mmmZ` in UTC.
pub fn iso_string(t: SystemTime) -> String {
    todo!()
}

/// The default `sim screenshot` file name, as Node builds it from
/// `new Date().toISOString().replace(/[:.]/g, '-')`:
/// `screenshot-YYYY-MM-DDTHH-MM-SS-mmmZ.png`, in UTC, from the current time.
pub fn screenshot_name() -> String {
    todo!()
}
