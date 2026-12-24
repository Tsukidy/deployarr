//! The Deployments screen and a deployment's page. Both follow the admin
//! API's server-sent event streams, so they change with no reload.

use deployarr_core::deployment::DeploymentId;
use deployarr_core::monitor::DeploymentSummary;
use leptos::prelude::*;

use crate::api::{self, Feed};
use crate::editor::ApiError;
use crate::monitor::{self, DeploymentList, LogLine, PinnedNames, Step, StepNames, Timeline};

/// How often the screens read the clock again, in seconds, so a deployment
/// that stops sending heartbeats shows as not heard from with no event.
const CLOCK_SECS: u64 = 5;

/// The state of a stream, as a screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    /// The stream opened, or has not answered yet.
    Live,
    Reconnecting,
    Closed,
    /// The server sent data that does not read.
    Unreadable(ApiError),
}

/// The time in the browser, read again every [`CLOCK_SECS`].
fn clock() -> RwSignal<i64> {
    let now = RwSignal::new(api::now());
    api::every(CLOCK_SECS, move || now.set(api::now()));
    now
}

/// Fetches the step names of the version that `summary` pins, unless the
/// screen asked for that version before. When the fetch fails, the version's
/// steps show their action and node ID, and the screen does not ask again.
fn load_names(names: RwSignal<PinnedNames>, summary: &DeploymentSummary) {
    let id = summary.task_sequence.clone();
    let version = summary.version;
    if names.try_update_untracked(|names| names.ask(&id, version)) != Some(true) {
        return;
    }
    api::spawn(async move {
        if let Ok(sequence) = api::sequence(&id, version).await {
            names.update(|names| names.loaded(id, version, StepNames::of(&sequence)));
        }
    });
}

/// Opens the list stream, and keeps `list` current from it. `on_summary`
/// sees each deployment that the stream sends.
fn follow_list(
    list: RwSignal<DeploymentList>,
    status: RwSignal<Status>,
    on_summary: impl Fn(&DeploymentSummary) + 'static,
) {
    api::subscribe(monitor::LIST_STREAM_URL, move |feed| match feed {
        Feed::Open => status.set(Status::Live),
        Feed::Message(data) => match monitor::read_summary(&data) {
            Ok(summary) => {
                on_summary(&summary);
                list.update(|list| list.apply(summary));
            }
            Err(error) => status.set(Status::Unreadable(error)),
        },
        Feed::Reconnecting => status.set(Status::Reconnecting),
        Feed::Closed => status.set(Status::Closed),
    });
}

/// Opens the event stream of deployment `id`, and keeps `timeline` current
/// from it.
fn follow_events(id: &DeploymentId, timeline: RwSignal<Timeline>, status: RwSignal<Status>) {
    api::subscribe(&monitor::events_stream_url(id), move |feed| match feed {
        Feed::Open => status.set(Status::Live),
        Feed::Message(data) => match monitor::read_event(&data) {
            Ok(event) => timeline.update(|timeline| timeline.apply(event)),
            Err(error) => status.set(Status::Unreadable(error)),
        },
        Feed::Reconnecting => status.set(Status::Reconnecting),
        Feed::Closed => status.set(Status::Closed),
    });
}

/// A line that says why a stream is not live. Nothing while it is.
#[component]
fn StreamNote(status: Status, closed: &'static str) -> impl IntoView {
    let text = match status {
        Status::Live => return None,
        Status::Reconnecting => {
            "The connection to the server dropped. The browser reconnects.".to_owned()
        }
        Status::Closed => closed.to_owned(),
        Status::Unreadable(error) => error.to_string(),
    };
    Some(view! { <p class="error">{text}</p> })
}

/// The Deployments screen: each deployment with its state, task sequence,
/// current step, and last heartbeat, kept current by the list stream.
#[component]
pub fn Deployments() -> impl IntoView {
    let list = RwSignal::new(DeploymentList::default());
    let status = RwSignal::new(Status::Live);
    let now = clock();
    let names = RwSignal::new(PinnedNames::default());
    follow_list(list, status, move |summary| {
        // The list names only the current step, so a deployment with none
        // needs no names.
        if summary.current_step.is_some() {
            load_names(names, summary);
        }
    });
    view! {
        <h2>"Deployments"</h2>
        {move || view! {
            <StreamNote status=status.get() closed="The server closed the deployment list."/>
        }}
        {move || view! {
            <DeploymentTable
                entries=list.with(|list| list.entries().to_vec())
                names=names.get()
                now=now.get()
            />
        }}
    }
}

/// A table of deployments as they stand at `now`, in seconds since the Unix
/// epoch. Each current step shows its name from `names`.
#[component]
pub fn DeploymentTable(
    entries: Vec<DeploymentSummary>,
    names: PinnedNames,
    now: i64,
) -> impl IntoView {
    if entries.is_empty() {
        return view! { <p>"The server holds no deployments."</p> }.into_any();
    }
    view! {
        <table class="deployments">
            <thead>
                <tr>
                    <th>"Deployment"</th>
                    <th>"MAC address"</th>
                    <th>"State"</th>
                    <th>"Task sequence"</th>
                    <th>"Current step"</th>
                    <th>"Last heartbeat"</th>
                </tr>
            </thead>
            <tbody>
                {entries
                    .into_iter()
                    .map(|summary| {
                        let state_class = summary.state.as_str();
                        view! {
                            <tr class=state_class>
                                <td>
                                    <a href=monitor::page_path(&summary.id)>
                                        {summary.id.0.to_string()}
                                    </a>
                                </td>
                                <td>{summary.mac.clone()}</td>
                                <td>{monitor::state_text(&summary, now)}</td>
                                <td>
                                    {format!(
                                        "{}, version {}",
                                        summary.task_sequence.as_str(),
                                        summary.version,
                                    )}
                                </td>
                                <td>{monitor::current_step_text(&summary, &names)}</td>
                                <td>{monitor::heartbeat_text(&summary, now)}</td>
                            </tr>
                        }
                    })
                    .collect_view()}
            </tbody>
        </table>
    }
    .into_any()
}

/// The page of deployment `id`: its row of the list, its step timeline, and
/// its log lines, kept current by the list stream and its event stream. An
/// `Err` holds the path's text that is not a deployment ID, and the page
/// says so.
#[component]
pub fn Deployment(id: Result<DeploymentId, String>) -> impl IntoView {
    let id = match id {
        Ok(id) => id,
        Err(text) => {
            return view! {
                <h2>"Deployment"</h2>
                <p class="error">{format!("{text:?} is not a deployment ID.")}</p>
            }
            .into_any();
        }
    };
    let list = RwSignal::new(DeploymentList::default());
    let list_status = RwSignal::new(Status::Live);
    let timeline = RwSignal::new(Timeline::default());
    let status = RwSignal::new(Status::Live);
    let now = clock();
    let names = RwSignal::new(PinnedNames::default());
    follow_list(list, list_status, move |summary| {
        if summary.id == id {
            load_names(names, summary);
        }
    });
    follow_events(&id, timeline, status);
    // The names in the version that this deployment pins. A memo, so the
    // steps and the log do not change with each heartbeat in the list.
    let step_names = Memo::new(move |_| {
        list.with(|list| {
            names.with(|names| {
                list.get(&id)
                    .and_then(|summary| names.pinned_by(summary))
                    .cloned()
                    .unwrap_or_default()
            })
        })
    });
    view! {
        <h2>{format!("Deployment {}", id.0)}</h2>
        <p><a href=monitor::DEPLOYMENTS>"All deployments"</a></p>
        {move || view! {
            <StreamNote status=list_status.get() closed="The server closed the deployment list."/>
        }}
        {move || view! {
            <StreamNote
                status=status.get()
                closed="The server closed the deployment's events. It holds no such deployment, or the stream failed."
            />
        }}
        {move || {
            let entries = list.with(|list| list.get(&id).cloned().into_iter().collect::<Vec<_>>());
            (!entries.is_empty()).then(|| view! { <DeploymentTable entries names=names.get() now=now.get()/> })
        }}
        <h3>"Steps"</h3>
        {move || view! {
            <StepTimeline
                steps=timeline.with(|timeline| timeline.steps().to_vec())
                names=step_names.get()
            />
        }}
        <h3>"Log"</h3>
        {move || view! {
            <LogLines
                lines=timeline.with(|timeline| timeline.log().to_vec())
                names=step_names.get()
            />
        }}
    }
    .into_any()
}

/// Each step, by its name from `names`, with each of its runs, in order.
#[component]
pub fn StepTimeline(steps: Vec<Step>, names: StepNames) -> impl IntoView {
    if steps.is_empty() {
        return view! { <p>"No step has started."</p> }.into_any();
    }
    view! {
        <ol class="steps">
            {steps
                .into_iter()
                .map(|step| {
                    let name = monitor::step_text(names.get(&step.node), step.kind, &step.node);
                    let runs = monitor::run_texts(&step);
                    view! {
                        <li>
                            <code>{name}</code>
                            <ul>{runs.into_iter().map(|run| view! { <li>{run}</li> }).collect_view()}</ul>
                        </li>
                    }
                })
                .collect_view()}
        </ol>
    }
    .into_any()
}

/// Each log line with its severity and the node that it is about, by the
/// node's name from `names`.
#[component]
pub fn LogLines(lines: Vec<LogLine>, names: StepNames) -> impl IntoView {
    if lines.is_empty() {
        return view! { <p>"The agent has sent no log lines."</p> }.into_any();
    }
    view! {
        <ol class="log">
            {lines
                .into_iter()
                .map(|line| {
                    let severity = monitor::severity_text(line.severity);
                    let node = monitor::log_node_text(names.get(&line.node), &line.node);
                    view! {
                        <li class=severity>
                            {severity}" "<code>{node}</code>": "{line.text}
                        </li>
                    }
                })
                .collect_view()}
        </ol>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use crate::api::fake;
    use crate::monitor;
    use crate::{Page, TASK_SEQUENCES};
    use leptos::prelude::*;

    const RUNNING: &str = "6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60";
    const FAILED: &str = "0b7d3c2a-1e4f-4a5b-8c6d-7e8f9a0b1c2d";
    const STEP_A: &str = "00000000-0000-4000-8000-000000000002";
    const STEP_B: &str = "00000000-0000-4000-8000-000000000003";

    /// The list stream's events, as the server writes them: the running
    /// deployment, the failed one, and then the running one again after a
    /// heartbeat.
    const LIST: [&str; 3] = [
        r#"{"id":"6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60","mac":"00:15:5D:01:02:03","state":"running","error":null,"task_sequence":"W11-PRO-STD","version":3,"current_step":null,"last_heartbeat_at":null,"created_at":1766584800}"#,
        r#"{"id":"0b7d3c2a-1e4f-4a5b-8c6d-7e8f9a0b1c2d","mac":"00:15:5D:01:02:04","state":"failed","error":"the server holds no image `w11`","task_sequence":"W11-PRO-STD","version":2,"current_step":null,"last_heartbeat_at":null,"created_at":1766584700}"#,
        r#"{"id":"6f1c1f0e-8a64-4f7c-9d2a-3b1d2c4e5f60","mac":"00:15:5D:01:02:03","state":"running","error":null,"task_sequence":"W11-PRO-STD","version":3,"current_step":{"node":"00000000-0000-4000-8000-000000000003","kind":"run_command"},"last_heartbeat_at":1766584860,"created_at":1766584800}"#,
    ];

    /// The running deployment's events, as the server writes them. The agent
    /// crashed in step A, and its next run started step A again.
    const EVENTS: [&str; 6] = [
        r#"{"seq":1,"number":1,"received_at":1766584801,"event":{"step_start":{"node":"00000000-0000-4000-8000-000000000002","kind":"run_powershell","templates":["Set-Thing"]}}}"#,
        r#"{"seq":2,"number":2,"received_at":1766584801,"event":{"log":{"node":"00000000-0000-4000-8000-000000000002","severity":"info","text":"first try"}}}"#,
        r#"{"seq":3,"number":3,"received_at":1766584830,"event":{"step_start":{"node":"00000000-0000-4000-8000-000000000002","kind":"run_powershell","templates":["Set-Thing"]}}}"#,
        r#"{"seq":4,"number":4,"received_at":1766584831,"event":{"log":{"node":"00000000-0000-4000-8000-000000000002","severity":"warning","text":"second try"}}}"#,
        r#"{"seq":5,"number":5,"received_at":1766584832,"event":{"step_end":{"node":"00000000-0000-4000-8000-000000000002","end":"succeeded"}}}"#,
        r#"{"seq":6,"number":6,"received_at":1766584833,"event":{"step_start":{"node":"00000000-0000-4000-8000-000000000003","kind":"run_command","templates":["cmd"]}}}"#,
    ];

    fn events_url() -> String {
        format!("/api/v1/admin/deployments/{RUNNING}/events/stream")
    }

    #[test]
    fn the_screen_lists_each_deployment_from_the_list_stream() {
        let owner = Owner::new();
        owner.with(|| {
            fake::stream(monitor::LIST_STREAM_URL, &LIST);

            let html = view! { <Page path="/deployments".to_owned()/> }
                .to_html()
                .replace("<!>", "");

            assert!(html.contains("<h2>Deployments</h2>"), "{html}");
            // The running deployment is listed once, newest first, as the
            // stream's last event about it left it.
            assert_eq!(html.matches(RUNNING).count(), 2, "{html}");
            let running = html.find(RUNNING).unwrap();
            let failed = html.find(FAILED).unwrap();
            assert!(running < failed, "{html}");
            assert!(
                html.contains(&format!(r#"<a href="/deployments/{RUNNING}">"#)),
                "{html}"
            );
            assert!(html.contains("W11-PRO-STD, version 3"), "{html}");
            assert!(
                html.contains(&format!("<td>run_command {STEP_B}</td>")),
                "{html}"
            );
            // The recorded heartbeat is long past, so the deployment shows
            // as not heard from.
            assert!(html.contains("running, not heard from for "), "{html}");
            assert!(html.contains(" ago</td>"), "{html}");
            assert!(
                html.contains("failed: the server holds no image `w11`"),
                "{html}"
            );
            assert!(!html.contains(r#"class="error""#), "{html}");
        });
    }

    #[test]
    fn the_page_shows_the_steps_and_log_from_the_event_stream() {
        let owner = Owner::new();
        owner.with(|| {
            fake::stream(monitor::LIST_STREAM_URL, &LIST);
            fake::stream(&events_url(), &EVENTS);

            let html = view! { <Page path=format!("/deployments/{RUNNING}")/> }
                .to_html()
                .replace("<!>", "");

            assert!(
                html.contains(&format!("<h2>Deployment {RUNNING}</h2>")),
                "{html}"
            );
            assert!(!html.contains(FAILED), "{html}");
            // The second step start of step A is the same step starting
            // again, not a second step.
            assert_eq!(
                html.matches(&format!("<code>run_powershell {STEP_A}</code>"))
                    .count(),
                1,
                "{html}"
            );
            assert!(
                html.contains("<li>Started: did not end.</li><li>Started again: succeeded.</li>"),
                "{html}"
            );
            assert!(
                html.contains(&format!(
                    "<code>run_command {STEP_B}</code><ul><li>Started: has not ended.</li>"
                )),
                "{html}"
            );
            let first = html.find("first try").unwrap();
            let second = html.find("second try").unwrap();
            assert!(first < second, "{html}");
            assert!(
                html.contains(&format!(
                    r#"<li class="warning">warning <code>{STEP_A}</code>: second try</li>"#
                )),
                "{html}"
            );
        });
    }

    const VERSION_3: &str = "/api/v1/admin/task-sequences/W11-PRO-STD/versions/3";

    /// Version 3 of the sequence that the running deployment pins, with step
    /// A alone, and with markup in its name.
    const SEQUENCE: &str = r#"{"schema_version":1,"id":"W11-PRO-STD","version":3,"name":"W11","default_vars":[],"root":{"meta":{"id":"00000000-0000-4000-8000-000000000001","name":"Root","enabled":true,"continue_on_error":false,"condition":null},"children":[{"step":{"meta":{"id":"00000000-0000-4000-8000-000000000002","name":"Set <b>power</b> plan","enabled":true,"continue_on_error":false,"condition":null},"run_in":"either","action":{"apply_join_profile":{"stage":"full_os"}}}}]}}"#;

    #[test]
    fn the_list_names_the_current_step_and_fetches_a_version_once() {
        let owner = Owner::new();
        owner.with(|| {
            // Two deployments that run step A of version 3, and one of them
            // again after a heartbeat.
            let first = LIST[2].replace(STEP_B, STEP_A);
            let second = first.replace(RUNNING, "11111111-1e4f-4a5b-8c6d-7e8f9a0b1c2d");
            fake::stream(monitor::LIST_STREAM_URL, &[&first, &second, &first]);
            fake::answer("GET", VERSION_3, 200, SEQUENCE);

            let html = view! { <Page path="/deployments".to_owned()/> }
                .to_html()
                .replace("<!>", "");

            assert_eq!(
                html.matches("<td>Set &lt;b&gt;power&lt;/b&gt; plan</td>")
                    .count(),
                2,
                "{html}"
            );
            assert!(!html.contains(STEP_A), "{html}");
            assert_eq!(fake::fetched(), [VERSION_3]);
        });
    }

    #[test]
    fn the_page_names_each_step_that_the_pinned_version_holds() {
        let owner = Owner::new();
        owner.with(|| {
            fake::stream(monitor::LIST_STREAM_URL, &LIST);
            fake::stream(&events_url(), &EVENTS);
            fake::answer("GET", VERSION_3, 200, SEQUENCE);

            let html = view! { <Page path=format!("/deployments/{RUNNING}")/> }
                .to_html()
                .replace("<!>", "");

            let name = "<code>Set &lt;b&gt;power&lt;/b&gt; plan</code>";
            assert!(html.contains(&format!("<li>{name}<ul>")), "{html}");
            assert!(
                html.contains(&format!(
                    r#"<li class="warning">warning {name}: second try</li>"#
                )),
                "{html}"
            );
            assert!(!html.contains(STEP_A), "{html}");
            // The version does not hold step B.
            assert!(
                html.contains(&format!("<td>run_command {STEP_B}</td>")),
                "{html}"
            );
            assert!(
                html.contains(&format!("<code>run_command {STEP_B}</code>")),
                "{html}"
            );
            // The other deployment's version is not fetched.
            assert_eq!(fake::fetched(), [VERSION_3]);
        });
    }

    #[test]
    fn a_refused_version_leaves_the_action_and_node_id() {
        let owner = Owner::new();
        owner.with(|| {
            for (tried, (status, body)) in [(404, ""), (200, "{}")].into_iter().enumerate() {
                fake::stream(monitor::LIST_STREAM_URL, &LIST);
                fake::stream(&events_url(), &EVENTS);
                fake::answer("GET", VERSION_3, status, body);

                let html = view! { <Page path=format!("/deployments/{RUNNING}")/> }
                    .to_html()
                    .replace("<!>", "");

                // The stream sends the deployment again after the failed
                // fetch, and the page does not ask for the version again.
                assert_eq!(fake::fetched(), vec![VERSION_3; tried + 1]);
                // The events after the failed fetch still show.
                assert!(
                    html.contains(&format!("<td>run_command {STEP_B}</td>")),
                    "{html}"
                );
                assert!(
                    html.contains(&format!("<code>run_powershell {STEP_A}</code>")),
                    "{html}"
                );
                assert!(
                    html.contains(&format!("<code>{STEP_A}</code>: second try")),
                    "{html}"
                );
                assert!(!html.contains(r#"class="error""#), "{html}");
            }
        });
    }

    #[test]
    fn a_closed_stream_and_a_bad_id_say_so() {
        let owner = Owner::new();
        owner.with(|| {
            // No recorded stream, so each one closes, as a 404 closes it.
            let html = view! { <Page path=format!("/deployments/{RUNNING}")/> }
                .to_html()
                .replace("<!>", "");
            assert!(
                html.contains("The server closed the deployment's events."),
                "{html}"
            );
            assert!(html.contains("No step has started."), "{html}");

            let html = view! { <Page path="/deployments/nope".to_owned()/> }
                .to_html()
                .replace("<!>", "");
            assert!(html.contains("is not a deployment ID."), "{html}");

            let html = view! { <Page path=TASK_SEQUENCES.to_owned()/> }
                .to_html()
                .replace("<!>", "");
            assert!(!html.contains("<h2>Deployments</h2>"), "{html}");
        });
    }
}
