//! The five navigation preferences shared with the headless MCP server.
//!
//! The file is `/designs/.solidcraft-preferences.json` (the server folder's
//! `.solidcraft-preferences.json`). A fetch applies those keys over the browser's settings. A
//! change of any of them is written back. A refresh applies a newer file only when this tab has
//! not edited the keys since the fetch started and no write has been issued since then.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use std::cell::Cell;

use serde_json::{Map, Value, json};
use solidcraft_ui_egui::prefs::{BrowserScrollWheel, Prefs};

/// What a background fetch or write finished with.
pub enum Event {
    File(Vec<u8>),
    Missing,
    Failed(String),
    Put { sent: String, ok: bool },
}

thread_local! {
    static REFRESH: Cell<bool> = const { Cell::new(false) };
}

/// The tab became visible or focused: the next frame should re-read the shared file.
pub fn request_refresh() {
    REFRESH.set(true);
}

pub fn take_refresh() -> bool {
    REFRESH.replace(false)
}

fn wheel_name(mode: BrowserScrollWheel) -> &'static str {
    match mode {
        BrowserScrollWheel::Automatic => "automatic",
        BrowserScrollWheel::AlwaysZoom => "always_zoom",
        BrowserScrollWheel::AlwaysPan => "always_pan",
    }
}

fn shared_value(prefs: &Prefs) -> Value {
    json!({
        "browser_scroll_wheel": wheel_name(prefs.browser_scroll_wheel),
        "smooth_wheel_zoom": prefs.smooth_wheel_zoom,
        "wheel_zoom_speed": prefs.wheel_zoom_speed,
        "zoom_reverse": prefs.zoom_reverse,
        "zoom_to_cursor": prefs.zoom_to_cursor,
    })
}

/// Stable text of the five keys, for comparing one frame with the next.
pub fn canonical(prefs: &Prefs) -> String {
    serde_json::to_string(&shared_value(prefs)).unwrap_or_else(|_| "{}".to_string())
}

/// The file body written when one of the five keys changes.
pub fn file_bytes(prefs: &Prefs) -> Vec<u8> {
    let mut bytes = serde_json::to_vec_pretty(&shared_value(prefs)).unwrap_or_default();
    bytes.push(b'\n');
    bytes
}

fn accepted(key: &str, value: &Value) -> Option<Value> {
    match key {
        "zoom_to_cursor" | "smooth_wheel_zoom" | "zoom_reverse" => value.as_bool().map(|flag| json!(flag)),
        "browser_scroll_wheel" => match value.as_str() {
            Some(mode @ ("automatic" | "always_zoom" | "always_pan")) => Some(json!(mode)),
            _ => None,
        },
        "wheel_zoom_speed" => match value.as_f64() {
            Some(speed) if speed.is_finite() && (0.25..=4.0).contains(&speed) => Some(json!(speed)),
            _ => None,
        },
        _ => None,
    }
}

/// Valid shared keys from a file body. `None` when the body is not a JSON object. Invalid and
/// unknown keys are left out, so applying the object does not reset the rest.
pub fn patch_from_bytes(bytes: &[u8]) -> Option<Value> {
    let Value::Object(stored) = serde_json::from_slice::<Value>(bytes).ok()? else { return None };
    let mut patch = Map::new();
    for (key, value) in stored {
        if let Some(clean) = accepted(&key, &value) {
            patch.insert(key, clean);
        }
    }
    Some(Value::Object(patch))
}

/// Whether a settled fetch should be applied over the current settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchOutcome {
    Apply,
    Keep,
}

/// In-flight fetch/write bookkeeping. The first settled read sets the baseline; later reads apply
/// only when the keys are unchanged since that read started and no write has been issued since.
#[derive(Default)]
pub struct Sync {
    baseline: Option<String>,
    fetching: bool,
    fetch_snapshot: Option<String>,
    fetch_puts: u64,
    putting: Option<String>,
    puts: u64,
    want_refresh: bool,
    /// The first read failed. Do not fetch again every frame, and do not treat the unread file as
    /// missing: a later edit must not overwrite a file this tab never saw. Focus clears it.
    gave_up_fetch: bool,
    hold_until: f64,
}

impl Sync {
    pub fn note_refresh(&mut self) {
        self.want_refresh = true;
        self.gave_up_fetch = false;
    }

    pub fn wants_fetch(&self) -> bool {
        !self.fetching && self.putting.is_none() && (self.want_refresh || (self.baseline.is_none() && !self.gave_up_fetch))
    }

    pub fn begin_fetch(&mut self, snapshot: String) {
        self.fetching = true;
        self.want_refresh = false;
        self.fetch_snapshot = Some(snapshot);
        self.fetch_puts = self.puts;
    }

    /// A 404. The baseline stays, or becomes `current` when this was the first read, so a missing
    /// file is not created until one of the keys changes.
    pub fn finish_missing(&mut self, current: &str) {
        self.fetching = false;
        self.fetch_snapshot = None;
        if self.baseline.is_none() {
            self.baseline = Some(current.to_string());
        }
    }

    /// The read failed (not a 404). Leave the baseline unset when this was the first read.
    pub fn finish_failed(&mut self) {
        self.fetching = false;
        self.fetch_snapshot = None;
        if self.baseline.is_none() {
            self.gave_up_fetch = true;
        }
    }

    pub fn finish_fetch(&mut self, current: &str) -> FetchOutcome {
        self.fetching = false;
        let snapshot = self.fetch_snapshot.take();
        let stable = snapshot.as_deref() == Some(current) && self.fetch_puts == self.puts && self.putting.is_none();
        if stable {
            FetchOutcome::Apply
        } else {
            // The keys moved while the file was in flight. Remember the value the read started
            // from, so that edit is still written and the file is not treated as already saved.
            if self.baseline.is_none() {
                self.baseline = snapshot;
            }
            FetchOutcome::Keep
        }
    }

    pub fn applied(&mut self, current: String) {
        self.baseline = Some(current);
    }

    pub fn note_kept(&mut self, current: &str) {
        if self.baseline.is_none() {
            self.baseline = Some(current.to_string());
        }
    }

    pub fn should_put(&self, current: &str, time: f64) -> bool {
        self.baseline.as_deref().is_some_and(|base| base != current) && self.putting.as_deref() != Some(current) && time >= self.hold_until
    }

    pub fn begin_put(&mut self, current: String) {
        self.puts = self.puts.saturating_add(1);
        self.putting = Some(current);
    }

    pub fn finish_put(&mut self, sent: &str, ok: bool, time: f64) {
        let mine = self.putting.as_deref() == Some(sent);
        if mine {
            self.putting = None;
        }
        if !mine {
            return;
        }
        if ok {
            self.baseline = Some(sent.to_string());
        } else {
            self.hold_until = time + 2.0;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_keeps_only_valid_shared_keys() {
        let patch = patch_from_bytes(
            br#"{"zoom_to_cursor": true, "theme": "dark", "wheel_zoom_speed": 9, "browser_scroll_wheel": "automatic", "zoom_reverse": false}"#,
        )
        .expect("object");
        assert_eq!(patch["zoom_to_cursor"], json!(true));
        assert_eq!(patch["browser_scroll_wheel"], json!("automatic"));
        assert_eq!(patch["zoom_reverse"], json!(false));
        assert!(patch.get("theme").is_none());
        assert!(patch.get("wheel_zoom_speed").is_none());
        assert!(patch_from_bytes(b"[]").is_none());
        assert!(patch_from_bytes(b"not json").is_none());
    }

    #[test]
    fn canonical_names_the_five_keys() {
        let mut prefs = Prefs::default();
        prefs.zoom_to_cursor = true;
        prefs.browser_scroll_wheel = BrowserScrollWheel::AlwaysPan;
        prefs.smooth_wheel_zoom = false;
        prefs.zoom_reverse = true;
        prefs.wheel_zoom_speed = 2.5;
        let text = canonical(&prefs);
        assert!(text.contains("\"zoom_to_cursor\":true"), "{text}");
        assert!(text.contains("\"browser_scroll_wheel\":\"always_pan\""), "{text}");
        assert!(text.contains("\"smooth_wheel_zoom\":false"), "{text}");
        assert!(text.contains("\"zoom_reverse\":true"), "{text}");
        assert!(text.contains("wheel_zoom_speed"), "{text}");
        assert!(!text.contains("theme"), "{text}");
    }

    #[test]
    fn a_refresh_applies_only_when_the_keys_stayed_put() {
        let mut sync = Sync::default();
        assert!(sync.wants_fetch());
        sync.begin_fetch("local".into());
        assert!(!sync.wants_fetch());
        assert_eq!(sync.finish_fetch("local"), FetchOutcome::Apply);
        sync.applied("file".into());

        sync.note_refresh();
        assert!(sync.wants_fetch());
        sync.begin_fetch("file".into());
        sync.begin_put("edited".into());
        assert_eq!(sync.finish_fetch("file"), FetchOutcome::Keep, "a write started during the fetch wins");

        sync.finish_put("edited", true, 1.0);
        sync.note_refresh();
        sync.begin_fetch("edited".into());
        assert_eq!(sync.finish_fetch("edited"), FetchOutcome::Apply);

        sync.note_refresh();
        sync.begin_fetch("edited".into());
        assert_eq!(sync.finish_fetch("edited-by-hand"), FetchOutcome::Keep);
    }

    #[test]
    fn a_missing_file_does_not_write_until_a_key_changes() {
        let mut sync = Sync::default();
        sync.begin_fetch("local".into());
        sync.finish_missing("local");
        assert!(!sync.should_put("local", 0.0));
        assert!(sync.should_put("changed", 0.0));
        sync.begin_put("changed".into());
        assert!(!sync.should_put("changed", 0.0));
        sync.finish_put("changed", false, 3.0);
        assert!(!sync.should_put("changed", 4.0), "a failed write waits before trying again");
        assert!(sync.should_put("changed", 5.0));
    }

    #[test]
    fn an_edit_during_the_first_read_is_still_written_and_a_failed_read_is_not() {
        let mut sync = Sync::default();
        sync.begin_fetch("local".into());
        assert_eq!(sync.finish_fetch("edited"), FetchOutcome::Keep);
        assert!(sync.should_put("edited", 0.0), "the edit is not treated as already saved");
        assert!(!sync.should_put("local", 0.0));

        let mut failed = Sync::default();
        failed.begin_fetch("local".into());
        failed.finish_failed();
        assert!(!failed.wants_fetch(), "a failed read does not retry every frame");
        assert!(!failed.should_put("edited", 0.0), "an unread file is not overwritten");
        failed.note_refresh();
        assert!(failed.wants_fetch(), "focus tries the read again");
    }
}
