//! Path rules for the optional same-origin server folder.
//!
//! The library is pure and builds for the browser. The native endpoint in `main.rs` is the only
//! piece that touches the filesystem. Decode a path once, then validate it, so a second decode
//! cannot turn a rejected segment into `..`.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

/// Engine paths of designs kept in the server folder.
pub const PREFIX: &str = "/server/";
/// HTTP path nginx proxies to the folder endpoint. It stays at the origin root.
pub const ENDPOINT: &str = "/designs/";
/// Most names a listing will return.
pub const MAX_LISTING: usize = 10_000;
/// Largest JSON listing the browser will read.
pub const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;

/// Fixed part of every request's time limit, in milliseconds.
pub const REQUEST_TIMEOUT_BASE_MS: u32 = 60_000;
/// Slowest upload the limit still allows, in bytes per second.
pub const REQUEST_MIN_BYTES_PER_SECOND: u64 = 256 * 1024;

/// How long a browser request may run before it is aborted.
/// The base covers a round trip. The body adds the time to send it at the slowest rate.
/// A huge length saturates at [`u32::MAX`] instead of wrapping.
pub fn request_timeout_ms(body_len: usize) -> u32 {
    let upload = (body_len as u64).saturating_mul(1000) / REQUEST_MIN_BYTES_PER_SECOND;
    u32::try_from(upload).unwrap_or(u32::MAX).saturating_add(REQUEST_TIMEOUT_BASE_MS)
}

/// Relative names only. Reject empty and hidden segments, traversal, and characters a URL or a
/// platform path could treat specially. The check runs on the decoded name.
pub fn valid(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 2048
        && path.split('/').count() <= 32
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != ".." && segment.len() <= 255 && !segment.starts_with('.'))
        && !path.chars().any(|c| c.is_control() || matches!(c, '\\' | '%' | '?' | '#' | ':'))
}

/// The relative folder path inside an engine path, when it is one this folder accepts.
pub fn parse(path: &str) -> Option<&str> {
    path.strip_prefix(PREFIX).filter(|name| valid(name))
}

/// The engine path of a relative folder path.
pub fn engine_path(path: &str) -> Option<String> {
    valid(path).then(|| format!("{PREFIX}{path}"))
}

/// Percent-encode a relative path onto [`ENDPOINT`]. An empty path is the folder itself.
pub fn endpoint(path: &str) -> Option<String> {
    if !path.is_empty() && !valid(path) {
        return None;
    }
    encode_endpoint(path)
}

/// `.trash` itself, or a normal path under it. Only the first segment may be the hidden trash
/// name; every segment after it has to pass [`valid`]. `foo/.trash` and `.trash/.hidden` do not.
pub fn valid_trash(path: &str) -> bool {
    path == ".trash" || path.strip_prefix(".trash/").is_some_and(valid)
}

/// Percent-encode a trash path onto [`ENDPOINT`]. Listing and restoring use this. Writes do not.
pub fn endpoint_trash(path: &str) -> Option<String> {
    if valid_trash(path) { encode_endpoint(path) } else { None }
}

fn encode_endpoint(path: &str) -> Option<String> {
    let mut out = ENDPOINT.to_string();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    (out.len() <= 6144 + ENDPOINT.len()).then_some(out)
}

/// Decode one folder URL once. An encoded slash or backslash is rejected, so it cannot become a
/// separator after decoding. The caller decides which decoded names are acceptable.
fn decode_endpoint(value: &str) -> Option<String> {
    let encoded = value.strip_prefix(ENDPOINT)?;
    if encoded.len() > 6144 {
        return None;
    }
    let mut out = Vec::new();
    let mut bytes = encoded.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            let decoded = (high * 16 + low) as u8;
            if decoded == b'/' || decoded == b'\\' {
                return None;
            }
            out.push(decoded);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

/// Decode one folder URL once, then validate it.
pub fn from_endpoint(value: &str) -> Option<String> {
    decode_endpoint(value).filter(|path| valid(path))
}

/// [`from_endpoint`], and also a path whose first segment is `.trash`.
pub fn from_endpoint_trash(value: &str) -> Option<String> {
    decode_endpoint(value).filter(|path| valid(path) || valid_trash(path))
}

/// The leaf name of a trash collision: `part.sc` becomes `part.deleted-<stamp>.sc`, a folder or a
/// name with no extension becomes `Name.deleted-<stamp>`, and the next free name adds `-2`, `-3`.
pub fn trash_leaf(name: &str, stamp: &str, n: u32, directory: bool) -> String {
    let suffix = if n <= 1 { format!("deleted-{stamp}") } else { format!("deleted-{stamp}-{n}") };
    if directory {
        return format!("{name}.{suffix}");
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => format!("{}.{suffix}.{}", &name[..dot], &name[dot + 1..]),
        _ => format!("{name}.{suffix}"),
    }
}

/// The first free trash leaf. `taken` reports a name that is already there, including a dangling link.
pub fn choose_trash_leaf(name: &str, directory: bool, stamp: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    if !taken(name) {
        return Some(name.to_string());
    }
    for n in 1..10_000u32 {
        let candidate = trash_leaf(name, stamp, n, directory);
        if !taken(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// `YYYYMMDDTHHMMSSZ` in UTC, with no separators.
pub fn utc_stamp() -> String {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let time = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z", time / 3600, (time % 3600) / 60, time % 60)
}

/// Howard Hinnant's `civil_from_days`. `days` counts from 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut year = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (i32::try_from(year).unwrap_or(1970), month as u32, day as u32)
}

/// A failed precondition on an interactive save is the only answer that offers overwrite.
pub fn save_conflict(status: u16, interactive: bool) -> bool {
    interactive && status == 412
}

/// `If-Match` the opened version. A new target uses `If-None-Match: *`. An explicit overwrite
/// sends neither, so the next save replaces the file the question named.
pub fn save_condition(tag: Option<&str>, overwrite: bool) -> Option<(&'static str, &str)> {
    if overwrite { None } else { Some(tag.map_or(("If-None-Match", "*"), |tag| ("If-Match", tag))) }
}

/// A root-relative `/designs/…` URL, or the same path on this exact origin, opens in place.
/// A different host, including one written as `https://this-origin@other-host/…`, does not.
pub fn link_path(value: &str, origin: &str) -> Option<String> {
    from_endpoint(value).or_else(|| value.strip_prefix(origin).and_then(from_endpoint))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn paths_round_trip_and_reject_traversal() {
        let path = "Converted/part 1.sc";
        let engine = engine_path(path).unwrap();
        assert_eq!(engine, "/server/Converted/part 1.sc");
        assert_eq!(parse(&engine), Some(path));
        let url = endpoint(path).unwrap();
        assert_eq!(url, "/designs/Converted/part%201.sc");
        assert_eq!(from_endpoint(&url).as_deref(), Some(path));
        assert_eq!(endpoint("").as_deref(), Some("/designs/"));
        assert!(valid("legacy.solidcraft"));
        assert_eq!(from_endpoint("/designs/legacy.solidcraft").as_deref(), Some("legacy.solidcraft"));

        for bad in ["../x", "/x", "a/../x", "a\\x", "a//x", "a/%2e%2e/x", "a?x", "a#x", "a:x", ".hidden", "a/.", "a/", "a/\0x", ""] {
            assert!(!valid(bad), "{bad:?}");
            assert!(engine_path(bad).is_none(), "{bad:?}");
        }
        for bad in [
            "/designs/%2e%2e/x",
            "/designs/a%2Fx",
            "/designs/%252e%252e/x",
            "/designs/a%5Cx",
            "//designs/x",
            "/designs/a?x",
            "/designs/%00x",
            "/other/a.sc",
        ] {
            assert!(from_endpoint(bad).is_none(), "{bad}");
        }
        assert!(!valid(&"x".repeat(256)));
        assert!(valid(&"x".repeat(255)));
        assert!(!valid(&["a"; 33].join("/")));
        assert!(valid(&["a"; 32].join("/")));
        assert!(from_endpoint(&format!("/designs/{}", "a".repeat(6145))).is_none());
    }

    #[test]
    fn trash_paths_accept_only_a_leading_trash_segment() {
        assert!(valid_trash(".trash"));
        assert!(valid_trash(".trash/Parts/part.sc"));
        assert!(!valid(".trash"));
        assert!(!valid(".trash/Parts/part.sc"));
        for bad in [".trash/.hidden", ".trash/../x", "foo/.trash", ".trash/", ".trash/.", ".trash/a/../b", ""] {
            assert!(!valid_trash(bad), "{bad}");
        }
        let url = endpoint_trash(".trash/Parts/part 1.sc").unwrap();
        assert_eq!(url, "/designs/.trash/Parts/part%201.sc");
        assert_eq!(from_endpoint_trash(&url).as_deref(), Some(".trash/Parts/part 1.sc"));
        assert_eq!(from_endpoint_trash("/designs/.trash").as_deref(), Some(".trash"));
        assert!(from_endpoint("/designs/.trash").is_none());
        assert!(from_endpoint("/designs/.trash/Parts/part.sc").is_none());
        assert!(endpoint(".trash").is_none());
        assert!(from_endpoint_trash("/designs/.trash/%2e%2e/x").is_none());
        assert!(from_endpoint_trash("/designs/.trash/a%2Fx").is_none());
        assert!(endpoint_trash(".trash/.secret").is_none());
    }

    #[test]
    fn trash_names_keep_the_extension_and_skip_taken_names() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(10_957), (2000, 1, 1));
        let stamp = "20261208T201500Z";
        assert_eq!(trash_leaf("part.sc", stamp, 1, false), "part.deleted-20261208T201500Z.sc");
        assert_eq!(trash_leaf("a.b.sc", stamp, 1, false), "a.b.deleted-20261208T201500Z.sc");
        assert_eq!(trash_leaf(".gitignore", stamp, 1, false), ".gitignore.deleted-20261208T201500Z");
        assert_eq!(trash_leaf("my.folder", stamp, 1, true), "my.folder.deleted-20261208T201500Z");
        assert_eq!(trash_leaf("part.sc", stamp, 2, false), "part.deleted-20261208T201500Z-2.sc");
        assert_eq!(choose_trash_leaf("part.sc", false, stamp, |_| false).as_deref(), Some("part.sc"));
        let taken = |name: &str| name == "part.sc" || name == "part.deleted-20261208T201500Z.sc";
        assert_eq!(choose_trash_leaf("part.sc", false, stamp, taken).as_deref(), Some("part.deleted-20261208T201500Z-2.sc"));
        let now = utc_stamp();
        assert_eq!(now.len(), 16, "{now}");
        assert!(now.ends_with('Z') && now.as_bytes().get(8) == Some(&b'T'), "{now}");
    }

    #[test]
    fn links_stay_on_this_origin() {
        assert_eq!(link_path("/designs/a.sc", "https://solidcraft.io").as_deref(), Some("a.sc"));
        assert_eq!(link_path("https://solidcraft.io/designs/a.sc", "https://solidcraft.io").as_deref(), Some("a.sc"));
        assert!(link_path("https://other.example/designs/a.sc", "https://solidcraft.io").is_none());
        assert!(link_path("https://solidcraft.io@other.example/designs/a.sc", "https://solidcraft.io").is_none());
        assert!(link_path("/elsewhere/part.sc", "https://solidcraft.io").is_none());
    }

    #[test]
    fn request_timeout_grows_with_the_body_and_never_overflows() {
        assert_eq!(request_timeout_ms(0), REQUEST_TIMEOUT_BASE_MS);
        let largest = request_timeout_ms(256 * 1024 * 1024);
        assert_eq!(largest, REQUEST_TIMEOUT_BASE_MS + 1_024_000);
        assert!(largest > request_timeout_ms(1024 * 1024));
        assert_eq!(request_timeout_ms(usize::MAX), u32::MAX);
    }

    #[test]
    fn saves_require_the_opened_version_or_an_explicit_overwrite() {
        assert_eq!(save_condition(None, false), Some(("If-None-Match", "*")));
        assert_eq!(save_condition(Some("\"first\""), false), Some(("If-Match", "\"first\"")));
        assert_eq!(save_condition(Some("\"first\""), true), None);
        assert_eq!(save_condition(None, true), None);
        assert!(save_conflict(412, true));
        assert!(!save_conflict(412, false), "a save with nobody waiting does not open a question");
        for status in [200, 201, 204, 401, 403, 404, 409, 413, 500] {
            assert!(!save_conflict(status, true));
        }
    }
}
