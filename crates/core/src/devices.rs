//! Picking a simulator by what the user typed (`matchDevice` in cli.js).

use crate::types::Device;

/// The first device whose UDID equals `query`, else whose name equals it, else
/// whose name contains it; every comparison is case-insensitive (JS
/// `toLowerCase`, so use `str::to_lowercase`, not ASCII-only). None if nothing matches.
pub fn match_device<'a>(devices: &'a [Device], query: &str) -> Option<&'a Device> {
    todo!()
}
