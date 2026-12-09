//! Contracts and result types for the saved-design file commands in `cmd/file_library.rs`:
//! `file.copy`, `file.move` and `file.trash`.
//!
//! The handlers read their parameters from the raw JSON, so each key here reads as its handler
//! reads it and fails with the handler's message. Whether the file exists, keeps a design
//! extension, or belongs to a design that is open stays the handler's to check. A key the handler
//! refuses when it is left out (`path`, `destination`) is optional in the type and required in
//! the schema, so that the handler's message, not the check's "is required", is what a caller
//! sees.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::check::whole;
use super::component_link::require;
use super::types::not_blank_pattern;

/// A design file's path as `cmd::file_library::arg` reads it: text with something in it, under
/// 4096 bytes, and no NUL character. `message` is that reader's own, for anything else, `null`
/// included. Whether the path keeps a supported design extension is the command's to refuse.
fn design_path<'de, D: Deserializer<'de>>(d: D, message: &str) -> Result<Option<String>, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) if !s.trim().is_empty() && s.len() < 4096 && !s.contains('\0') => Ok(Some(s)),
        _ => Err(D::Error::custom(whole(message))),
    }
}

fn path_required<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    design_path(d, "A valid path is required")
}

fn destination_required<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    design_path(d, "A valid destination is required")
}

fn from_required<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    design_path(d, "A valid from is required")
}

fn to_required<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    design_path(d, "A valid to is required")
}

/// The schema for those two keys: what a path looks like, not which files the command takes.
fn path_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "description": "A design file's path: text with something in it, under 4096 bytes (the schema's maxLength counts characters), and no NUL character. The command itself refuses a path that does not keep a supported design extension.",
        "type": "string",
        "minLength": 1,
        "maxLength": 4095,
        "pattern": not_blank_pattern()
    })
}

/// `serde(default)` makes schemars publish `"default": null` on a key; drop it from a key the
/// schema requires.
fn drop_default(schema: &mut Schema) {
    schema.remove("default");
}

/// A design-file move gives `path` and `destination`. A general move or rename gives `from` and
/// `to`. The type leaves every key out so the handler's own message is what a caller hears; the
/// schema records the two shapes.
fn transfer_shape(schema: &mut Schema) {
    schema.insert(
        "anyOf".into(),
        serde_json::json!([
            {"required": ["path", "destination"]},
            {"required": ["from", "to"]}
        ]),
    );
}

fn path_only_required(schema: &mut Schema) {
    require(schema, "path");
}

/// Copy or move a saved design file, as `file.copy` and `file.move` read their parameters. The
/// design that is open is not changed, and neither command makes an undo step.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = transfer_shape)]
pub struct FileTransferParams {
    // Optional in the type. The schema's `anyOf` asks for `path` and `destination`, or `from`
    // and `to`. A call that gives neither still reaches the handler, whose "A valid path is
    // required" is what the caller hears.
    /// The saved design file to copy or move, together with `destination`.
    #[serde(default, deserialize_with = "path_required")]
    #[schemars(schema_with = "path_schema", transform = drop_default)]
    pub path: Option<String>,
    /// Where to put that design file. Nothing is replaced: a call whose destination already
    /// exists is refused. Both ends must keep a supported design extension, and a design whose
    /// components or drawings link other files keeps those links pointing at the same originals
    /// in the new place.
    #[serde(default, deserialize_with = "destination_required")]
    #[schemars(schema_with = "path_schema", transform = drop_default)]
    pub destination: Option<String>,
    /// The file or folder to move, together with `to`. This is a rename on disk
    /// (`std::fs::rename`), not the design-file move: it does not rebase links and it does not
    /// require a design extension. Give this pair or `path` and `destination`, not both.
    #[serde(default, deserialize_with = "from_required")]
    #[schemars(schema_with = "general_path_schema", transform = drop_default)]
    pub from: Option<String>,
    /// The full path the file or folder named by `from` moves to. An existing destination is
    /// refused. Under an agent's scope the path must lie in a folder named with `--allow-path`.
    #[serde(default, deserialize_with = "to_required")]
    #[schemars(schema_with = "general_path_schema", transform = drop_default)]
    pub to: Option<String>,
}

fn general_path_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "description": "A file or folder path: text with something in it, under 4096 bytes, and no NUL character.",
        "type": "string",
        "minLength": 1,
        "maxLength": 4095,
        "pattern": not_blank_pattern()
    })
}

/// Move a saved design file to the system Trash, as `file.trash` reads its parameters. What is
/// open, and what its components link, is never trashed.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields, transform = path_only_required)]
pub struct FileTrashParams {
    // Optional in the type and required in the schema (`path_only_required`).
    /// The saved design file to move to the system Trash.
    #[serde(default, deserialize_with = "path_required")]
    #[schemars(schema_with = "path_schema", transform = drop_default)]
    pub path: Option<String>,
}

/// What `file.copy` and `file.move` return: the design file and where it is now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FileTransferResult {
    /// The design file that was copied or moved.
    pub path: String,
    /// Where that file is now. For a copy this is a second file with the same contents; for a
    /// move the original name is gone. A general move sets this to the same path as `to`.
    pub destination: String,
    /// Set for a general move (`from` and `to`): the path that was moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Set for a general move: the full destination path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Set when the check for link cycles reached its limit before it finished: the file is
    /// filed, and no cycle was found in the links checked. A move also names here each saved
    /// design, in the moved file's old folder or the folder above it, whose component link to
    /// the file is now missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

/// What `file.trash` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FileTrashResult {
    /// The design file that was moved to the system Trash.
    pub path: String,
    /// Always true. With an allowed folder the file is under that folder's `.trash`; otherwise a
    /// design file is in the system Trash. SolidCraft never deletes a design file for good.
    pub trashed: bool,
    /// Set when the file was moved into an allowed folder's `.trash`: the path that was trashed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Set with `from`: the full path inside `.trash`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// In the warn parameter-check mode: what the call's parameters got wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub param_warnings: Vec<String>,
}

#[cfg(test)]
#[path = "file_library_tests.rs"]
mod tests;
