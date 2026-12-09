//! Paths and the browser side of the optional same-origin server folder.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code, unused_imports))]

pub use solidcraft_web_folder::{
    ENDPOINT, MAX_LIST_BYTES, MAX_LISTING, PREFIX, endpoint, endpoint_trash, engine_path, link_path, parse, request_timeout_ms, save_condition,
    save_conflict, valid, valid_trash,
};
// The wasm app calls `request_timeout_ms` and `link_path`. These names are for the host tests.
#[cfg(not(target_arch = "wasm32"))]
pub use solidcraft_web_folder::{REQUEST_MIN_BYTES_PER_SECOND, REQUEST_TIMEOUT_BASE_MS, from_endpoint};

#[cfg(target_arch = "wasm32")]
#[path = "server_web.rs"]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::*;
