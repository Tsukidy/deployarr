//! The `export!` macro of `deployarr-addon-sdk`, which re-exports it.
//!
//! A macro reads the manifest, and not a build script, so that an add-on needs
//! no build script of its own.

use std::fmt::{Display, Write};
use std::path::Path;

use deployarr_core::lookup::ResolverInput;
use deployarr_core::manifest::Manifest;
use proc_macro::TokenStream;

/// Exports the type that implements `AddOn` as the crate's component.
///
/// It reads `addon.toml` beside the crate's `Cargo.toml` when the crate
/// compiles, and a manifest that does not parse is a compile error. The
/// component's `describe` answer is the list of the manifest's kinds. A call
/// for any other kind returns `unknown-kind` before the type's code runs.
///
/// ```ignore
/// deployarr_addon_sdk::export!(MyAddOn);
/// ```
#[proc_macro]
pub fn export(add_on: TokenStream) -> TokenStream {
    let code = if add_on.is_empty() {
        Err("`export!` takes the type that implements `AddOn`".to_owned())
    } else {
        read_manifest().map(|manifest| implementation(&add_on.to_string(), &manifest))
    };
    code.unwrap_or_else(|error| format!("::core::compile_error!({error:?});"))
        .parse()
        .expect("the generated code is Rust")
}

fn read_manifest() -> Result<Manifest, String> {
    let folder = std::env::var_os("CARGO_MANIFEST_DIR").ok_or("cargo sets CARGO_MANIFEST_DIR")?;
    let path = Path::new(&folder).join("addon.toml");
    let error = |error: &dyn Display| format!("{}: {error}", path.display());
    let text = std::fs::read_to_string(&path).map_err(|e| error(&e))?;
    toml::from_str(&text).map_err(|e| error(&e))
}

/// The `Declared` implementation, and the exports of a WebAssembly build. A
/// host build has no exports, so an add-on is an ordinary workspace member
/// there and its tests run.
fn implementation(add_on: &str, manifest: &Manifest) -> String {
    let resolvers = manifest.resolvers.iter().map(|(id, resolver)| {
        let prompt = match &resolver.input {
            ResolverInput::Identity => None,
            ResolverInput::Prompt(prompt) => Some(prompt.as_str()),
        };
        format!("({:?}, {prompt:?})", id.as_str())
    });
    let id = manifest.id.as_str();
    let resolvers = list(resolvers);
    let steps = strings(manifest.step_kinds.keys());
    let join_kinds = strings(manifest.join_kinds.keys());
    let events = strings(&manifest.events);
    let jobs = strings(&manifest.jobs);
    let actions = strings(manifest.actions.keys());
    let importers = strings(manifest.importers.keys());
    // `include_bytes!` makes cargo compile the crate again when the manifest
    // changes.
    format!(
        r#"
        const _: &[u8] =
            ::core::include_bytes!(::core::concat!(::core::env!("CARGO_MANIFEST_DIR"), "/addon.toml"));

        impl ::deployarr_addon_sdk::__private::Declared for {add_on} {{
            const DECLARATIONS: ::deployarr_addon_sdk::__private::Declarations =
                ::deployarr_addon_sdk::__private::Declarations {{
                    id: {id:?},
                    resolvers: {resolvers},
                    steps: {steps},
                    join_kinds: {join_kinds},
                    events: {events},
                    jobs: {jobs},
                    actions: {actions},
                    importers: {importers},
                }};
        }}

        const _: () = ::deployarr_addon_sdk::__private::check::<{add_on}>();

        #[cfg(target_arch = "wasm32")]
        const _: () = {{
            type Component = ::deployarr_addon_sdk::__private::Component<{add_on}>;
            ::deployarr_addon_sdk::__private::export_component!(Component);
        }};
        "#
    )
}

fn strings(items: impl IntoIterator<Item = impl Display>) -> String {
    list(
        items
            .into_iter()
            .map(|item| format!("{:?}", item.to_string())),
    )
}

fn list(items: impl Iterator<Item = String>) -> String {
    let mut list = "&[".to_owned();
    for item in items {
        write!(list, "{item}, ").expect("a String takes any text");
    }
    list + "]"
}
