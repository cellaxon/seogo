//! What this PC is set to: its time zone and its language. Both are only
//! proposals for a new workspace ([`crate::server::init_options`]).

/// Whole hours this PC is ahead of UTC now. Of a zone with half hours the
/// lower number, so that no date is ahead of the PC's. None when it is not known.
pub fn utc_offset_hours() -> Option<i32> {
    Some(offset_minutes()?.div_euclid(60)).filter(|h| (-12..=14).contains(h))
}

#[cfg(windows)]
pub(crate) fn offset_minutes() -> Option<i32> {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut z = TIME_ZONE_INFORMATION::default();
    // SAFETY: the call only fills the struct it gets
    let season = match unsafe { GetTimeZoneInformation(&mut z) } {
        0 => 0,
        1 => z.StandardBias,
        2 => z.DaylightBias,
        _ => return None,
    };
    Some(-(z.Bias + season))
}

#[cfg(not(windows))]
pub(crate) fn offset_minutes() -> Option<i32> {
    let out = std::process::Command::new("date").arg("+%z").stdin(std::process::Stdio::null()).output().ok()?;
    minutes(std::str::from_utf8(&out.stdout).ok()?.trim())
}

/// `+0530` as minutes.
#[cfg(any(test, not(windows)))]
fn minutes(zone: &str) -> Option<i32> {
    let (sign, digits) = (zone.get(..1)?, zone.get(1..)?);
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let m = digits[..2].parse::<i32>().ok()? * 60 + digits[2..].parse::<i32>().ok()?;
    match sign {
        "+" => Some(m),
        "-" => Some(-m),
        _ => None,
    }
}

/// Instead of the language of this PC, for the tests.
pub static LANGUAGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The language people see on this PC, e.g. `ko`: what they set for seogo or
/// for their programs, else the one of Windows.
pub fn language() -> Option<String> {
    if let Some(l) = LANGUAGE.get() {
        return Some(l.clone());
    }
    ["SEOGO_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|l| !l.is_empty())).or_else(shown)
}

#[cfg(windows)]
fn shown() -> Option<String> {
    // SAFETY: no arguments; the lower ten bits are the language without the country
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    match id {
        0x09 => Some("en".into()),
        0x12 => Some("ko".into()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn shown() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn zones_are_read() {
        for (zone, m) in [("+0900", Some(540)), ("-0330", Some(-210)), ("+0000", Some(0)), ("KST", None), ("", None), ("+09:00", None)] {
            assert_eq!(super::minutes(zone), m, "{zone}");
        }
        assert!(super::utc_offset_hours().is_some(), "every PC has one");
    }
}
