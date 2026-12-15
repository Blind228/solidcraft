//! Headless navigation preferences shared with the web app.
//!
//! The file is `.solidcraft-preferences.json` at the last `--allow-path` root. The recovery folder
//! and this server's scratch folder are not that root. The web app reads and writes the same file
//! through the server folder. Only the five navigation keys are stored; anything else in the file
//! is ignored on read and dropped on write.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use solidcraft_engine::io::vfs;

/// File name at the allow-path root. The folder server and the web app use this same name.
pub const FILE_NAME: &str = ".solidcraft-preferences.json";

const KEYS: &[&str] = &["zoom_to_cursor", "browser_scroll_wheel", "smooth_wheel_zoom", "zoom_reverse", "wheel_zoom_speed"];

const MAX_BYTES: u64 = 64 * 1024;

/// Read or set the shared navigation preferences. No allow-path (headless with nowhere to put the
/// file) keeps the desktop-app error, including for a key this tool would refuse.
pub fn headless(args: &Map<String, Value>) -> Result<Value, String> {
    let Some(root) = allow_root() else {
        return Err("preferences: needs the desktop app (headless has no preferences window)".into());
    };
    if let Some(key) = args.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(format!("preferences: `{key}` cannot be read or set while headless; the shared navigation preferences are {}", KEYS.join(", ")));
    }
    let path = root.join(FILE_NAME);
    let mut values = read_values(&path)?;
    if args.is_empty() {
        return Ok(Value::Object(values));
    }
    for (key, value) in args {
        values.insert(key.clone(), validate(key, value)?);
    }
    write_values(&root, &path, &values)?;
    Ok(Value::Object(values))
}

fn defaults() -> Map<String, Value> {
    Map::from_iter([
        ("browser_scroll_wheel".to_string(), json!("always_zoom")),
        ("smooth_wheel_zoom".to_string(), json!(true)),
        ("wheel_zoom_speed".to_string(), json!(1.0)),
        ("zoom_reverse".to_string(), json!(false)),
        ("zoom_to_cursor".to_string(), json!(false)),
    ])
}

fn allow_root() -> Option<PathBuf> {
    let scope = vfs::current_scope()?;
    let recovery = solidcraft_engine::recovery::default_dir();
    let scratch = crate::scratch_dir_cached();
    scope.roots().iter().rev().find(|root| !same_dir(root, recovery.as_deref()) && !same_dir(root, scratch.as_deref())).cloned()
}

fn same_dir(root: &Path, known: Option<&Path>) -> bool {
    let Some(known) = known else { return false };
    if root == known {
        return true;
    }
    match (std::fs::canonicalize(root), std::fs::canonicalize(known)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn read_values(path: &Path) -> Result<Map<String, Value>, String> {
    let mut values = defaults();
    if !exists_as_file(path)? {
        return Ok(values);
    }
    let text = std::fs::read_to_string(path).map_err(|error| format!("preferences: {error}"))?;
    let Ok(Value::Object(stored)) = serde_json::from_str::<Value>(&text) else {
        return Ok(values);
    };
    for (key, value) in stored {
        if KEYS.contains(&key.as_str())
            && let Ok(clean) = validate(&key, &value)
        {
            values.insert(key, clean);
        }
    }
    Ok(values)
}

/// `Ok(false)` when the file is absent. A symlink is refused rather than followed.
fn exists_as_file(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("preferences: {error}")),
        Ok(meta) if meta.file_type().is_symlink() => Err("preferences: .solidcraft-preferences.json is a symlink and is not used".into()),
        Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES => Ok(true),
        Ok(meta) if meta.is_file() => Err("preferences: .solidcraft-preferences.json is too large".into()),
        Ok(_) => Err("preferences: .solidcraft-preferences.json is not a file".into()),
    }
}

fn validate(key: &str, value: &Value) -> Result<Value, String> {
    match key {
        "zoom_to_cursor" | "smooth_wheel_zoom" | "zoom_reverse" => {
            value.as_bool().map(|flag| json!(flag)).ok_or_else(|| format!("preferences: `{key}` must be a boolean"))
        }
        "browser_scroll_wheel" => match value.as_str() {
            Some(mode @ ("automatic" | "always_zoom" | "always_pan")) => Ok(json!(mode)),
            _ => Err("preferences: `browser_scroll_wheel` must be automatic, always_zoom or always_pan".into()),
        },
        "wheel_zoom_speed" => match value.as_f64() {
            Some(speed) if speed.is_finite() && (0.25..=4.0).contains(&speed) => Ok(json!(speed)),
            _ => Err("`wheel_zoom_speed` must be 0.25…4".into()),
        },
        _ => Err(format!("preferences: `{key}` cannot be read or set while headless; the shared navigation preferences are {}", KEYS.join(", "))),
    }
}

fn write_values(root: &Path, path: &Path, values: &Map<String, Value>) -> Result<(), String> {
    exists_as_file(path)?;
    vfs::check_new(&path.to_string_lossy()).map_err(|error| format!("preferences: {error}"))?;
    let temp = root.join(format!(".solidcraft-preferences.{}.tmp", std::process::id()));
    vfs::check_new(&temp.to_string_lossy()).map_err(|error| format!("preferences: {error}"))?;
    match std::fs::symlink_metadata(&temp) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            std::fs::remove_file(&temp).map_err(|error| format!("preferences: {error}"))?;
        }
        Ok(_) => return Err("preferences: the temporary preferences file is not a regular file".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("preferences: {error}")),
    }
    let body = serde_json::to_vec_pretty(values).map_err(|error| format!("preferences: {error}"))?;
    let wrote = (|| -> std::io::Result<()> {
        {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
            file.write_all(&body)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
        }
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    wrote.map_err(|error| format!("preferences: {error}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{Headless, Server};

    fn server_at(dir: &Path) -> Server {
        let scope = vfs::PathScope::new([dir.to_path_buf()]);
        Server::new(Box::new(Headless::default())).with_path_scope(Some(scope))
    }

    fn call(server: &mut Server, args: Value) -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "preferences", "arguments": args}}).to_string();
        serde_json::from_str(&server.handle_line(&line).expect("reply")).unwrap()
    }

    fn ok(server: &mut Server, args: Value) -> Value {
        let reply = call(server, args);
        assert_ne!(reply["result"]["isError"], json!(true), "{reply}");
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn err_text(server: &mut Server, args: Value) -> String {
        let reply = call(server, args);
        assert_eq!(reply["result"]["isError"], json!(true), "{reply}");
        reply["result"]["content"][0]["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn missing_file_reads_fork_defaults_and_a_set_writes_only_the_shared_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server_at(dir.path());
        let read = ok(&mut server, json!({}));
        assert_eq!(read["zoom_to_cursor"], json!(false));
        assert_eq!(read["browser_scroll_wheel"], json!("always_zoom"));
        assert_eq!(read["smooth_wheel_zoom"], json!(true));
        assert_eq!(read["zoom_reverse"], json!(false));
        assert_eq!(read["wheel_zoom_speed"].as_f64(), Some(1.0));
        assert_eq!(read.as_object().map(|object| object.len()), Some(KEYS.len()));
        assert!(!dir.path().join(FILE_NAME).exists(), "a read does not create the file");

        let set = ok(&mut server, json!({"zoom_to_cursor": true, "wheel_zoom_speed": 2}));
        assert_eq!(set["zoom_to_cursor"], json!(true));
        assert_eq!(set["wheel_zoom_speed"].as_f64(), Some(2.0));
        assert_eq!(set["browser_scroll_wheel"], json!("always_zoom"));
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert!(text.contains("\"zoom_to_cursor\": true"), "{text}");
        assert!(!text.contains("theme"), "{text}");
        assert_eq!(ok(&mut server, json!({}))["zoom_to_cursor"], json!(true));
    }

    #[test]
    fn an_invalid_value_is_refused_and_a_stored_invalid_value_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            r#"{"zoom_to_cursor": true, "theme": "dark", "wheel_zoom_speed": "nope", "browser_scroll_wheel": "always_pan", "extra": 1}"#,
        )
        .unwrap();
        let mut server = server_at(dir.path());
        let read = ok(&mut server, json!({}));
        assert_eq!(read["zoom_to_cursor"], json!(true));
        assert_eq!(read["browser_scroll_wheel"], json!("always_pan"));
        assert_eq!(read["wheel_zoom_speed"].as_f64(), Some(1.0), "an invalid stored speed uses the default");
        assert!(read.get("theme").is_none() && read.get("extra").is_none(), "{read}");

        let before = std::fs::read_to_string(&path).unwrap();
        let refused = err_text(&mut server, json!({"wheel_zoom_speed": 9}));
        assert!(refused.contains("0.25"), "{refused}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "a refused set does not write");
        assert_eq!(ok(&mut server, json!({}))["wheel_zoom_speed"].as_f64(), Some(1.0));

        let bad_mode = err_text(&mut server, json!({"browser_scroll_wheel": "spin"}));
        assert!(bad_mode.contains("automatic"), "{bad_mode}");
        let bad_flag = err_text(&mut server, json!({"zoom_to_cursor": "yes"}));
        assert!(bad_flag.contains("boolean"), "{bad_flag}");
    }

    #[test]
    fn a_key_outside_the_shared_set_is_refused_and_no_allow_path_still_needs_the_desktop_app() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = server_at(dir.path());
        let text = err_text(&mut server, json!({"theme": "dark"}));
        assert!(text.contains("zoom_to_cursor") && text.contains("browser_scroll_wheel"), "{text}");
        assert!(text.contains("smooth_wheel_zoom") && text.contains("zoom_reverse") && text.contains("wheel_zoom_speed"), "{text}");
        assert!(!text.contains("needs the desktop app"), "{text}");
        assert!(!dir.path().join(FILE_NAME).exists());

        let mut bare = Server::new(Box::new(Headless::default()));
        let text = err_text(&mut bare, json!({"theme": "dark"}));
        assert!(text.contains("needs the desktop app"), "{text}");

        let mut scoped = Server::new(Box::new(Headless::default())).with_path_scope(Some(crate::agent_scope(std::iter::empty())));
        let text = err_text(&mut scoped, json!({}));
        assert!(text.contains("needs the desktop app"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.json");
        std::fs::write(&target, "{\"zoom_to_cursor\": true}").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(FILE_NAME)).unwrap();
        let mut server = server_at(dir.path());
        let text = err_text(&mut server, json!({}));
        assert!(text.contains("symlink"), "{text}");
        let text = err_text(&mut server, json!({"zoom_reverse": true}));
        assert!(text.contains("symlink"), "{text}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"zoom_to_cursor\": true}");
    }
}
