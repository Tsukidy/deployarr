//! The deployarr web UI, a Leptos app that `cargo xtask ui` builds for
//! `wasm32-unknown-unknown`. The server serves the built files.
//!
//! The app shows a shell with links to the screens, and the screen that the
//! page's path names. The Task sequences screen edits a sequence as JSON.

pub mod api;
pub mod editor;

use deployarr_core::save::{SaveAnswer, SequenceSummary};
use deployarr_core::sequence::TaskSequenceId;
use leptos::prelude::*;

use crate::editor::{ApiError, Shown};

/// A screen that the shell links to.
pub struct Screen {
    /// The link's text.
    pub name: &'static str,
    /// The path that the link opens.
    pub path: &'static str,
}

/// The path of the Task sequences screen.
pub const TASK_SEQUENCES: &str = "/task-sequences";

/// The screens that the shell links to, in the order it shows them.
pub const SCREENS: [Screen; 2] = [
    Screen {
        name: "Deployments",
        path: "/deployments",
    },
    Screen {
        name: "Task sequences",
        path: TASK_SEQUENCES,
    },
];

/// The shell, and the screen that the page's path names.
#[component]
pub fn App() -> impl IntoView {
    view! { <Page path=current_path()/> }
}

/// The page's path, such as `/task-sequences`. Outside a browser it is `/`.
fn current_path() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        location().pathname().unwrap_or_default()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        "/".to_owned()
    }
}

/// The shell, and the screen at `path`. A path that names no screen shows
/// the shell alone.
#[component]
pub fn Page(path: String) -> impl IntoView {
    let screen = (path == TASK_SEQUENCES).then(|| view! { <TaskSequences/> });
    view! {
        <Shell/>
        <main>{screen}</main>
    }
}

/// The product name and a link to each screen.
#[component]
pub fn Shell() -> impl IntoView {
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

/// The Task sequences screen: the list of sequences, and an editor that
/// opens a version as JSON, checks it as the server does, and saves it.
#[component]
pub fn TaskSequences() -> impl IntoView {
    // `None` until the list loads.
    let sequences = RwSignal::new(None::<Result<Vec<SequenceSummary>, ApiError>>);
    let text = RwSignal::new(String::new());
    // The server's answer to the last open or save.
    let server = RwSignal::new(None::<Result<SaveAnswer, ApiError>>);
    let findings = Memo::new(move |_| text.with(|text| editor::check_findings(text)));

    let reload = move || {
        api::spawn(async move {
            sequences.set(Some(api::list().await));
        });
    };
    reload();

    let open = move |id: TaskSequenceId, version: u32| {
        api::spawn(async move {
            match api::version(&id, version).await {
                Ok(json) => {
                    text.set(json);
                    server.set(None);
                }
                Err(error) => server.set(Some(Err(error))),
            }
        });
    };

    let save = move |_| {
        let json = text.get_untracked();
        api::spawn(async move {
            let answer = api::save(json).await;
            if matches!(answer, Ok(SaveAnswer::Saved { .. })) {
                reload();
            }
            server.set(Some(answer));
        });
    };

    let list = move || match sequences.get() {
        None => view! { <p>"Loading the task sequences."</p> }.into_any(),
        Some(Err(error)) => view! { <p class="error">{error.to_string()}</p> }.into_any(),
        Some(Ok(list)) if list.is_empty() => {
            view! { <p>"The server holds no task sequences."</p> }.into_any()
        }
        Some(Ok(list)) => view! {
            <ul class="sequences">
                {list
                    .into_iter()
                    .map(|summary| {
                        let SequenceSummary { id, name, latest_version } = summary;
                        let label = format!("{} {name}, version {latest_version}", id.as_str());
                        view! {
                            <li>
                                <button on:click=move |_| open(id.clone(), latest_version)>
                                    {label}
                                </button>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        }
        .into_any(),
    };

    view! {
        <h2>"Task sequences"</h2>
        <section class="sequence-list">{list}</section>
        <section class="sequence-editor">
            <textarea
                aria-label="Task sequence JSON"
                rows="30"
                cols="100"
                spellcheck="false"
                prop:value=move || text.get()
                on:input=move |event| text.set(event_target_value(&event))
            ></textarea>
            <h3>"Findings in this browser"</h3>
            {move || view! { <Findings findings=findings.get()/> }}
            <button on:click=save>"Save"</button>
            {move || server.get().map(|answer| view! { <ServerAnswer answer/> })}
        </section>
    }
}

/// A list of findings, each with its severity, path, and message.
#[component]
pub fn Findings(findings: Vec<Shown>) -> impl IntoView {
    if findings.is_empty() {
        return view! { <p class="findings">"No findings."</p> }.into_any();
    }
    view! {
        <ul class="findings">
            {findings
                .into_iter()
                .map(|finding| {
                    let severity = finding.severity_text();
                    view! {
                        <li class=severity>
                            {severity}" at "<code>{finding.path}</code>": "{finding.message}
                        </li>
                    }
                })
                .collect_view()}
        </ul>
    }
    .into_any()
}

/// The server's answer to a save, with its findings, or why the editor got
/// no answer.
#[component]
pub fn ServerAnswer(answer: Result<SaveAnswer, ApiError>) -> impl IntoView {
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            return view! { <p class="error">{error.to_string()}</p> }.into_any();
        }
    };
    let findings = editor::shown(&answer);
    let headline = match &answer {
        SaveAnswer::Saved { id, version, .. } => {
            format!("The server saved {} as version {version}.", id.as_str())
        }
        SaveAnswer::Refused { .. } => "The server refused the save, and stored nothing.".to_owned(),
        SaveAnswer::Unreadable(_) => {
            "The server could not read the JSON, and stored nothing.".to_owned()
        }
    };
    view! {
        <div class="server-answer">
            <h3>{headline}</h3>
            <Findings findings/>
        </div>
    }
    .into_any()
}

/// Mounts the app in the page's body. wasm-bindgen runs it when the page
/// loads the module.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    mount_to_body(App);
}

#[cfg(test)]
mod tests {
    use super::*;
    use deployarr_core::plan::Severity;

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

    #[test]
    fn the_task_sequences_path_shows_the_editor() {
        let html = view! { <Page path=TASK_SEQUENCES.to_owned()/> }.to_html();

        assert!(html.contains("<h2>Task sequences</h2>"), "{html}");
        assert!(html.contains("<textarea"), "{html}");
        assert!(html.contains(">Save</button>"), "{html}");

        let html = view! { <Page path="/deployments".to_owned()/> }.to_html();
        assert!(!html.contains("<textarea"), "{html}");
    }

    #[test]
    fn each_finding_shows_with_its_path() {
        let findings = vec![
            Shown {
                severity: Severity::Error,
                path: "root.children[0]".to_owned(),
                message: "a restart runs before the partition".to_owned(),
            },
            Shown {
                severity: Severity::Warning,
                path: "root.children[2]".to_owned(),
                message: "a warning".to_owned(),
            },
        ];

        let html = view! { <Findings findings/> }.to_html();

        assert!(html.contains("<code>root.children[0]</code>"), "{html}");
        assert!(
            html.contains("a restart runs before the partition"),
            "{html}"
        );
        assert!(html.contains(r#"<li class="warning">"#), "{html}");
    }

    #[test]
    fn a_refused_save_shows_the_server_s_findings() {
        let answer = editor::read_save(
            422,
            r#"{"refused": {"findings": [{
                "node": "00000000-0000-4000-8000-000000000003",
                "path": "root.children[1]",
                "severity": "error",
                "message": "the server holds no such image"
            }]}}"#,
        );

        let html = view! { <ServerAnswer answer/> }.to_html();

        assert!(html.contains("The server refused the save"), "{html}");
        assert!(html.contains("<code>root.children[1]</code>"), "{html}");
        assert!(html.contains("the server holds no such image"), "{html}");
    }
}
