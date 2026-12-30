//! What an add-on author builds against.
//!
//! An add-on is a crate for `wasm32-wasip2` with an `addon.toml` beside its
//! `Cargo.toml`. It implements [`AddOn`] for a type and passes the type to
//! [`export!`], which makes the crate a component of API level 0. The trait
//! uses the types of [`deployarr_core`] and of this crate, never a generated
//! binding type. [`host`] holds what an add-on can call.
//!
//! The SDK does these things before the author's code runs:
//!
//! - It answers `describe` from the manifest.
//! - It returns `unknown-kind` for a kind that the manifest does not declare.
//! - It parses every ID, name, and JSON document into its type.

mod add_on;
mod component;

pub use add_on::{
    ActionOutput, AddOn, Assignment, CallContext, ConfigScope, Diagnostic, Draft, Error, Event,
    ExpandContext, JobFailure, MarkedAssignment, Match, Note, Outcome, Severity,
};
pub use deployarr_addon_sdk_macros::export;
pub use {deployarr_core, serde_json};

/// The host's functions, as the WIT packages under `wit/` define them.
///
/// The host checks each call against the scope of the export that it runs. A
/// function panics outside a component, such as in a test on the host target.
pub mod host {
    pub use crate::bindings::deployarr::http::http;
    pub use crate::bindings::deployarr::jobs::jobs;
    pub use crate::bindings::deployarr::log::log;
    pub use crate::bindings::deployarr::settings::settings;
    pub use crate::bindings::deployarr::sql::sql;
    pub use crate::bindings::deployarr::store::store;
}

/// The bindings that `wit-bindgen` generates for API level 0.
mod bindings {
    wit_bindgen::generate!({
        path: "../../wit",
        world: "deployarr:addon/addon-level-0",
        generate_all,
        pub_export_macro: true,
        export_macro_name: "export_component",
        default_bindings_module: "::deployarr_addon_sdk::__private",
    });
}

/// What the code that [`export!`] generates names. It is not part of the API.
#[doc(hidden)]
pub mod __private {
    pub use crate::bindings::*;
    pub use crate::component::{Component, Declarations, Declared, check};
}

#[cfg(test)]
mod tests;
