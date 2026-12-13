//! `now` plugin — instantaneous, scalar. Payload: docs/api.md §5.12.
//!
//! Local date/time as `iso` (ISO 8601, second precision, with UTC offset —
//! Python's `datetime.now().astimezone().replace(microsecond=0).isoformat()`)
//! and `custom` (C `strftime`, `[plugins.now].strftime_format` or the Glances
//! default). Formatting goes through the platform C library's `localtime` +
//! `strftime` — exactly what Python's `time.strftime` calls — so the output
//! matches Glances byte for byte with no date/time crate in the binary.

use super::{Clock, Plugin, PluginId, envelope};
use crate::config::Config;
use serde_json::{Value, json};
use std::ffi::{CString, c_char};
use std::time::Duration;

/// `strftime` conversion characters accepted in `strftime_format`: the
/// C99/POSIX set every target C library implements. Validated at config load
/// because an unknown one is undefined behaviour in C (and aborts the process
/// through the invalid-parameter handler on Windows).
pub const STRFTIME_SPECIFIERS: &str = "aAbBcCdDeFgGhHIjmMnprRStTuUVwWxXyYzZ%";

/// `Err(spec)` with the first unsupported `%` conversion, if any.
pub fn check_strftime_format(format: &str) -> Result<(), String> {
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some(spec) if STRFTIME_SPECIFIERS.contains(spec) => {}
                Some(spec) => return Err(format!("%{spec}")),
                None => return Err("a trailing %".into()),
            }
        }
    }
    if format.contains('\0') {
        return Err("a NUL byte".into());
    }
    Ok(())
}

pub struct NowPlugin {
    refresh: Duration,
    /// Operator format, already validated by `Config::validate`.
    custom: Option<CString>,
}

impl NowPlugin {
    pub fn new(config: &Config) -> Self {
        let custom = config
            .plugins
            .get(PluginId::Now.as_str())
            .and_then(|p| p.strftime_format.as_deref())
            .and_then(|f| CString::new(f).ok());
        sys::init();
        Self {
            refresh: config.refresh_for(PluginId::Now.as_str()),
            custom,
        }
    }
}

/// `+0100` -> `+01:00` (ISO 8601 extended offset, as Python prints it).
fn iso_offset(z: &str) -> String {
    if z.len() == 5 && (z.starts_with('+') || z.starts_with('-')) {
        format!("{}:{}", &z[..3], &z[3..])
    } else {
        String::new()
    }
}

/// Snapshot of `(iso, custom)` for the current local time.
fn now_strings(custom: Option<&CString>) -> (String, String) {
    let tm = sys::localtime_now();
    let iso = format!(
        "{}{}",
        sys::strftime(c"%Y-%m-%dT%H:%M:%S", &tm),
        iso_offset(&sys::strftime(c"%z", &tm))
    );
    let custom = match custom {
        Some(fmt) => sys::strftime(fmt, &tm),
        // Glances: `%z` when the zone name is long (Windows' "Romance
        // Standard Time"), else the short `%Z` abbreviation.
        None if sys::strftime(c"%Z", &tm).len() > 6 => sys::strftime(c"%Y-%m-%d %H:%M:%S %z", &tm),
        None => sys::strftime(c"%Y-%m-%d %H:%M:%S %Z", &tm),
    };
    (iso, custom)
}

impl Plugin for NowPlugin {
    type State = Clock;

    fn id(&self) -> PluginId {
        PluginId::Now
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    async fn collect(&self, clock: &mut Clock) -> Value {
        let (iso, custom) = now_strings(self.custom.as_ref());
        envelope(json!({ "iso": iso, "custom": custom }), clock.tick())
    }
}

/// The C library calls. `tm` is the platform's `struct tm`.
mod sys {
    use super::c_char;
    use std::ffi::CStr;

    unsafe extern "C" {
        #[link_name = "strftime"]
        fn c_strftime(
            s: *mut c_char,
            max: usize,
            format: *const c_char,
            tm: *const libc::tm,
        ) -> usize;
        #[cfg(unix)]
        fn tzset();
    }

    /// Load the TZ rules once: `localtime_r` is not required to (POSIX).
    pub fn init() {
        // SAFETY: no arguments; only (re)reads TZ into libc globals, done at
        // construction before any formatting in this plugin.
        #[cfg(unix)]
        unsafe {
            tzset()
        };
        #[cfg(windows)]
        unsafe {
            libc::tzset()
        };
    }

    pub fn localtime_now() -> libc::tm {
        // SAFETY: `tm` is plain old data (all-zero is valid); `time(NULL)`
        // and the reentrant `localtime_r`/`localtime_s` write only into it.
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            #[cfg(unix)]
            libc::localtime_r(&t, &mut tm);
            #[cfg(windows)]
            libc::localtime_s(&mut tm, &t);
            tm
        }
    }

    pub fn strftime(format: &CStr, tm: &libc::tm) -> String {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is writable for `buf.len()` bytes, `format` is a
        // valid NUL-terminated string of validated conversions, and `tm` a
        // value produced by `localtime_now`. A 0 return (too long or empty
        // output) leaves nothing to read.
        let n = unsafe { c_strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), tm) };
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_check_accepts_c99_and_rejects_the_rest() {
        assert!(check_strftime_format("%Y-%m-%d %H:%M:%S %Z").is_ok());
        assert!(check_strftime_format("%%literal").is_ok());
        assert_eq!(check_strftime_format("%Q"), Err("%Q".into()));
        assert!(check_strftime_format("oops %").is_err());
    }

    #[test]
    fn iso_offset_inserts_a_colon() {
        assert_eq!(iso_offset("+0100"), "+01:00");
        assert_eq!(iso_offset("-0530"), "-05:30");
        assert_eq!(iso_offset(""), "");
    }

    #[tokio::test]
    async fn collect_matches_the_glances_shape() {
        let plugin = NowPlugin::new(&Config::default());
        let value = plugin.collect(&mut Clock::default()).await;
        let iso = value["iso"].as_str().unwrap();
        // 2026-12-13T12:23:01+01:00
        assert_eq!(&iso[4..5], "-");
        assert_eq!(&iso[10..11], "T");
        assert!(iso.len() == 19 || iso.len() == 25, "iso = {iso}");
        let custom = value["custom"].as_str().unwrap();
        assert_eq!(&custom[..10], &iso[..10]);
        assert_eq!(value["_levels"], json!({}));
    }

    #[tokio::test]
    async fn custom_format_is_applied() {
        let config = Config::from_toml("[plugins.now]\nstrftime_format = \"%Y|%%\"\n").unwrap();
        let plugin = NowPlugin::new(&config);
        let value = plugin.collect(&mut Clock::default()).await;
        let custom = value["custom"].as_str().unwrap();
        assert_eq!(custom.len(), 6);
        assert!(custom.ends_with("|%"), "custom = {custom}");
    }
}
