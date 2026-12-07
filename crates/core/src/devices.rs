//! Picking a simulator by what the user typed (`matchDevice` in cli.js).

use crate::types::Device;

/// The first device whose UDID equals `query`, else whose name equals it, else
/// whose name contains it; every comparison is case-insensitive (JS
/// `toLowerCase`, so use `str::to_lowercase`, not ASCII-only). None if nothing matches.
pub fn match_device<'a>(devices: &'a [Device], query: &str) -> Option<&'a Device> {
    let q = query.to_lowercase();
    devices
        .iter()
        .find(|d| d.udid.to_lowercase() == q)
        .or_else(|| devices.iter().find(|d| d.name.to_lowercase() == q))
        .or_else(|| devices.iter().find(|d| d.name.to_lowercase().contains(&q)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(udid: &str, name: &str) -> Device {
        Device {
            udid: udid.into(),
            name: name.into(),
            state: "Shutdown".into(),
            runtime: "iOS 18.2".into(),
            rank: 0,
            in_use_by: None,
        }
    }

    #[test]
    fn matches_udid_then_name_then_substring() {
        let devices = vec![
            dev("AAAA-1111", "iPhone 16 Pro Max"),
            dev("BBBB-2222", "iPhone 16 Pro"),
            dev("CCCC-3333", "iPad Air"),
            dev("ipad", "Weird Name"),
            dev("DDDD-4444", "Ärger Phone"),
        ];
        let m = |q: &str| match_device(&devices, q).map(|d| d.udid.as_str());
        assert_eq!(m("bbbb-2222"), Some("BBBB-2222"));
        // An exact name beats an earlier substring match.
        assert_eq!(m("iphone 16 pro"), Some("BBBB-2222"));
        assert_eq!(m("PRO"), Some("AAAA-1111"));
        // A UDID match beats a name substring.
        assert_eq!(m("iPad"), Some("ipad"));
        assert_eq!(m("air"), Some("CCCC-3333"));
        // Unicode lowercasing, as JS toLowerCase.
        assert_eq!(m("ärger"), Some("DDDD-4444"));
        assert_eq!(m("ÄRGER"), Some("DDDD-4444"));
        assert_eq!(m("pixel"), None);
        // The empty string is a substring of every name.
        assert_eq!(m(""), Some("AAAA-1111"));
        assert_eq!(match_device(&[], "x"), None);
    }
}
