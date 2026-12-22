//! The deployarr web UI, a Leptos app that `cargo xtask ui` builds for
//! `wasm32-unknown-unknown`. The server serves the built files.
//!
//! The app shows a shell with links to the screens. The screens come in
//! later tickets.

use leptos::prelude::*;

/// A screen that the shell links to.
pub struct Screen {
    /// The link's text.
    pub name: &'static str,
    /// The path that the link opens.
    pub path: &'static str,
}

/// The screens that the shell links to, in the order it shows them.
pub const SCREENS: [Screen; 2] = [
    Screen {
        name: "Deployments",
        path: "/deployments",
    },
    Screen {
        name: "Task sequences",
        path: "/task-sequences",
    },
];

/// The shell: the product name and a link to each screen.
#[component]
pub fn App() -> impl IntoView {
    view! {
        <header>
            <h1>"deployarr"</h1>
            <nav>
                <ul>
                    {SCREENS
                        .iter()
                        .map(|screen| view! { <li><a href=screen.path>{screen.name}</a></li> })
                        .collect_view()}
                </ul>
            </nav>
        </header>
    }
}

/// Mounts the shell in the page's body. wasm-bindgen runs it when the page
/// loads the module.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    mount_to_body(App);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_links_to_deployments_and_task_sequences() {
        let html = view! { <App/> }.to_html();
        assert!(
            html.contains(r#"<a href="/deployments">Deployments</a>"#),
            "{html}"
        );
        assert!(
            html.contains(r#"<a href="/task-sequences">Task sequences</a>"#),
            "{html}"
        );
    }
}
