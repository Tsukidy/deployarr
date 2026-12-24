//! The deployarr web UI, a Leptos app that `cargo xtask ui` builds for
//! `wasm32-unknown-unknown`. The server serves the built files.
//!
//! The app shows a shell with links to the screens, and the screen that the
//! page's path names. The Deployments screen follows each deployment live,
//! and the Task sequences screen edits a sequence as JSON.

pub mod api;
pub mod deployments;
pub mod editor;
pub mod monitor;

use deployarr_core::save::{CheckInputs, SaveAnswer, SequenceSummary};
use deployarr_core::sequence::TaskSequenceId;
use leptos::prelude::*;

use crate::deployments::{Deployment, Deployments};
use crate::editor::{ApiError, BrowserCheck, Shown};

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
        path: monitor::DEPLOYMENTS,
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

/// The shell, and the screen at `path`. A trailing `/` names the same
/// screen. `/deployments/<id>` names the page of a deployment. A path that
/// names no screen shows the shell alone.
#[component]
pub fn Page(path: String) -> impl IntoView {
    let screen = match path.trim_end_matches('/') {
        TASK_SEQUENCES => Some(view! { <TaskSequences/> }.into_any()),
        monitor::DEPLOYMENTS => Some(view! { <Deployments/> }.into_any()),
        _ => monitor::page_deployment(&path).map(|id| view! { <Deployment id/> }.into_any()),
    };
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

/// The Task sequences screen's state, and the requests that change it.
///
/// Each open and each save takes a number. An answer changes the editor
/// only while its number is the latest, so a late answer never replaces
/// what a later click asked for.
#[derive(Clone, Copy)]
struct SequenceEditor {
    /// `None` until the list loads.
    sequences: RwSignal<Option<Result<Vec<SequenceSummary>, ApiError>>>,
    /// The save check's inputs from the server. `None` until they load.
    inputs: RwSignal<Option<Result<CheckInputs, ApiError>>>,
    /// The text in the editor.
    text: RwSignal<String>,
    /// The text as the last open or save left it.
    kept: RwSignal<String>,
    /// The server's answer to the last open or save.
    server: RwSignal<Option<Result<SaveAnswer, ApiError>>>,
    /// Whether a save waits for its answer.
    saving: RwSignal<bool>,
    /// The number of the latest open or save.
    latest: StoredValue<u64>,
}

impl SequenceEditor {
    fn new() -> Self {
        Self {
            sequences: RwSignal::new(None),
            inputs: RwSignal::new(None),
            text: RwSignal::new(String::new()),
            kept: RwSignal::new(String::new()),
            server: RwSignal::new(None),
            saving: RwSignal::new(false),
            latest: StoredValue::new(0),
        }
    }

    fn next_request(self) -> u64 {
        self.latest.update_value(|latest| *latest += 1);
        self.latest.get_value()
    }

    fn is_latest(self, request: u64) -> bool {
        self.latest.get_value() == request
    }

    /// Whether the text differs from the one that the last open or save
    /// left.
    fn has_unsaved_edits(self) -> bool {
        self.text
            .with_untracked(|text| self.kept.with_untracked(|kept| text != kept))
    }

    fn reload(self) {
        api::spawn(async move {
            self.sequences.set(Some(api::list().await));
        });
    }

    fn load_inputs(self) {
        api::spawn(async move {
            self.inputs.set(Some(api::check_inputs().await));
        });
    }

    fn open(self, id: TaskSequenceId, version: u32) {
        let request = self.next_request();
        api::spawn(async move {
            let answer = api::version(&id, version).await;
            self.opened(request, answer);
        });
    }

    fn opened(self, request: u64, answer: Result<String, ApiError>) {
        if !self.is_latest(request) {
            return;
        }
        match answer {
            Ok(json) => {
                self.text.set(json.clone());
                self.kept.set(json);
                self.server.set(None);
            }
            Err(error) => self.server.set(Some(Err(error))),
        }
    }

    /// Posts the text, unless a save already waits for its answer.
    fn save(self) {
        if self.saving.get_untracked() {
            return;
        }
        self.saving.set(true);
        let json = self.text.get_untracked();
        let request = self.next_request();
        api::spawn(async move {
            let answer = api::save(json.clone()).await;
            self.saved(request, json, answer);
        });
    }

    fn saved(self, request: u64, json: String, answer: Result<SaveAnswer, ApiError>) {
        self.saving.set(false);
        let stored = matches!(answer, Ok(SaveAnswer::Saved { .. }));
        if stored {
            self.reload();
        }
        if !self.is_latest(request) {
            return;
        }
        if stored {
            self.kept.set(json);
        }
        self.server.set(Some(answer));
    }
}

/// Asks the user whether an open may discard the edits in the editor.
fn confirm_discard() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        window()
            .confirm_with_message("Discard the edits that are not saved?")
            .unwrap_or(false)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

/// The Task sequences screen: the list of sequences, and an editor that
/// opens a version as JSON, checks it as the server does, and saves it.
#[component]
pub fn TaskSequences() -> impl IntoView {
    let editor = SequenceEditor::new();
    let text = editor.text;
    let inputs = editor.inputs;
    let check = Memo::new(move |_| {
        text.with(|text| inputs.with(|inputs| editor::browser_check(text, inputs.as_ref())))
    });
    editor.load_inputs();
    editor.reload();

    let open = move |id: TaskSequenceId, version: u32| {
        if editor.has_unsaved_edits() && !confirm_discard() {
            return;
        }
        editor.open(id, version);
    };

    let list = move || match editor.sequences.get() {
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
            {move || view! { <BrowserFindings check=check.get()/> }}
            <button on:click=move |_| editor.save() disabled=move || editor.saving.get()>
                "Save"
            </button>
            {move || editor.server.get().map(|answer| view! { <ServerAnswer answer/> })}
        </section>
    }
}

/// The findings of the check in the browser, or why the browser does not
/// check. Save stays on either way, because the server checks every save.
#[component]
pub fn BrowserFindings(check: BrowserCheck) -> impl IntoView {
    match check {
        BrowserCheck::Loading => view! {
            <p class="findings">
                "The browser does not check yet, because the server's save check inputs have not loaded."
            </p>
        }
        .into_any(),
        BrowserCheck::Unavailable(error) => view! {
            <p class="error">
                "The browser cannot check, because the server's save check inputs did not load: "
                {error.to_string()}
            </p>
        }
        .into_any(),
        BrowserCheck::Findings(findings) => view! { <Findings findings/> }.into_any(),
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
    use crate::api::fake;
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

        let html = view! { <Page path="/task-sequences/".to_owned()/> }.to_html();
        assert!(html.contains("<textarea"), "{html}");

        let html = view! { <Page path="/deployments".to_owned()/> }.to_html();
        assert!(!html.contains("<textarea"), "{html}");
    }

    const LIST: &str = r#"[{ "id": "W11", "name": "Windows 11", "latest_version": 1 }]"#;
    const SAVED: &str = r#"{"saved": {"id": "W11", "version": 2, "findings": []}}"#;

    fn w11() -> TaskSequenceId {
        editor::read_list(200, LIST).unwrap().remove(0).id
    }

    #[test]
    fn the_screen_lists_opens_and_saves_through_the_admin_api() {
        let owner = Owner::new();
        owner.with(|| {
            let screen = SequenceEditor::new();
            let version_url = editor::version_url(&w11(), 1);
            fake::answer("GET", editor::SEQUENCES_URL, 200, LIST);
            fake::answer("GET", &version_url, 200, editor::tests::SEQUENCE);

            screen.reload();
            let list = screen.sequences.get_untracked().unwrap().unwrap();
            assert_eq!(list[0].latest_version, 1);

            screen.open(w11(), 1);
            let opened = screen.text.get_untracked();
            assert_eq!(
                opened,
                editor::read_version(200, editor::tests::SEQUENCE).unwrap()
            );
            assert!(!screen.has_unsaved_edits());

            let edited = opened.replace("\"Windows 11\"", "\"Windows 11 Pro\"");
            screen.text.set(edited.clone());
            assert!(screen.has_unsaved_edits());

            fake::answer("POST", editor::SEQUENCES_URL, 201, SAVED);
            fake::answer("GET", editor::SEQUENCES_URL, 200, LIST);
            screen.save();

            assert_eq!(fake::posted(), [edited]);
            assert!(matches!(
                screen.server.get_untracked(),
                Some(Ok(SaveAnswer::Saved { version: 2, .. }))
            ));
            assert!(!screen.saving.get_untracked());
            assert!(!screen.has_unsaved_edits());
        });
    }

    #[test]
    fn a_failed_open_keeps_the_text_and_shows_the_error() {
        let owner = Owner::new();
        owner.with(|| {
            let screen = SequenceEditor::new();
            screen.text.set("{ edits".to_owned());
            fake::answer("GET", &editor::version_url(&w11(), 1), 404, "");

            screen.open(w11(), 1);

            assert_eq!(screen.text.get_untracked(), "{ edits");
            assert_eq!(
                screen.server.get_untracked(),
                Some(Err(ApiError::new("the server answered 404")))
            );
        });
    }

    #[test]
    fn a_late_answer_does_not_replace_a_later_click() {
        let owner = Owner::new();
        owner.with(|| {
            let screen = SequenceEditor::new();
            let first = screen.next_request();
            let second = screen.next_request();

            screen.opened(second, Ok("B".to_owned()));
            screen.opened(first, Ok("A".to_owned()));
            assert_eq!(screen.text.get_untracked(), "B");

            screen.saving.set(true);
            let save = screen.next_request();
            let open = screen.next_request();
            screen.opened(open, Ok("C".to_owned()));
            fake::answer("GET", editor::SEQUENCES_URL, 200, LIST);
            screen.saved(save, "B".to_owned(), editor::read_save(201, SAVED));

            assert_eq!(screen.text.get_untracked(), "C");
            assert_eq!(screen.server.get_untracked(), None);
            assert!(!screen.saving.get_untracked());
            assert!(!screen.has_unsaved_edits());
        });
    }

    #[test]
    fn a_save_that_waits_for_its_answer_blocks_another() {
        let owner = Owner::new();
        owner.with(|| {
            let screen = SequenceEditor::new();
            screen.text.set("{}".to_owned());
            screen.saving.set(true);

            screen.save();

            assert_eq!(fake::posted(), Vec::<String>::new());
        });
    }

    const INPUTS: &str = r#"{"catalog": {}, "images": {}, "readiness": READINESS}"#;

    fn inputs_body() -> String {
        INPUTS.replace(
            "READINESS",
            &serde_json::to_string(&CheckInputs::default().readiness).unwrap(),
        )
    }

    #[test]
    fn the_screen_loads_the_check_inputs_from_the_admin_api() {
        let owner = Owner::new();
        owner.with(|| {
            let screen = SequenceEditor::new();
            assert_eq!(screen.inputs.get_untracked(), None);
            fake::answer("GET", editor::CHECK_INPUTS_URL, 200, &inputs_body());

            screen.load_inputs();

            assert_eq!(
                screen.inputs.get_untracked(),
                Some(Ok(CheckInputs::default()))
            );

            fake::answer("GET", editor::CHECK_INPUTS_URL, 500, "");
            screen.load_inputs();
            assert_eq!(
                screen.inputs.get_untracked(),
                Some(Err(ApiError::new("the server answered 500")))
            );
        });
    }

    #[test]
    fn the_browser_lists_no_findings_until_the_inputs_load() {
        let html = view! { <BrowserFindings check=BrowserCheck::Loading/> }.to_html();

        assert!(html.contains("The browser does not check yet"), "{html}");
        assert!(!html.contains("No findings."), "{html}");
        assert!(!html.contains("<ul"), "{html}");

        // A sequence with an error shows no finding while the inputs have not
        // loaded.
        let check = editor::browser_check("{ not json", None);
        let html = view! { <BrowserFindings check/> }.to_html();
        assert!(!html.contains("<li"), "{html}");
    }

    #[test]
    fn a_failed_load_of_the_inputs_shows_its_error_and_keeps_save() {
        let html = view! { <Page path=TASK_SEQUENCES.to_owned()/> }.to_html();

        // Outside a browser and with no fake answer, the call fails.
        assert!(
            html.contains(
                r#"<p class="error">The browser cannot check, because the server's save check inputs did not load: "#
            ),
            "{html}"
        );
        assert!(
            html.contains("the UI calls the admin API only in a browser</p>"),
            "{html}"
        );
        assert!(!html.contains("No findings."), "{html}");
        assert!(html.contains(">Save</button>"), "{html}");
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
